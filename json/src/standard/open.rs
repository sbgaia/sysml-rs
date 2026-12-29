//! References to elements that are not there, and what they leave unknown.
use super::super::fields::columns;
use super::{Property, Standard, Stop};
use crate::builder::{reference_route, SourceSpan};
use crate::{batch::Site, Batch, Column};
use crate::{Handle, Kind};
use std::collections::HashMap;
use std::io::Write;
use uuid::Uuid;

/// The open references of a model. Empty if all are resolved.
#[derive(Default)]
pub(super) struct Open<'a> {
    /// All references of each element that names a missing one by identity.
    ends: HashMap<Handle, Vec<&'a Site>>,
    /// The elements whose derived references can depend on a missing element.
    affected: Vec<bool>,
}

/// The identity in the place of a name, which only a file of this form gives.
pub(super) fn identity(site: &Site) -> Option<Uuid> {
    let text = site.text.strip_prefix('\'')?.strip_suffix('\'')?;
    let read = || Uuid::try_parse(text).ok();
    (site.span == SourceSpan::ABSENT).then(read)?
}

impl<'a> Open<'a> {
    pub(super) fn new(batch: &'a Batch) -> Self {
        let mut open = Self::default();
        let sites = batch.references().iter();
        let missing: Vec<_> = sites.filter(|site| site.target.is_none()).collect();
        if missing.is_empty() {
            return open;
        }
        for site in &missing {
            if identity(site).is_some() {
                open.ends.entry(site.owner).or_default();
            }
        }
        for site in batch.references() {
            if let Some(ends) = open.ends.get_mut(&site.owner) {
                ends.push(site);
            }
        }
        // A type depends on what it owns and refers to, and the reverse, so
        // the elements below it share its answer. A package depends on its
        // imports and aliases but not on its other members.
        let nodes = batch.nodes();
        let mut users = HashMap::<usize, Vec<usize>>::new();
        let mut depends = |on: Handle, user: usize| {
            let (on, user) = (whole(batch, on.slot()), whole(batch, user));
            if on != user {
                users.entry(on).or_default().push(user);
            }
        };
        for (slot, node) in nodes.iter().enumerate() {
            if !node.kind.is_a(Kind::Relationship) || node.kind.is_a(Kind::OwningMembership) {
                continue;
            }
            for end in [node.source, node.target].into_iter().flatten() {
                depends(end, slot);
            }
        }
        for (h, tail) in batch.dependency_tails() {
            tail.iter().for_each(|&end| depends(end, h.slot()));
        }
        let mut reached = vec![false; nodes.len()];
        let mut pending: Vec<_> = missing
            .iter()
            .map(|s| whole(batch, s.owner.slot()))
            .collect();
        while let Some(slot) = pending.pop() {
            if !std::mem::replace(&mut reached[slot], true) {
                pending.extend(users.get(&slot).into_iter().flatten());
            }
        }
        let affected = |slot| reached[whole(batch, slot)];
        open.affected = (0..nodes.len()).map(affected).collect();
        open
    }

    pub(super) fn affects(&self, h: Handle) -> bool {
        self.affected.get(h.slot()) == Some(&true)
    }

    pub(super) fn ends(&self, h: Handle) -> &[&'a Site] {
        self.ends.get(&h).map_or(&[], Vec::as_slice)
    }
}

/// The outermost type around an element, or the element itself. A
/// relationship outside of types belongs to its owner.
fn whole(batch: &Batch, slot: usize) -> usize {
    let nodes = batch.nodes();
    let mut found = slot;
    let mut current = slot;
    while let Some(parent) = nodes[current].parent.map(Handle::slot) {
        let kind = nodes[parent].kind;
        let relationship = found == current && nodes[current].kind.is_a(Kind::Relationship);
        if kind.is_a(Kind::Type) || relationship {
            found = parent;
        }
        current = parent;
    }
    found
}

impl Standard<'_> {
    /// Write an end that has the identity of a missing element.
    pub(super) fn open_end(
        &self,
        h: Handle,
        property: &Property,
        out: &mut Vec<u8>,
    ) -> Result<bool, Stop> {
        let Some(sites) = self.open.ends.get(&h) else {
            return Ok(false);
        };
        let kind = self.batch.kind(h)?;
        let end = columns(kind).iter().find_map(|&column| match column {
            Column::End(_, side, many) if column.name() == property.name => Some((side, many)),
            _ => None,
        });
        let Some((side, many)) = end else {
            return Ok(false);
        };
        let ids: Vec<_> = sites
            .iter()
            .filter(|site| {
                reference_route(kind, site.field).is_some_and(|route| route.root == side.field())
            })
            .filter_map(|site| match site.target {
                Some(target) => Some(self.ids[target.slot()]),
                None => identity(site),
            })
            .collect();
        if ids.is_empty() {
            return Ok(false);
        }
        let ids = ids.iter().map(|id| format!("{{\"@id\":\"{id}\"}}"));
        let text = ids.collect::<Vec<_>>().join(",");
        if many {
            write!(out, "[{text}]")?;
        } else {
            out.write_all(text.as_bytes())?;
        }
        Ok(true)
    }
}
