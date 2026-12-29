//! Deterministic identifiers of standard library declarations. Use the same
//! containment walk with construction names and with resolved member names.
use crate::builder::{Build, Field, Id};
use crate::{Error, Kind, Result};
use sha1_smol::Sha1;
use std::collections::HashSet;
use uuid::{Builder, Uuid};

#[doc(hidden)]
pub fn append_name(path: &mut String, name: &str) {
    if !path.is_empty() {
        path.push_str("::");
    }
    let letter = |b: u8| b.is_ascii_alphabetic() || b == b'_';
    if name.as_bytes().first().is_some_and(|&b| letter(b))
        && name.bytes().all(|b| letter(b) || b.is_ascii_digit())
    {
        path.push_str(name);
        return;
    }
    path.push('\'');
    for c in name.chars() {
        match c {
            '\u{08}' => path.push_str("\\b"),
            '\t' => path.push_str("\\t"),
            '\n' => path.push_str("\\n"),
            '\u{0c}' => path.push_str("\\f"),
            '\r' => path.push_str("\\r"),
            '"' | '\'' | '\\' => {
                path.push('\\');
                path.push(c);
            }
            _ => path.push(c),
        }
    }
    path.push('\'');
}

fn append_number(path: &mut String, n: usize) {
    if n > 9 {
        append_number(path, n / 10);
    }
    path.push((b'0' + (n % 10) as u8) as char);
}

pub(crate) struct Item {
    pub kind: Kind,
    pub owner: Option<Id>,
    pub standard: bool,
}

// The two callers use different storage and name providers. Both keep
// source-local IDs and the order of the two containment lists.
pub(crate) trait Containment {
    fn len(&self) -> usize;
    fn reserved_before_generated(&self, _owner: Id) -> bool {
        false
    }
    fn item(&self, id: Id) -> Result<Item>;
    fn children(&self, id: Id, field: Field) -> impl Iterator<Item = Id> + '_;
    fn member_name(&self, membership: Id, child: Id) -> Result<Option<&str>>;
}

impl Containment for Build {
    fn len(&self) -> usize {
        self.nodes.len()
    }
    fn item(&self, id: Id) -> Result<Item> {
        let n = self.nodes.get(id.0 as usize).ok_or(Error::Foreign)?;
        Ok(Item {
            kind: n.kind,
            owner: n.owner,
            standard: n.kind.is_a(Kind::LibraryPackage) && n.flag(Field::IsStandard),
        })
    }
    fn children(&self, id: Id, field: Field) -> impl Iterator<Item = Id> + '_ {
        self[id].elements(field)
    }
    fn member_name(&self, membership: Id, child: Id) -> Result<Option<&str>> {
        let element = self.nodes.get(child.0 as usize).ok_or(Error::Foreign)?;
        Ok(self[membership]
            .text(Field::MemberName)
            .filter(|s| !s.is_empty())
            .or_else(|| element.text(Field::DeclaredName).filter(|s| !s.is_empty())))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Segment<'a> {
    Root,
    Named(&'a str),
    Membership(&'a str),
    Ordinal(usize),
}

struct Step<'a> {
    id: Id,
    prefix: usize,
    segment: Segment<'a>,
    library: Option<Uuid>,
}

/// The path of the current step. The stack visits each subtree before its next
/// sibling, so a single buffer retains all prefixes still needed.
#[derive(Default)]
struct Path {
    text: String,
    prefix: usize,
    // The hashed beginnings of the path in ascending length. A deep path
    // costs each element below it only a segment and not the whole text.
    hashed: Vec<(usize, Uuid, Sha1)>,
}

impl Path {
    fn follow(&mut self, step: &Step) {
        self.prefix = step.prefix;
        self.text.truncate(step.prefix);
        while self.hashed.last().is_some_and(|h| h.0 > step.prefix) {
            self.hashed.pop();
        }
        step.segment.append(&mut self.text);
    }

    /// The version 5 UUID of the path in this namespace.
    fn id(&mut self, namespace: Uuid) -> Uuid {
        while self.hashed.last().is_some_and(|h| h.1 != namespace) {
            self.hashed.pop();
        }
        let (length, mut hash) = match self.hashed.last() {
            Some((length, _, hash)) => (*length, hash.clone()),
            None => (0, Sha1::from(namespace.as_bytes())),
        };
        let (before, segment) = self.text.as_bytes().split_at(self.prefix);
        if length < self.prefix || self.hashed.is_empty() {
            hash.update(&before[length..]);
            self.hashed.push((self.prefix, namespace, hash.clone()));
        }
        hash.update(segment);
        let [id @ .., _, _, _, _] = hash.digest().bytes();
        Builder::from_sha1_bytes(id).into_uuid()
    }
}

impl Segment<'_> {
    pub(crate) fn append(self, path: &mut String) {
        match self {
            Segment::Root => {}
            Segment::Named(text) => append_name(path, text),
            Segment::Membership(text) => {
                append_name(path, text);
                path.push_str("/owningMembership");
            }
            Segment::Ordinal(n) => {
                path.push('/');
                append_number(path, n);
            }
        }
    }
}

// Schedule both containment lists. The first owning membership with an
// owned member determines the package that can name the file's root.
fn schedule<'a>(
    model: &'a impl Containment,
    step: &Step<'a>,
    length: usize,
    library: Option<Uuid>,
    source_len: usize,
    named: &mut [bool],
    pending: &mut Vec<Step<'a>>,
) -> Result<Option<Id>> {
    let mut first_member = None;
    // In source order, only the first owned member with a given name
    // can use the qualified spelling. The others use ordinal paths.
    let qualified = matches!(step.segment, Segment::Root | Segment::Named(_));
    let mut siblings = HashSet::new();
    let mut shorten = pending.len();
    let mut gap = None;
    for (index, id) in model
        .children(step.id, Field::OwnedRelationship)
        .enumerate()
    {
        let relation = model.item(id)?;
        if relation.owner != Some(step.id) {
            return Err(Error::Foreign);
        }
        // Standard library paths count only actual relationships (KerML 9.1).
        // Elsewhere reserve a vacated default membership so generated
        // relationships and their descendants cannot reuse retired IDs.
        let offset = if library.is_none() && (id.0 as usize) >= source_len {
            *gap.get_or_insert_with(|| usize::from(model.reserved_before_generated(step.id)))
        } else {
            0
        };
        let mut segment = Segment::Ordinal(index + 1 + offset);
        if qualified && relation.kind.is_a(Kind::OwningMembership) {
            for (n, child) in model.children(id, Field::OwnedRelatedElement).enumerate() {
                first_member.get_or_insert(child);
                if let Some(name) = model.member_name(id, child)? {
                    if siblings.insert(name) {
                        named[child.0 as usize] = true;
                        if n == 0 {
                            segment = Segment::Membership(name);
                        }
                    }
                }
            }
        }
        pending.push(Step {
            id,
            prefix: length,
            segment,
            library,
        });
    }
    for (index, id) in model
        .children(step.id, Field::OwnedRelatedElement)
        .enumerate()
    {
        let child = model.item(id)?;
        if child.owner != Some(step.id) {
            return Err(Error::Foreign);
        }
        let (prefix, segment) = if named[id.0 as usize] {
            let name = model.member_name(step.id, id)?.ok_or(Error::Missing)?;
            (step.prefix, Segment::Named(name))
        } else {
            (length, Segment::Ordinal(index + 1))
        };
        pending.push(Step {
            id,
            prefix,
            segment,
            library,
        });
        // A named member removes its membership's suffix. Process
        // children that still need that suffix before shortening.
        if prefix < length {
            let end = pending.len() - 1;
            pending.swap(shorten, end);
            shorten += 1;
        }
    }

    Ok(first_member)
}

/// A slot per local record, indexed by `Id`. A missing value leaves the
/// record alone. No other IDs are generated here.
pub fn library_ids(model: &Build, entry: &str) -> Result<Vec<Option<Uuid>>> {
    if !model.is_finished() || !model.issues.is_empty() {
        return Err(Error::Unsupported);
    }
    assign(model, entry)
}

/// Whether [library_ids] has a path for each record: all have one place below
/// a root, and the owner that this place says.
pub(crate) fn check(model: &Build, entry: &str) -> Result<()> {
    package_id(entry, "")?;
    let mut visited = vec![false; model.nodes.len()];
    let mut pending = roots(model, model.nodes.len())?;
    while let Some(id) = pending.pop() {
        if std::mem::replace(&mut visited[id.0 as usize], true) {
            return Err(Error::Duplicate);
        }
        for field in [Field::OwnedRelationship, Field::OwnedRelatedElement] {
            for child in model[id].elements(field) {
                let node = model.nodes.get(child.0 as usize).ok_or(Error::Foreign)?;
                if node.owner != Some(id) {
                    return Err(Error::Foreign);
                }
                pending.push(child);
            }
        }
    }
    (!visited.contains(&false))
        .then_some(())
        .ok_or(Error::Cycle)
}

/// The identity of a standard library package at this path.
#[doc(hidden)]
pub fn package_id(entry: &str, path: &str) -> Result<Uuid> {
    let base = match entry {
        "kerml" => "https://www.omg.org/spec/KerML/",
        "sysml" => "https://www.omg.org/spec/SysML/",
        _ => return Err(Error::Unsupported),
    };
    let url = format!("{base}{path}");
    Ok(Uuid::new_v5(&Uuid::NAMESPACE_URL, url.as_bytes()))
}

pub(crate) fn assign(model: &impl Containment, entry: &str) -> Result<Vec<Option<Uuid>>> {
    package_id(entry, "")?;
    let mut ids = vec![None; model.len()];
    let mut visited = vec![false; ids.len()];
    let mut named = vec![false; ids.len()];
    let mut pending = Vec::new();
    let mut path = Path::default();

    for i in 0..model.len() {
        let root_id = Id(i as u32);
        let root = model.item(root_id)?;
        if root.owner.is_some() {
            continue;
        }
        let mut first_member = None;
        pending.push(Step {
            id: root_id,
            prefix: 0,
            segment: Segment::Root,
            library: None,
        });
        while let Some(step) = pending.pop() {
            let at = step.id.0 as usize;
            let node = model.item(step.id)?;
            if std::mem::replace(&mut visited[at], true) {
                return Err(Error::Duplicate);
            }
            path.follow(&step);
            let mut library = step.library;
            if node.kind.is_a(Kind::LibraryPackage) {
                // A nested library starts its own scope, even when it
                // provides no deterministic namespace for descendants.
                library = None;
                if matches!(step.segment, Segment::Named(_)) && node.standard {
                    let uuid = package_id(entry, &path.text)?;
                    ids[at] = Some(uuid);
                    library = Some(uuid);
                    if first_member == Some(step.id) && root.kind.is_a(Kind::Namespace) {
                        ids[i] = Some(Uuid::new_v5(
                            &uuid,
                            format!("{}/owner", path.text).as_bytes(),
                        ));
                    }
                    // A top-level package's membership is outside the package.
                    // Within an outer standard library, it already has that ID.
                    if step.library.is_none() {
                        let owner = node.owner.ok_or(Error::Missing)?;
                        if model.children(owner, Field::OwnedRelatedElement).next() == Some(step.id)
                        {
                            ids[owner.0 as usize] = Some(Uuid::new_v5(
                                &uuid,
                                format!("{}/owningMembership", path.text).as_bytes(),
                            ));
                        }
                    }
                }
            } else if let Some(uuid) = library {
                ids[at] = Some(path.id(uuid));
            }

            let first = schedule(
                model,
                &step,
                path.text.len(),
                library,
                model.len(),
                &mut named,
                &mut pending,
            )?;
            if step.id == root_id {
                first_member = first;
            }
        }
    }
    if visited.contains(&false) {
        return Err(Error::Cycle);
    }
    Ok(ids)
}

/// Identity of the element with this number in a document or a model.
pub(crate) fn numbered_id(seed: Uuid, n: usize) -> Uuid {
    Uuid::new_v5(&seed, n.to_string().as_bytes())
}

// A restored document can supply any UUID, including one that is given
// later. Probe deterministically in the occupied ID's namespace.
pub(crate) fn vacant_id(mut id: Uuid, held: &mut HashSet<Uuid>) -> Uuid {
    while !held.insert(id) {
        id = Uuid::new_v5(&id, b"occupied");
    }
    id
}

/// Whether an identity occurs twice. Look at one part after the other, so
/// that the set stays small.
pub(crate) fn repeats(ids: &[Uuid]) -> bool {
    const PARTS: u8 = 16;
    let mut held = HashSet::new();
    (0..PARTS).any(|part| {
        held.clear();
        let mut part = ids.iter().filter(|id| id.as_bytes()[15] % PARTS == part);
        part.any(|&id| !id.is_nil() && !held.insert(id))
    })
}

/// Replace what a path gave to these slots if another element holds it, which
/// only a restored element can.
pub(crate) fn vacate(ids: &mut [Uuid], given: impl Fn(usize) -> bool) {
    if !repeats(ids) {
        return;
    }
    let fixed = ids.iter().enumerate().filter(|&(slot, _)| !given(slot));
    let mut held: HashSet<Uuid> = fixed.map(|(_, id)| *id).collect();
    for (slot, id) in ids.iter_mut().enumerate() {
        if given(slot) && !id.is_nil() {
            *id = vacant_id(*id, &mut held);
        }
    }
}

/// The records without an owner. Only an element of the source can be one.
pub(crate) fn roots(model: &impl Containment, source_len: usize) -> Result<Vec<Id>> {
    let mut roots = Vec::new();
    for i in 0..model.len() {
        if model.item(Id(i as u32))?.owner.is_none() {
            if i >= source_len {
                return Err(Error::Missing);
            }
            roots.push(Id(i as u32));
        }
    }
    Ok(roots)
}

/// Fill the nil slots after those of the source with path IDs, scoped to the
/// nearest standard library package or the root of their model. Return the
/// roots below which a pending name prevented a complete walk. Slots without
/// an ID remain nil and cannot be exposed as element identities. The same
/// goes for a missing source identity. It indicates a pending library path
/// and cannot supply a namespace for descendants.
pub(crate) fn append_ids(
    model: &impl Containment,
    roots: &[Id],
    ids: &mut [Uuid],
    source_len: usize,
) -> Result<Vec<Id>> {
    let mut named = vec![false; ids.len()];
    let mut open = Vec::new();
    let mut path = Path::default();
    let mut pending = Vec::new();
    for &root in roots {
        let namespace = ids[root.0 as usize];
        let mut complete = true;
        pending.push(Step {
            id: root,
            prefix: 0,
            segment: Segment::Root,
            library: None,
        });
        while let Some(step) = pending.pop() {
            path.follow(&step);
            let at = step.id.0 as usize;
            let mut scope = step.library;
            if ids[at].is_nil() {
                if at < source_len {
                    continue;
                }
                ids[at] = path.id(scope.unwrap_or(namespace));
            }
            let item = model.item(step.id)?;
            if item.kind.is_a(Kind::LibraryPackage) {
                let standard = item.standard && matches!(step.segment, Segment::Named(_));
                scope = standard.then_some(ids[at]);
            }
            // An unknown name can shadow later siblings. Earlier siblings
            // already queued by schedule and other roots keep their paths.
            match schedule(
                model,
                &step,
                path.text.len(),
                scope,
                source_len,
                &mut named,
                &mut pending,
            ) {
                Ok(_) => {}
                Err(Error::Pending) => complete = false,
                Err(error) => return Err(error),
            }
        }
        if !complete {
            open.push(root);
        }
    }
    Ok(open)
}
