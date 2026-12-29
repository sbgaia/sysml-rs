//! Source identity after binding. The session's temporary names are lookup
//! inputs. Only the resolved membership names contribute to final paths.
use super::{Batch, Field, Id, Names};
use crate::builder::Value;
use crate::library_ids::{append_ids, assign, numbered_id, repeats, roots, vacant_id, vacate};
use crate::library_ids::{Containment, Item};
use crate::sources::{self, SourceRole};
use crate::store::Node;
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

/// Restored graphs have arbitrary supplied UUIDs across documents. Build
/// the occupied set only when the first additional element is created.
pub(super) struct RestoredIds {
    pub(super) values: Vec<Uuid>,
    held: HashSet<Uuid>,
    pub(super) next_birth: usize,
}

impl RestoredIds {
    pub(super) fn new(values: Box<[Uuid]>) -> Box<Self> {
        Box::new(Self {
            next_birth: values.len(),
            values: values.into_vec(),
            held: HashSet::new(),
        })
    }

    pub(super) fn append(&mut self, seed: Uuid) {
        if self.held.is_empty() {
            self.held.extend(self.values.iter().copied());
        }
        let id = vacant_id(numbered_id(seed, self.next_birth), &mut self.held);
        self.next_birth += 1;
        self.values.push(id);
    }
}

/// The identities of a document that follow from a path, by record.
pub(super) type PathIds = Arc<OnceLock<Box<[Option<Uuid>]>>>;

pub(super) fn path_ids(ids: impl Into<Box<[Option<Uuid>]>>) -> PathIds {
    Arc::new(OnceLock::from(ids.into()))
}

/// The settled identities of a loaded model, for further elements beside it.
pub(super) struct Identities {
    pub(super) ids: Vec<Uuid>,
    /// The slot of each identity.
    index: HashMap<Uuid, u32>,
    /// Those that follow from a path, by document.
    pub(super) paths: Vec<PathIds>,
}

impl Identities {
    pub(super) fn slot(&self, id: &Uuid) -> Option<usize> {
        self.index.get(id).map(|&slot| slot as usize)
    }
}

/// Texts and numbers that describe a document, each with its extent.
#[derive(Default)]
struct Content(Vec<u8>);

impl Content {
    fn text(&mut self, text: &str) {
        self.number(text.len());
        self.0.extend_from_slice(text.as_bytes());
    }
    fn number(&mut self, n: usize) {
        self.0.extend_from_slice(&(n as u64).to_le_bytes());
    }
}

impl Batch {
    /// Next creation ordinal. Save alongside the source layout when exact
    /// continuation matters. Strict JSON contains no allocation history.
    pub fn creation_cursor(&self) -> usize {
        let created = self.details.len() - self.source_slot_count();
        let restored = self.supplied_ids.as_ref();
        restored.map_or(created, |ids| ids.next_birth)
    }

    pub(super) fn identities(&self) -> Result<Identities> {
        self.share_path_ids();
        let ids = self.explicit_elements().map(|h| self.settled_id(h));
        let ids = ids.collect::<Result<Vec<_>>>()?;
        if repeats(&ids) {
            return Err(Error::Duplicate);
        }
        Ok(Identities {
            index: ids.iter().copied().zip(0..).collect(),
            ids,
            paths: self.settled_paths()?,
        })
    }

    /// The identity of an element that the source has. If a name on its path
    /// is open, it is the one that the text alone gives.
    #[doc(hidden)]
    pub fn settled_id(&self, h: Handle) -> Result<Uuid> {
        let (file, index) = self.location(h)?;
        match self.source_id(h) {
            Err(Error::Pending) => self.text_ids(file)?[index].ok_or(Error::Pending),
            id => id,
        }
    }

    /// The identities that follow from a path, by document.
    pub(super) fn settled_paths(&self) -> Result<Vec<PathIds>> {
        self.share_path_ids();
        let paths = (0..self.documents.len()).map(|file| {
            let ids = self.text_ids(file)?;
            let settled = |i| match self.library_id_at(file, i) {
                // The path that the text alone gives.
                Err(Error::Pending) => Ok(ids[i]),
                id => id,
            };
            let paths = (0..ids.len()).map(settled).collect::<Result<Vec<_>>>()?;
            Ok(path_ids(paths))
        });
        paths.collect()
    }

    /// The namespace of the identities that this document gives. It follows
    /// from what the document says, and not from its name or position.
    pub(super) fn document_seed(&self, file: usize) -> Uuid {
        let doc = &self.documents[file];
        *doc.seed.get_or_init(|| {
            let content = self.content_id(file);
            let same = self.documents[..file].iter().enumerate().filter(|(i, d)| {
                d.slots.len() == doc.slots.len() && self.content_id(*i) == content
            });
            match same.count() {
                0 => content,
                n => numbered_id(content, n),
            }
        })
    }

    // Only facts that binding and completion leave alone. The first edit
    // asks for this before it changes anything.
    fn content_id(&self, file: usize) -> Uuid {
        const DOCUMENTS: Uuid = Uuid::from_u128(0x58584425_b5d1_51dc_82dc_2bec1ff1f600);
        let doc = &self.documents[file];
        *doc.content.get_or_init(|| {
            let first = doc.slots.start;
            let inferred = self.generated_flags.iter().flat_map(|f| &f.flow_directions);
            let inferred: HashSet<_> = inferred.map(|h| h.slot()).collect();
            let mut out = Content::default();
            out.text(doc.source.entry);
            for slot in doc.slots.clone() {
                let node = &self.session.store.nodes()[slot];
                out.text(node.kind.name());
                out.number(
                    node.parent
                        .map_or(0, |h| (h.slot() + 1).wrapping_sub(first)),
                );
                out.number(node.owned_as_related.into());
                out.number(node.visibility as usize);
                // Binding can replace the names of these.
                if !node.kind.is_a(Kind::OwningMembership)
                    && node.kind != Kind::ConjugatedPortDefinition
                {
                    out.number(node.has_name.into());
                    if node.has_name {
                        out.text(&node.name);
                    }
                    out.number(node.short.is_some().into());
                    out.text(node.short.as_deref().unwrap_or_default());
                }
                for a in self.details[slot].values() {
                    if a.field == Field::Direction && inferred.contains(&slot) {
                        continue;
                    }
                    out.text(a.field.name());
                    match &a.value {
                        Value::Text(text) => out.text(text),
                        Value::Flag(flag) => out.number((*flag).into()),
                        Value::Element(id) | Value::Projected(id) => out.number(id.0 as usize),
                    }
                }
            }
            // References are kept document by document.
            let sites = &self.sites;
            let from = sites.partition_point(|s| s.owner.slot() < first);
            let own = sites[from..].iter();
            for site in own.take_while(|s| s.owner.slot() < doc.slots.end) {
                out.number(site.owner.slot() - first);
                out.text(site.field.name());
                out.text(&site.text);
            }
            Uuid::new_v5(&DOCUMENTS, &out.0)
        })
    }

    /// Settle what an edit would change. Path identities do not need it.
    pub(super) fn settle_seeds(&self) -> Result<()> {
        if self.supplied_ids.is_some() {
            return Ok(());
        }
        for (file, doc) in self.documents.iter().enumerate() {
            let paths = match doc.resolved.get() {
                Some(Ok(Some(ids))) => ids.as_slice(),
                Some(Err(_)) => &[],
                Some(Ok(None)) | None => self.text_ids(file)?,
            };
            if paths.is_empty() || paths.contains(&None) {
                self.document_seed(file);
            }
        }
        Ok(())
    }

    /// The namespace of the identities of created elements. It follows from
    /// the models at hand, so that it is the same after a reload.
    pub(super) fn creation_seed(&self) -> Result<Uuid> {
        const CREATIONS: Uuid = Uuid::from_u128(0x6f5a3c0e_2b1d_5e94_9a77_41c8d0e6b352);
        if let Some(seed) = self.creations.get() {
            return Ok(*seed);
        }
        let mut roots = Vec::new();
        for doc in &self.documents {
            if doc.source.role == SourceRole::Model {
                roots.extend_from_slice(self.source_id(doc.root)?.as_bytes());
            }
        }
        Ok(*self
            .creations
            .get_or_init(|| Uuid::new_v5(&CREATIONS, &roots)))
    }

    /// Source and implied identities in the order used by interchange.
    /// Always check uniqueness before exporting, including unexpanded loads.
    #[doc(hidden)]
    pub fn element_ids(&self) -> Result<Vec<Uuid>> {
        let (ids, open) = self.project_ids()?;
        let complete = open.is_empty() && !ids.contains(&Uuid::nil());
        complete.then_some(ids).ok_or(Error::Pending)
    }

    /// Like [Self::element_ids], reading a pending name as absent below the
    /// explicit records. An ID that follows from such a reading can change
    /// when its reference binds. Their handles are listed beside the IDs.
    #[doc(hidden)]
    pub fn provisional_ids(&self) -> Result<(Vec<Uuid>, Vec<Handle>)> {
        let (mut ids, open) = self.project_ids()?;
        let explicit = self.details.len();
        if ids[..explicit].contains(&Uuid::nil()) {
            return Err(Error::Pending);
        }
        if open.is_empty() {
            return Ok((ids, Vec::new()));
        }
        let slots = (explicit..ids.len()).filter(|&slot| ids[slot].is_nil());
        let pending: Vec<_> = slots
            .map(|slot| self.session.store.at(slot))
            .collect::<Result<_>>()?;
        append_ids(&self.whole(true)?, &open, &mut ids, explicit)?;
        if ids.contains(&Uuid::nil()) {
            return Err(Error::Cycle);
        }
        // Settled IDs keep precedence over every provisional one.
        vacate(&mut ids, |slot| {
            pending.binary_search_by_key(&slot, |h| h.slot()).is_ok()
        });
        Ok((ids, pending))
    }

    /// The settled identities, nil where a name is pending, and the roots
    /// below which one is.
    fn project_ids(&self) -> Result<(Vec<Uuid>, Vec<Id>)> {
        self.share_path_ids();
        let store = &self.session.store;
        let mut ids = Vec::with_capacity(store.nodes().len());
        for slot in 0..self.source_slot_count() {
            // An unsettled library document must not block identities in
            // another document. Nil is reserved for pending paths here.
            let id = match self.source_id(store.at(slot)?) {
                Ok(id) => id,
                Err(Error::Pending) => Uuid::nil(),
                Err(error) => return Err(error),
            };
            ids.push(id);
        }
        for slot in self.source_slot_count()..self.details.len() {
            ids.push(self.created_id(slot)?);
        }
        let explicit = ids.len();
        let open = self.generated_ids(&mut ids);
        // Only a generated element can give way to another one.
        if repeats(&ids) {
            if repeats(&ids[..explicit]) {
                return Err(Error::Duplicate);
            }
            vacate(&mut ids, |slot| slot >= explicit);
        }
        Ok((ids, open?))
    }

    /// Append those of the generated elements to the explicit ones.
    fn generated_ids(&self, ids: &mut Vec<Uuid>) -> Result<Vec<Id>> {
        let explicit = ids.len();
        let count = self.session.store.nodes().len();
        if explicit == count {
            return Ok(Vec::new());
        }
        let settled = !ids.contains(&Uuid::nil());
        ids.resize(count, Uuid::nil());
        let view = self.whole(false)?;
        let roots = roots(&view, explicit)?;
        let open = append_ids(&view, &roots, ids, explicit)?;
        if settled && open.is_empty() && ids.contains(&Uuid::nil()) {
            return Err(Error::Cycle);
        }
        Ok(open)
    }

    fn whole(&self, provisional: bool) -> Result<Mounted<'_>> {
        Ok(Mounted {
            batch: self,
            slots: 0..self.session.store.nodes().len(),
            names: Some(self.names()?),
            provisional,
        })
    }

    fn created_id(&self, slot: usize) -> Result<Uuid> {
        if let Some(ids) = &self.supplied_ids {
            return Ok(ids.values[slot]);
        }
        let index = slot - self.source_slot_count();
        Ok(numbered_id(self.creation_seed()?, index))
    }

    /// The ID of a membership's target. A required member can be missing
    /// on a detached edge, or pending while its spelling is unresolved.
    pub fn member_element_id(&self, membership: Handle) -> Result<Uuid> {
        let edge = self.session.store.narrow(membership, Kind::Membership)?;
        if let Some(target) = edge.target {
            return self.element_id(target);
        }
        if self
            .sites
            .iter()
            .any(|s| s.owner == membership && s.target.is_none())
        {
            return Err(Error::Pending);
        }
        Err(Error::Missing)
    }

    /// Keep generated path identities only when callers request them.
    /// An edit retires both an expansion and the identifiers it cached.
    /// A library path that still needs binding has no stable ID yet.
    pub fn element_id(&self, h: Handle) -> Result<Uuid> {
        self.session.store.get(h)?;
        if h.slot() < self.source_slot_count() {
            if !self.bound && self.supplied_ids.is_none() {
                let (file, index) = self.location(h)?;
                let doc = &self.documents[file];
                if doc.resolved.get().is_none()
                    && self.text_ids(file)?.get(index).is_some_and(Option::is_some)
                {
                    return Err(Error::Pending);
                }
            }
            return self.source_id(h);
        }
        let Some(index) = h.slot().checked_sub(self.details.len()) else {
            return self.created_id(h.slot());
        };
        let expanded = self.generated_flags.as_ref().ok_or(Error::Missing)?;
        let suffix = expanded.ids.get_or_init(|| {
            let (mut ids, _) = self.project_ids()?;
            ids.drain(..self.details.len());
            Ok(ids.into_boxed_slice())
        });
        let id = suffix
            .as_ref()
            .map_err(|&e| e)?
            .get(index)
            .ok_or(Error::Missing)?;
        (!id.is_nil()).then_some(*id).ok_or(Error::Pending)
    }

    /// The identities that the text alone gives. Whatever changes a containment
    /// or a stored member name of a library has to read them first.
    #[doc(hidden)]
    pub fn text_ids(&self, file: usize) -> Result<&[Option<Uuid>]> {
        let doc = &self.documents[file];
        if let Some(ids) = doc.ids.get() {
            return Ok(ids);
        }
        let ids = assign(&self.mounted(file, None), doc.source.entry)?;
        Ok(doc.ids.get_or_init(|| ids.into()))
    }

    /// Find the path identities of all documents side by side, for whoever is
    /// about to read them. An error is left to the reader, who meets the first
    /// one in the order of the documents.
    pub(super) fn share_path_ids(&self) {
        let settled = self.bound && self.supplied_ids.is_none();
        let first = |file| self.text_ids(file).ok()?.iter().position(Option::is_some);
        let open = |&file: &usize| {
            let doc = &self.documents[file];
            let named = settled && doc.resolved.get().is_none();
            doc.ids.get().is_none() || named && first(file).is_some()
        };
        let files = (0..self.documents.len()).filter(open).collect();
        sources::collect(
            files,
            self.threads,
            || (),
            |(), file| {
                // The names of a bound library can differ from those of the text.
                first(file).map(|index| self.library_id_at(file, index))
            },
        );
    }

    pub(super) fn library_id_at(&self, file: usize, index: usize) -> Result<Option<Uuid>> {
        let document = &self.documents[file];
        let Some(id) = self.text_ids(file)?.get(index).copied().flatten() else {
            return Ok(None);
        };
        if self.supplied_ids.is_some() || !self.bound && document.resolved.get().is_none() {
            return Ok(Some(id));
        }
        let ids = document
            .resolved
            .get_or_init(|| self.bound_library_ids(file));
        let Some(resolved) = ids.as_ref().map_err(|&e| e)? else {
            return Ok(Some(id));
        };
        // A pending document can lose a declaration to another source
        // before any path was assigned. A completed walk with no path
        // leaves that declaration the ID of an ordinary element.
        Ok(resolved[index])
    }

    /// None if every member still has the name that the text gives it, so that
    /// the same walk would find the same paths.
    fn bound_library_ids(&self, file: usize) -> Result<Option<Vec<Option<Uuid>>>> {
        let view = self.mounted(file, Some(self.names()?));
        if !self.documents[file].altered && view.keeps_names() {
            return Ok(None);
        }
        assign(&view, self.documents[file].source.entry).map(Some)
    }

    fn mounted<'a>(&'a self, file: usize, names: Option<Names<'a>>) -> Mounted<'a> {
        Mounted {
            batch: self,
            slots: self.documents[file].slots.clone(),
            names,
            provisional: false,
        }
    }

    pub(super) fn restore_library_ids(&mut self, file: usize) -> Result<()> {
        let doc = &self.documents[file];
        let supplied = self.supplied_ids.as_ref().ok_or(Error::Missing)?;
        let ids = assign(&self.mounted(file, Some(self.names()?)), doc.source.entry)?;
        // An ordinary source or appended declaration cannot become a
        // library record through a cross-document containment edge.
        for (slot, &id) in doc.slots.clone().zip(&ids) {
            let node = &self.session.store.nodes()[slot];
            if node.parent.is_some_and(|h| !doc.slots.contains(&h.slot()))
                || node.children.iter().any(|h| !doc.slots.contains(&h.slot()))
                || id.is_some_and(|expected| supplied.values[slot] != expected)
                || (id.is_none()
                    && node.kind == Kind::LibraryPackage
                    && self.flag(self.element_at(slot)?, Field::IsStandard))
            {
                return Err(Error::Unsupported);
            }
        }
        self.documents[file].ids = path_ids(ids);
        Ok(())
    }
}

/// The name of a member before binding.
fn stored_name<'a>(member: &'a Node, element: &'a Node) -> Option<&'a str> {
    let mut names = [&member.name, &element.name].into_iter();
    names.find(|name| !name.is_empty()).map(String::as_str)
}

struct Mounted<'a> {
    batch: &'a Batch,
    slots: std::ops::Range<usize>,
    // None for the names that are stored.
    names: Option<Names<'a>>,
    // Whether a pending name reads as absent.
    provisional: bool,
}

impl Mounted<'_> {
    fn slot(&self, id: Id) -> usize {
        self.slots.start + id.0 as usize
    }
    fn local(&self, h: Handle) -> Id {
        Id((h.slot() - self.slots.start) as u32)
    }
    /// Whether binding gives every owned member its stored name. Below an
    /// element without a name the members have no part in a path.
    fn keeps_names(&self) -> bool {
        let nodes = self.batch.session.store.nodes();
        let named = |h: Handle| {
            let element = &nodes[h.slot()];
            element.parent.is_none_or(|holder| {
                let holder = &nodes[holder.slot()];
                stored_name(holder, element).is_some()
            })
        };
        let mut ids = (0..self.slots.len()).map(|i| Id(i as u32));
        ids.all(|id| {
            let member = &nodes[self.slot(id)];
            !member.kind.is_a(Kind::OwningMembership)
                || !member.parent.is_some_and(named)
                || self.children(id, Field::OwnedRelatedElement).all(|child| {
                    let stored = stored_name(member, &nodes[self.slot(child)]);
                    self.member_name(id, child) == Ok(stored)
                })
        })
    }
}

impl Containment for Mounted<'_> {
    fn reserved_before_generated(&self, owner: Id) -> bool {
        let slot = self.slot(owner);
        slot < self.batch.details.len()
            && self
                .batch
                .session
                .store
                .at(slot)
                .is_ok_and(|h| self.batch.reserves_default(h))
    }
    fn len(&self) -> usize {
        self.slots.len()
    }
    fn item(&self, id: Id) -> Result<Item> {
        let store = &self.batch.session.store;
        let h = store.at(self.slot(id))?;
        let n = store.get(h)?;
        Ok(Item {
            kind: n.kind,
            owner: n
                .parent
                .filter(|p| self.slots.contains(&p.slot()))
                .map(|p| self.local(p)),
            standard: n.kind.is_a(crate::Kind::LibraryPackage)
                && self.batch.flag(h, Field::IsStandard),
        })
    }
    fn children(&self, id: Id, field: Field) -> impl Iterator<Item = Id> + '_ {
        let nodes = self.batch.session.store.nodes();
        let related = field == Field::OwnedRelatedElement;
        nodes[self.slot(id)]
            .children
            .iter()
            .copied()
            .filter(move |h| {
                self.slots.contains(&h.slot()) && nodes[h.slot()].owned_as_related == related
            })
            .map(|h| self.local(h))
    }
    fn member_name(&self, membership: Id, child: Id) -> Result<Option<&str>> {
        let store = &self.batch.session.store;
        let m = store.at(self.slot(membership))?;
        let element = &store.nodes()[self.slot(child)];
        let Some(names) = &self.names else {
            return Ok(stored_name(store.get(m)?, element));
        };
        let declared = &element.name;
        let name = match names.member_name(m) {
            Err(Error::Pending | Error::Cycle) if self.provisional => None,
            name => name?,
        };
        Ok(name
            .filter(|s| !s.is_empty())
            .or_else(|| (!declared.is_empty()).then_some(declared.as_str())))
    }
}
