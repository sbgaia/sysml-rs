//! Source-preserving edits. A change discards derived information before
//! the next bind. Source handles and previously minted IDs stay valid.
mod containment;
mod multiplicity;
mod removed;
use super::{interchange, Batch, Field, LibraryChange, SitePath, Value, Visibility};
use crate::builder::{path::segments, SourceSpan};
use crate::{Error, Handle, Kind, Result};
pub(super) use multiplicity::Defaults;

/// An ordered property edit. Adding or removing None is a no-op on
/// containment. A replacement must contain only distinct elements.
pub enum ListEdit<'a> {
    Add(Option<Handle>),
    Remove(Option<Handle>),
    Replace(&'a [Handle]),
}

impl ListEdit<'_> {
    fn items(&self) -> &[Handle] {
        match self {
            Self::Add(item) | Self::Remove(item) => item.as_slice(),
            Self::Replace(items) => items,
        }
    }
}

/// Values are decoded model data except for the explicit qualified path.
/// A typing edit identifies the FeatureTyping relationship itself.
pub enum Edit<'a> {
    Name(Handle, &'a str),
    DeclaredName(Handle, Option<&'a str>),
    DeclaredShortName(Handle, Option<&'a str>),
    MemberName(Handle, Option<&'a str>),
    MemberShortName(Handle, Option<&'a str>),
    AliasIds(Handle, &'a [String]),
    Typing(Handle, &'a str),
    /// Change the qualified path of a retained, singular lexical reference.
    /// Use the owner and field exposed by Batch::references().
    Retarget(Handle, Field, &'a str),
    /// Change one retained spelling if its span and revision still match.
    /// Use [super::Site::retarget] to capture the current site.
    RetargetSite {
        owner: Handle,
        field: Field,
        position: usize,
        span: SourceSpan,
        revision: u32,
        path: &'a str,
    },
    /// Assign a stored, singular source. Containment-derived sources are read-only.
    Source(Handle, Option<Handle>),
    /// Assign a stored, singular target by identity.
    Target(Handle, Handle),
    /// Retry this relationship's original spelling when the model is refreshed.
    ClearTarget(Handle),
    Composite(Handle, bool),
    /// A stored boolean field, checked against the element's metaclass. The
    /// flags isImplied and isImpliedIncluded describe the completion of the
    /// model, so they cannot be set.
    Flag(Handle, Field, bool),
    /// A stored enum ordinal, or None to clear an optional field.
    Enumeration(Handle, Field, Option<usize>),
    Abstract(Handle, bool),
    Variation(Handle, bool),
    /// The ordinal returned by Batch::enumerator, or None to clear.
    Direction(Handle, Option<usize>),
    /// A Membership visibility ordinal. Imports have separate semantics.
    MembershipVisibility(Handle, usize),
    Boolean(Handle, bool),
    Integer(Handle, i128),
    /// Decimal integer without a machine-word limit.
    IntegerText(Handle, &'a str),
    Real(Handle, f64),
    String(Handle, &'a str),
    /// A single stored string other than a name or identity. Only optional
    /// properties such as Comment::locale can be cleared.
    Text(Handle, Field, Option<&'a str>),
}

impl super::Site {
    /// Capture one reference for a later [Batch::edit_model], including a
    /// particular occurrence in a dependency's client or supplier list.
    pub fn retarget<'a>(&self, path: &'a str) -> Edit<'a> {
        Edit::RetargetSite {
            owner: self.owner,
            field: self.field,
            position: self.position,
            span: self.span,
            revision: self.revision,
            path,
        }
    }
}

pub(super) enum Change {
    Name(Handle, Option<Handle>, Option<String>),
    ShortName(Handle, Option<Handle>, Option<String>),
    Retarget(usize, String, SitePath),
    End(Handle, Field, Option<usize>, Option<Handle>),
    AliasIds(Handle, Vec<String>),
    Value(Handle, Field, Value),
    Clear(Handle, Field),
    Visibility(Handle, Visibility),
}

impl Batch {
    /// Append a detached explicit record of a concrete metaclass. Its
    /// identity and handle survive moves, refreshes and future expansions.
    /// A property starts as the default of its metaclass. Required values
    /// without one, such as the kind of a trigger, stay unset.
    pub fn create(&mut self, kind: Kind) -> Result<Handle> {
        if kind.is_abstract() {
            return Err(Error::WrongKind);
        }
        u32::try_from(self.details.len()).map_err(|_| Error::Limit)?;
        self.start_model_edit()?;
        let h = self.append_record(kind)?;
        for (field, text) in interchange::initial_values(kind) {
            let value = match (field, text) {
                (Field::Visibility, text) => {
                    self.session.store.nodes_mut()[h.slot()].visibility = Visibility::parse(text)?;
                    continue;
                }
                (_, "true") => Value::Flag(true),
                (_, text) => Value::Text(text.to_owned()),
            };
            let values = self.details[h.slot()].values_mut();
            values.push(super::Assignment { field, value });
        }
        Ok(h)
    }

    fn append_record(&mut self, kind: Kind) -> Result<Handle> {
        if self.supplied_ids.is_some() {
            let seed = self.creation_seed()?;
            if let Some(ids) = &mut self.supplied_ids {
                ids.append(seed);
            }
        }
        let h = self.session.store.create(kind, String::new())?;
        if kind.is_a(Kind::Import) {
            self.session.store.nodes_mut()[h.slot()].visibility = Visibility::Private;
        }
        let span = crate::builder::SourceSpan::ABSENT;
        self.details.push(super::Extra::new(span, Vec::new()));
        Ok(h)
    }

    fn check_explicit(&self, h: Handle) -> Result<()> {
        self.session.store.get(h)?;
        if h.slot() >= self.details.len() {
            return Err(Error::Missing);
        }
        Ok(())
    }

    /// Apply a group of edits to a bound batch. A refusal leaves the
    /// previous load intact. A successful nonempty group requires bind()
    /// before querying semantics and optionally expand() for completion.
    /// The original source spans remain provenance for the edited values.
    /// Use edit_model for restored documents without source text.
    pub fn edit(&mut self, edits: &[Edit<'_>]) -> Result<()> {
        self.apply_edits(edits, false)
    }

    /// Edit model objects. Existing references keep their assigned targets,
    /// including across renames. Additional groups may be applied before
    /// binding. A path change reopens only the specified reference site.
    pub fn edit_model(&mut self, edits: &[Edit<'_>]) -> Result<()> {
        self.apply_edits(edits, true)
    }

    /// Edit Relationship::source or Relationship::target through the
    /// most specific stored end. A computed end can only confirm its value.
    pub fn edit_end(&mut self, edge: Handle, field: Field, edit: ListEdit<'_>) -> Result<()> {
        self.check_explicit(edge)?;
        let item = self.session.store.narrow(edge, Kind::Relationship)?;
        let (current, dependency_field) = match field {
            Field::Source => (item.source, Field::Client),
            Field::Target => (item.target, Field::Supplier),
            _ => return Err(Error::WrongKind),
        };
        if item.kind == Kind::Dependency {
            return self.edit_dependency(edge, dependency_field, edit);
        }
        let value = match edit {
            ListEdit::Replace([]) => None,
            ListEdit::Replace([h]) => Some(*h),
            ListEdit::Replace(_) => return Err(Error::Unsupported),
            ListEdit::Add(Some(h)) if current.is_none() => Some(h),
            ListEdit::Add(Some(_)) => return Err(Error::Duplicate),
            ListEdit::Remove(Some(h)) => {
                self.check_explicit(h)?;
                current.filter(|&value| value != h)
            }
            _ => return Err(Error::Missing),
        };
        let change = self.end_change(edge, field, value)?;
        let library = self.edits_library(edge)?;
        self.start_model_edit()?;
        self.library_dirty |= library;
        self.note_change(&change);
        self.apply_change(change);
        Ok(())
    }

    /// The kind that a stored source or target of this relationship needs.
    pub fn end_kind(&self, edge: Handle, side: Field) -> Result<Option<Kind>> {
        let end = crate::builder::stored_end(self.kind(edge)?, side);
        Ok(end.map(|(_, kind)| kind))
    }

    /// Change the ordered, unique client or supplier list of a dependency.
    /// An omitted text position retries its original spelling on refresh.
    pub fn edit_dependency(
        &mut self,
        edge: Handle,
        field: Field,
        edit: ListEdit<'_>,
    ) -> Result<()> {
        use super::structure::Side;
        self.check_explicit(edge)?;
        self.session.store.narrow(edge, Kind::Dependency)?;
        let side = match field {
            Field::Client => Side::Source,
            Field::Supplier => Side::Target,
            _ => return Err(Error::WrongKind),
        };
        for &value in edit.items() {
            self.check_explicit(value)?;
        }
        let targets = match edit {
            ListEdit::Replace(items) => {
                let mut unique = std::collections::HashSet::with_capacity(items.len());
                if !items.iter().all(|&h| unique.insert(h)) {
                    return Err(Error::Duplicate);
                }
                items.to_vec()
            }
            ListEdit::Add(Some(h)) => {
                let mut items = self.dependency_end(edge, side);
                if items.contains(&h) {
                    return Err(Error::Duplicate);
                }
                items.push(h);
                items
            }
            ListEdit::Remove(Some(h)) => {
                let mut items = self.dependency_end(edge, side);
                items.retain(|&item| item != h);
                items
            }
            _ => return Err(Error::Missing),
        };
        let library = self.edits_library(edge)?;
        self.start_model_edit()?;
        self.library_dirty |= library;
        self.note_library_edit(edge);
        // What the dependency owns stays a supplier, behind the given list.
        let owned: Vec<_> = match side {
            Side::Target => self.related_children(edge, true).collect(),
            Side::Source => Vec::new(),
        };
        let mut remaining = targets.into_iter().filter(|h| !owned.contains(h));
        let spelled: Vec<_> = self
            .sites_of(edge)
            .filter_map(|(i, s)| (s.field == field).then_some(i))
            .collect();
        for i in spelled {
            self.sites[i].set_target(remaining.next());
        }
        let tail: Vec<_> = remaining.chain(owned.iter().copied()).collect();
        if tail.is_empty() {
            self.dependency_tails.remove(&(edge, side));
        } else {
            self.dependency_tails.insert((edge, side), tail);
        }
        Ok(())
    }

    // A created or moved element can have a different role from its original
    // source. Check containment before moving it or applying a group of edits.
    fn edits_library(&self, h: Handle) -> Result<bool> {
        let completed = self.refresh_request.is_some() || self.generated_flags.is_some();
        if self.library_dirty || !completed && self.library_plan.is_none() {
            return Ok(false);
        }
        Ok(self
            .containing_document(h)?
            .is_some_and(|i| self.documents[i].source.role == crate::sources::SourceRole::Library))
    }

    /// Remember the first element of a library source that an edit changes.
    fn note_library_edit(&mut self, h: Handle) {
        if self.library_change.is_none() && self.came_with_library(h) {
            self.library_change = Some(LibraryChange::Edited(h));
        }
    }

    fn start_model_edit(&mut self) -> Result<()> {
        if self.bound {
            self.begin_edit(true)
        } else if self.model_dirty {
            Ok(())
        } else {
            Err(Error::Pending)
        }
    }

    fn apply_edits(&mut self, edits: &[Edit<'_>], model: bool) -> Result<()> {
        if edits.is_empty() {
            return Ok(());
        }
        if !model && self.supplied_ids.is_some() {
            return Err(Error::Unsupported);
        }
        if !(self.bound || model && self.model_dirty) {
            return Err(Error::Pending);
        }
        let changes = edits
            .iter()
            .map(|edit| self.prepare_edit(edit, model))
            .collect::<Result<Vec<_>>>()?;
        if changes.len() > 1 {
            let mut sites = std::collections::HashSet::new();
            for change in &changes {
                if let Change::Retarget(index, ..) = change {
                    if !sites.insert(*index) {
                        return Err(Error::Duplicate);
                    }
                }
            }
        }
        let mut library = false;
        for change in &changes {
            let h = self.subject(change);
            if self.edits_library(h)? {
                library = true;
                break;
            }
        }
        if self.bound {
            self.begin_edit(model)?;
        }
        self.library_dirty |= library;
        for change in changes {
            self.note_change(&change);
            self.apply_change(change);
        }
        Ok(())
    }

    fn subject(&self, change: &Change) -> Handle {
        match *change {
            Change::Name(h, ..)
            | Change::ShortName(h, ..)
            | Change::End(h, ..)
            | Change::AliasIds(h, ..)
            | Change::Value(h, ..)
            | Change::Clear(h, ..)
            | Change::Visibility(h, ..) => h,
            Change::Retarget(i, ..) => self.sites[i].owner,
        }
    }

    /// Open a loaded model for further elements with identities of their own.
    /// Its own identities become fixed. With `rebind`, names are resolved
    /// again among all elements.
    pub(super) fn open_for_more(&mut self, rebind: bool, ids: Vec<uuid::Uuid>) -> Result<()> {
        let cursor = self.creation_cursor();
        let paths = self.settled_paths()?;
        self.begin_edit(!rebind)?;
        // The further elements can belong to the library.
        self.library_plan = None;
        for (doc, paths) in self.documents.iter_mut().zip(paths) {
            doc.ids = paths;
        }
        let mut fixed = super::identity::RestoredIds::new(ids.into());
        fixed.next_birth = cursor;
        self.supplied_ids = Some(fixed);
        Ok(())
    }

    fn begin_edit(&mut self, model: bool) -> Result<()> {
        // A path ID must refer to the original graph even when its first
        // external read happens after a rename. One query mints a document.
        self.share_path_ids();
        for file in 0..self.documents.len() {
            if let Some(i) = self.text_ids(file)?.iter().position(Option::is_some) {
                match self.library_id_at(file, i) {
                    Ok(_) | Err(Error::Pending | Error::Cycle) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        self.settle_seeds()?;
        self.session.store.retire_generated(self.details.len())?;
        // A pending path was never assigned an ID. Retry after rebinding.
        for doc in &mut self.documents {
            doc.altered = true;
            if doc.resolved.get().is_some_and(|ids| ids.is_err()) {
                doc.resolved.take();
            }
        }
        self.bound = false;
        self.ties.take();
        self.edited = true;
        self.model_dirty = model;
        // Preserve the request, never the old plan or any generated handle.
        self.refresh_request = self
            .generated_flags
            .as_ref()
            .map(super::expand::Expansion::request);
        if let Some(expansion) = self.generated_flags.take() {
            for h in expansion.flow_directions {
                self.apply_change(Change::Clear(h, Field::Direction));
            }
        }
        self.name_roles.take();
        self.other_featurings.take();
        self.passed.clear();
        let open = |i: &usize| model && self.sites[*i].target.is_none();
        self.open_names = (0..self.sites.len()).filter(open).collect();
        self.session.separate.clear();
        self.session.library_generals = Default::default();
        self.session.valued.clear();
        self.session.role_redefinitions.clear();
        if !model {
            for i in 0..self.sites.len() {
                self.invalidate_link(i);
                self.respell_naming_edge(i);
            }
        }
        Ok(())
    }

    pub(super) fn apply_change(&mut self, change: Change) {
        match change {
            Change::Name(element, member, name) => {
                let node = &mut self.session.store.nodes_mut()[element.slot()];
                node.has_name = name.is_some();
                node.name = name.unwrap_or_default();
                if node.kind == Kind::PortDefinition {
                    for edge in node.children.clone() {
                        self.sync_conjugate_name(edge);
                    }
                }
                if let Some(holder) = member {
                    self.sync_member(holder);
                }
            }
            Change::ShortName(element, member, short) => {
                self.session.store.nodes_mut()[element.slot()].short = short;
                if let Some(holder) = member {
                    self.sync_member(holder);
                }
            }
            Change::Retarget(i, text, path) => {
                // This leaves the targets of other references alone.
                if let Ok(at) = self.open_names.binary_search(&i) {
                    self.open_names.remove(at);
                }
                self.invalidate_link(i);
                let site = &mut self.sites[i];
                if site.text != text {
                    site.revision = site.revision.saturating_add(1);
                    site.text = text;
                }
                site.path = path.into();
                self.respell_naming_edge(i);
            }
            Change::End(edge, side, site, value) => {
                if let Some(i) = site {
                    self.sites[i].set_target(value);
                    self.sites[i].installed = value.map(|_| side);
                    self.sites[i].given = value.is_some();
                }
                if side == Field::Source {
                    self.forget_naming_edge(edge);
                    self.session.store.nodes_mut()[edge.slot()].source = value;
                } else {
                    self.session.store.nodes_mut()[edge.slot()].target = value;
                    if value.is_none() {
                        self.forget_naming_edge(edge);
                        if let Some(i) = site {
                            self.respell_naming_edge(i);
                        }
                    }
                }
            }
            Change::AliasIds(h, ids) => {
                let values = self.details[h.slot()].values_mut();
                values.retain(|a| a.field != Field::AliasIds);
                values.extend(ids.into_iter().map(|text| super::Assignment {
                    field: Field::AliasIds,
                    value: Value::Text(text),
                }));
            }
            Change::Visibility(member, value) => {
                self.session.store.nodes_mut()[member.slot()].visibility = value;
            }
            Change::Clear(h, field) => {
                let values = self.details[h.slot()].values_mut();
                values.retain(|a| a.field != field);
            }
            Change::Value(element, field, value) => {
                if field == Field::IsEnd {
                    self.session.store.nodes_mut()[element.slot()].is_end =
                        value == Value::Flag(true);
                }
                let values = self.details[element.slot()].values_mut();
                if let Some(item) = values.iter_mut().find(|a| a.field == field) {
                    item.value = value;
                } else {
                    values.push(super::Assignment { field, value });
                }
            }
        }
    }

    pub(super) fn invalidate_link(&mut self, i: usize) {
        // Clear only the ends that the binder actually wrote. Construction
        // also supplies ends through containment and computed aliases.
        let site = &mut self.sites[i];
        let node = &mut self.session.store.nodes_mut()[site.owner.slot()];
        match site.installed.take() {
            Some(Field::Source) => {
                if let Some(old) = node.source.take() {
                    if let Some(edges) = self.session.separate.get_mut(&old) {
                        edges.retain(|&id| id != site.owner);
                    }
                }
            }
            Some(Field::Target) => node.target = None,
            _ => {}
        }
        site.given = false;
        site.set_target(None);
    }

    fn naming_membership(&self, h: Handle) -> Option<Handle> {
        self.owning_relationship(h).filter(|m| {
            let holder = &self.session.store.nodes()[m.slot()];
            holder.kind.is_a(Kind::OwningMembership) && holder.target == Some(h)
        })
    }

    fn text_change(&self, h: Handle, field: Field, value: Option<&str>) -> Result<Change> {
        self.check_explicit(h)?;
        let default = interchange::string_default(self.kind(h)?, field)?;
        // Requirement identifiers redefine the short name, including the
        // corresponding lookup spelling on an owning membership.
        if field == Field::ReqId {
            return Ok(Change::ShortName(
                h,
                self.naming_membership(h),
                value.map(str::to_owned),
            ));
        }
        match value {
            Some(text) => Ok(Change::Value(h, field, Value::Text(text.into()))),
            None if default.is_none() => Ok(Change::Clear(h, field)),
            None => Err(Error::Missing),
        }
    }

    fn flag_change(&self, h: Handle, field: Field, value: bool) -> Result<Change> {
        self.check_explicit(h)?;
        let kind = self.kind(h)?;
        interchange::boolean_default(kind, field).ok_or(Error::WrongKind)?;
        match field {
            // Usage::mayTimeVary redefines Feature::isVariable as derived.
            Field::IsVariable if kind.is_a(Kind::Usage) => Err(Error::Unsupported),
            // These describe what completion did, which no edit can change.
            Field::IsImplied | Field::IsImpliedIncluded => Err(Error::Unsupported),
            _ => Ok(Change::Value(h, field, Value::Flag(value))),
        }
    }

    fn enum_change(&self, h: Handle, field: Field, value: Option<usize>) -> Result<Change> {
        self.check_explicit(h)?;
        let (literals, default) =
            interchange::enumeration(self.kind(h)?, field).ok_or(Error::WrongKind)?;
        let Some(i) = value else {
            return if default.is_none() && field != Field::Kind {
                Ok(Change::Clear(h, field))
            } else {
                Err(Error::Missing)
            };
        };
        let literal = *literals.get(i).ok_or(Error::Unsupported)?;
        if field == Field::Visibility {
            return Ok(Change::Visibility(h, Visibility::parse(literal)?));
        }
        Ok(Change::Value(h, field, Value::Text(literal.into())))
    }

    fn end_change(&self, edge: Handle, side: Field, value: Option<Handle>) -> Result<Change> {
        self.check_explicit(edge)?;
        let item = self.session.store.narrow(edge, Kind::Relationship)?;
        let kind = item.kind;
        // A connector or association derives its participants from its ends.
        // Writing the projected list cannot specify the required graph edits.
        if kind == Kind::Dependency || kind.is_a(Kind::Association) || kind.is_a(Kind::Connector) {
            return Err(Error::Unsupported);
        }
        if let Some(h) = value {
            self.check_explicit(h)?;
        }
        let Some((field, expected)) = crate::builder::stored_end(kind, side) else {
            let current = if side == Field::Source {
                item.source
            } else {
                item.target
            };
            return if current == value {
                Ok(Change::End(edge, side, None, current))
            } else {
                Err(Error::WrongKind)
            };
        };
        let mut sites = self.sites_of(edge).filter(|(_, s)| {
            super::reference_route(kind, s.field).is_some_and(|route| route.write == field)
        });
        let site = sites.next().map(|(i, _)| i);
        if let Some(h) = value {
            self.session.store.narrow(h, expected)?;
        }
        Ok(Change::End(edge, side, site, value))
    }

    fn reference_index(&self, h: Handle, field: Field, position: Option<usize>) -> Result<usize> {
        self.check_explicit(h)?;
        let route = super::reference_route(self.kind(h)?, field).ok_or(Error::WrongKind)?;
        if route.computed || route.many && position.is_none() {
            return Err(Error::Unsupported);
        }
        self.location(h).map_err(|_| Error::Unsupported)?;
        let mut sites = self.sites_of(h).filter(|(_, site)| site.field == field);
        if let Some(position) = position {
            let site = sites.find(|(_, site)| site.position == position);
            return site.map(|(i, _)| i).ok_or(Error::Missing);
        }
        let (index, _) = sites.next().ok_or(Error::Unsupported)?;
        if sites.next().is_some() {
            return Err(Error::Unsupported);
        }
        Ok(index)
    }

    fn path_change(index: usize, text: &str) -> Result<Change> {
        Ok(Change::Retarget(index, text.into(), segments(text)?.into()))
    }

    fn prepare_edit(&self, edit: &Edit<'_>, model: bool) -> Result<Change> {
        let (element, kind, value) = match *edit {
            Edit::Name(h, _) | Edit::DeclaredName(h, _) | Edit::DeclaredShortName(h, _) => {
                self.check_explicit(h)?;
                let node = self.session.store.get(h)?;
                // A membership stores its alias separately from the
                // element's declared name.
                if node.kind.is_a(Kind::Membership) {
                    let (field, value) = match *edit {
                        Edit::DeclaredName(_, v) if model => (Field::DeclaredName, v),
                        Edit::DeclaredShortName(_, v) if model => (Field::DeclaredShortName, v),
                        _ => return Err(Error::Unsupported),
                    };
                    return Ok(match value {
                        Some(v) => Change::Value(h, field, Value::Text(v.to_owned())),
                        None => Change::Clear(h, field),
                    });
                }
                let member = self.naming_membership(h);
                return match *edit {
                    Edit::Name(_, name)
                        if node.has_name
                            && !node.name.is_empty()
                            && !name.is_empty()
                            && member.is_some_and(|m| {
                                self.session.store.nodes()[m.slot()].name == node.name
                            }) =>
                    {
                        Ok(Change::Name(h, member, Some(name.into())))
                    }
                    Edit::DeclaredName(_, name) if model => {
                        Ok(Change::Name(h, member, name.map(str::to_owned)))
                    }
                    Edit::DeclaredShortName(_, name) if model => {
                        Ok(Change::ShortName(h, member, name.map(str::to_owned)))
                    }
                    _ => Err(Error::Unsupported),
                };
            }
            Edit::Typing(h, text) => {
                return Self::path_change(self.reference_index(h, Field::Type, None)?, text)
            }
            Edit::Retarget(h, field, text) => {
                return Self::path_change(self.reference_index(h, field, None)?, text)
            }
            Edit::RetargetSite {
                owner,
                field,
                position,
                span,
                revision,
                path,
            } => {
                let index = self.reference_index(owner, field, Some(position))?;
                let site = &self.sites[index];
                if site.span != span || site.revision != revision {
                    return Err(Error::StaleReference);
                }
                // Revisions saturate. Reusing the last revision could revive
                // an old snapshot when a spelling and its target return.
                if revision == u32::MAX {
                    return Err(Error::Limit);
                }
                return Self::path_change(index, path);
            }
            Edit::MemberName(h, name) | Edit::MemberShortName(h, name) => {
                self.check_explicit(h)?;
                if self.kind(h)? != Kind::Membership {
                    return Err(Error::WrongKind);
                }
                let value = name.map(str::to_owned);
                return Ok(if matches!(edit, Edit::MemberName(..)) {
                    Change::Name(h, None, value)
                } else {
                    Change::ShortName(h, None, value)
                });
            }
            Edit::AliasIds(h, ids) => {
                self.check_explicit(h)?;
                let mut unique = std::collections::HashSet::with_capacity(ids.len());
                if !ids.iter().all(|id| unique.insert(id)) {
                    return Err(Error::Duplicate);
                }
                return Ok(Change::AliasIds(h, ids.to_vec()));
            }
            Edit::Source(edge, value) if model => {
                return self.end_change(edge, Field::Source, value)
            }
            Edit::Target(edge, target) if model => {
                return self.end_change(edge, Field::Target, Some(target))
            }
            Edit::ClearTarget(edge) if model => return self.end_change(edge, Field::Target, None),
            Edit::Source(..) | Edit::Target(..) | Edit::ClearTarget(..) => {
                return Err(Error::Unsupported)
            }
            Edit::Flag(h, field, v) => return self.flag_change(h, field, v),
            Edit::Enumeration(h, field, v) => return self.enum_change(h, field, v),
            Edit::Composite(h, v) => return self.flag_change(h, Field::IsComposite, v),
            Edit::Abstract(h, v) => return self.flag_change(h, Field::IsAbstract, v),
            Edit::Variation(h, v) => return self.flag_change(h, Field::IsVariation, v),
            Edit::Direction(h, value) => return self.enum_change(h, Field::Direction, value),
            Edit::MembershipVisibility(h, i) => {
                self.session.store.narrow(h, Kind::Membership)?;
                return self.enum_change(h, Field::Visibility, Some(i));
            }
            Edit::Boolean(h, v) => (h, Kind::LiteralBoolean, Value::Flag(v)),
            Edit::Integer(h, v) => (h, Kind::LiteralInteger, Value::Text(v.to_string())),
            Edit::IntegerText(h, text) => {
                let digits = text.strip_prefix('-').unwrap_or(text);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(Error::Unsupported);
                }
                (h, Kind::LiteralInteger, Value::Text(text.into()))
            }
            Edit::Real(h, v) if v.is_finite() => {
                (h, Kind::LiteralRational, Value::Text(v.to_string()))
            }
            Edit::Real(_, _) => return Err(Error::Unsupported),
            Edit::String(h, v) => return self.text_change(h, Field::Value, Some(v)),
            Edit::Text(h, field, value) => return self.text_change(h, field, value),
        };
        self.check_explicit(element)?;
        self.session.store.narrow(element, kind)?;
        Ok(Change::Value(element, Field::Value, value))
    }
}
