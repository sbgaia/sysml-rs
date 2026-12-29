//! Keep the implicit multiplicities of SysML 7.6.3 and 7.13.2 in step with
//! edits. An untouched usage is always settled, so only edits need a check.
use super::{Batch, Change, Error, Field, Handle, Kind, Result};
use crate::builder::{default_multiplicity_kind, suppresses_default_multiplicity};
use crate::store::Node;
use std::collections::{BTreeMap, BTreeSet};

/// What the graph alone cannot tell. An implicit pair looks like an
/// authored bare multiplicity, and imported data may omit the default.
#[derive(Clone, Default)]
pub(in crate::batch) struct Defaults {
    // Each implicit pair is a ring from its usage to the membership, the
    // multiplicity and back. It survives while the pair is detached.
    pub(in crate::batch) rings: BTreeMap<Handle, Handle>,
    // Restored usages without the multiplicity the text would imply, and
    // whether that was for an end. A change of role is a new occasion.
    omitted: BTreeMap<Handle, bool>,
    touched: BTreeSet<Handle>,
}

impl Defaults {
    pub(in crate::batch) fn record(&mut self, usage: Handle, edge: Handle, item: Handle) {
        self.rings
            .extend([(usage, edge), (edge, item), (item, usage)]);
    }

    /// The same provenance under the handles of a settled copy.
    pub(in crate::batch) fn copy(&self, local: impl Fn(Handle) -> Result<Handle>) -> Result<Self> {
        Ok(Self {
            rings: self
                .rings
                .iter()
                .map(|(&a, &b)| Ok((local(a)?, local(b)?)))
                .collect::<Result<_>>()?,
            omitted: self
                .omitted
                .iter()
                .map(|(&h, &end)| Ok((local(h)?, end)))
                .collect::<Result<_>>()?,
            touched: BTreeSet::new(),
        })
    }

    // The usage whose implicit pair contains this record.
    fn usage(&self, h: Handle, nodes: &[Node]) -> Option<Handle> {
        let next = *self.rings.get(&h)?;
        match nodes[h.slot()].kind {
            Kind::OwningMembership => self.rings.get(&next).copied(),
            Kind::Multiplicity => Some(next),
            _ => None,
        }
    }
}

impl Batch {
    pub(super) fn touch(&mut self, h: Handle) {
        if self.session.store.nodes()[h.slot()].kind.is_a(Kind::Usage) {
            self.defaults.touched.insert(h);
        }
    }

    // An edited implicit pair becomes the user's own multiplicity.
    fn claim_default(&mut self, h: Handle) {
        if let Some(usage) = self.defaults.usage(h, self.session.store.nodes()) {
            let mut next = Some(usage);
            while let Some(h) = next {
                next = self.defaults.rings.remove(&h);
            }
        }
    }

    pub(super) fn note_change(&mut self, change: &Change) {
        let h = self.subject(change);
        self.note_library_edit(h);
        self.claim_default(h);
        // Changed by isEnd on the usage, or by isImplied or the source of its
        // subsetting.
        self.touch(h);
        if let Some(owner) = self.owning_related_element(h) {
            self.touch(owner);
        }
    }

    // Call before the move, while the old containment is still visible.
    pub(super) fn note_move(&mut self, child: Handle, parent: Option<Handle>) {
        for h in parent.into_iter().chain([child]) {
            self.note_library_edit(h);
        }
        let nodes = self.session.store.nodes();
        let node = &nodes[child.slot()];
        let old = node.parent;
        let mut near = node.children.clone();
        for h in old.into_iter().chain(parent) {
            near.push(h);
            near.extend(nodes[h.slot()].parent);
        }
        let default = self.defaults.usage(child, nodes);
        let edge = default.and_then(|usage| self.defaults.rings.get(&usage).copied());
        let place = if edge == Some(child) { default } else { edge };
        near.extend(default);
        near.push(child);
        for h in near {
            self.touch(h);
        }
        // Detaching part of an implicit pair or putting it back does not author
        // anything. The pair stays only while the usage implies it.
        if default.is_none() || parent.is_some() && parent != place {
            for h in old.into_iter().chain(parent).chain([child]) {
                self.claim_default(h);
            }
        }
    }

    fn has_multiplicity(&self, edge: Handle) -> bool {
        let nodes = self.session.store.nodes();
        nodes[edge.slot()].kind.is_a(Kind::Membership)
            && self
                .related_children(edge, true)
                .any(|h| nodes[h.slot()].kind.is_a(Kind::Multiplicity))
    }

    // Leave room for a default pair suppressed by a plain subsetting.
    // This reserves ordinals only. It never marks an imported record
    // implicit or establishes that a pair previously existed.
    pub(in crate::batch) fn reserves_default(&self, usage: Handle) -> bool {
        let nodes = self.session.store.nodes();
        let node = &nodes[usage.slot()];
        if node.is_end
            || !default_multiplicity_kind(node.kind)
            || self
                .owner_through(usage, Kind::FeatureMembership, Kind::Type)
                .is_none()
        {
            return false;
        }
        let mut subset = false;
        for edge in self.owned_relationships(usage, Kind::Subsetting) {
            if edge.slot() >= self.details.len() || self.flag(edge, Field::IsImplied) {
                continue;
            }
            if nodes[edge.slot()].kind.is_a(Kind::Redefinition) {
                return false;
            }
            subset = true;
        }
        subset
            && !self
                .related_children(usage, false)
                .any(|edge| edge.slot() < self.details.len() && self.has_multiplicity(edge))
    }

    // The conditions applied by construction, ignoring the implicit pair.
    fn implies_multiplicity(&self, usage: Handle, default: Option<Handle>) -> bool {
        let nodes = self.session.store.nodes();
        let node = &nodes[usage.slot()];
        let eligible = node.is_end
            || default_multiplicity_kind(node.kind)
                && self
                    .owner_through(usage, Kind::FeatureMembership, Kind::Type)
                    .is_some();
        // A subsetting moved without its source is not an owned subsetting.
        let suppressed = !node.is_end
            && self
                .owned_relationships(usage, Kind::Subsetting)
                .any(|edge| {
                    suppresses_default_multiplicity(nodes[edge.slot()].kind)
                        && !self.flag(edge, Field::IsImplied)
                });
        eligible
            && !suppressed
            && !self
                .related_children(usage, false)
                .any(|edge| Some(edge) != default && self.has_multiplicity(edge))
    }

    /// Every implicit pair by position, attached or not.
    pub(in crate::batch) fn implicit_multiplicities(&self) -> Vec<[usize; 3]> {
        let nodes = self.session.store.nodes();
        let rings = &self.defaults.rings;
        rings
            .iter()
            .filter(|(h, _)| nodes[h.slot()].kind.is_a(Kind::Usage))
            .filter_map(|(usage, edge)| Some([usage.slot(), edge.slot(), rings.get(edge)?.slot()]))
            .collect()
    }

    /// Record the pairs saved beside a document, or return the first usage
    /// whose pair does not fit the graph. Positions start at the first slot.
    pub(in crate::batch) fn restore_implicit_multiplicities(
        &mut self,
        first: usize,
        pairs: &[[usize; 3]],
    ) -> std::result::Result<(), usize> {
        for &pair in pairs {
            let refused = pair[0];
            let [Ok(usage), Ok(edge), Ok(item)] = pair.map(|i| {
                let slot = first.checked_add(i).ok_or(Error::Missing)?;
                self.session.store.at(slot)
            }) else {
                return Err(refused);
            };
            let nodes = self.session.store.nodes();
            let [u, e, i] = [usage, edge, item].map(|h| &nodes[h.slot()]);
            let fits = u.kind.is_a(Kind::Usage)
                && e.kind == Kind::OwningMembership
                && i.kind == Kind::Multiplicity
                && e.parent.is_none_or(|h| h == usage)
                && i.parent.is_none_or(|h| h == edge)
                && [usage, edge, item]
                    .iter()
                    .all(|h| !self.defaults.rings.contains_key(h));
            if !fits {
                return Err(refused);
            }
            self.defaults.record(usage, edge, item);
        }
        Ok(())
    }

    /// Recognise the defaults in a file that cannot mark them. The grammar has
    /// no bare multiplicity for a usage (SysML 8.2.2.9.1 has one for individual
    /// definitions only), so one that the usage implies is its default.
    pub(in crate::batch) fn recognise_implicit_multiplicities(&mut self, first: usize) {
        let nodes = self.session.store.nodes();
        let bare = |h: Handle| {
            let node = &nodes[h.slot()];
            node.kind == Kind::Multiplicity
                && !node.has_name
                && node.short.is_none()
                && node.children.is_empty()
        };
        let mut found = Vec::new();
        for usage in self.explicit_elements().skip(first) {
            if !nodes[usage.slot()].kind.is_a(Kind::Usage) {
                continue;
            }
            for edge in self.related_children(usage, false) {
                let mut items = self.related_children(edge, true);
                if let (Some(item), None) = (items.next(), items.next()) {
                    if nodes[edge.slot()].kind == Kind::OwningMembership
                        && bare(item)
                        && self.implies_multiplicity(usage, Some(edge))
                    {
                        found.push((usage, edge, item));
                    }
                }
            }
        }
        for (usage, edge, item) in found {
            self.defaults.record(usage, edge, item);
        }
    }

    /// Remember where restored data differs from the text rules. Later
    /// edits must not add a multiplicity the document never had.
    pub(in crate::batch) fn note_omitted_multiplicities(&mut self) {
        self.defaults.omitted = self
            .explicit_elements()
            .skip(self.settled)
            .map(|h| (h, &self.session.store.nodes()[h.slot()]))
            .filter(|&(h, node)| node.kind.is_a(Kind::Usage) && self.implies_multiplicity(h, None))
            .map(|(h, node)| (h, node.is_end))
            .collect();
    }

    /// Settle every touched usage after the whole edit, before indexing.
    /// The pair is created once and then only detached, put back or moved
    /// behind members attached later.
    pub(in crate::batch) fn settle_multiplicities(&mut self) -> Result<()> {
        while let Some(&usage) = self.defaults.touched.first() {
            let default = self.defaults.rings.get(&usage).copied();
            let end = self.session.store.nodes()[usage.slot()].is_end;
            let implied = self.defaults.omitted.get(&usage) != Some(&end)
                && self.implies_multiplicity(usage, default);
            let pair = match default {
                Some(edge) => {
                    let item = self.defaults.rings.get(&edge).ok_or(Error::Missing)?;
                    Some((edge, *item))
                }
                None if implied => {
                    let edge = self.append_record(Kind::OwningMembership)?;
                    let item = self.append_record(Kind::Multiplicity)?;
                    self.defaults.record(usage, edge, item);
                    Some((edge, item))
                }
                None => None,
            };
            if let Some((edge, item)) = pair {
                for (h, parent, related) in [
                    (item, Some(edge), true),
                    (edge, implied.then_some(usage), false),
                ] {
                    if self.session.store.nodes()[h.slot()].parent != parent {
                        self.reparent_child(h, parent, related);
                    }
                }
                // Construction appends it to the authored members.
                let children = &mut self.session.store.nodes_mut()[usage.slot()].children;
                if let Some(at) = children.iter().position(|&h| h == edge) {
                    children[at..].rotate_left(1);
                }
            }
            self.defaults.touched.pop_first();
        }
        // A moved feature or a new spelling changes the name an open
        // reference lends, exactly as if the model were loaded again.
        if self.model_dirty {
            self.restore_pending_names()?;
        }
        Ok(())
    }
}
