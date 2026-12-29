//! Select positional end redefinitions from the bound graph.
use super::{Batch, LinkProperty};
use crate::handles::HandleSet;
use crate::{inheritance::Projection, Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet, VecDeque};

/// Reuse the visible rows of a shared general within one planning pass.
/// Imports need the full set of contributors, and cycle cuts depend on the
/// receiver. Leave those and multi-path merges to the ordinary walk.
#[derive(Default)]
pub(super) struct EndFeatures {
    shared: HashMap<Handle, Option<VecDeque<(Handle, Handle)>>>,
}

impl EndFeatures {
    pub(super) fn of(&mut self, b: &Batch, owner: Handle) -> Result<Vec<Handle>> {
        if !b.inheritance_inputs_ready(owner)? {
            return Err(Error::Pending);
        }
        let generals = b.session.inheritance_generals(owner)?;
        let [general] = generals[..] else {
            return if generals.is_empty() {
                b.owned_ends(owner)
            } else {
                b.effective_ends(owner)
            };
        };
        let rows = match self.shared.entry(general) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let cyclic = std::cell::Cell::new(false);
                let mut imports = false;
                let selection = Projection::Ends(&cyclic);
                let mut rows = b
                    .session
                    .walk_inheritance(
                        general,
                        |h| {
                            imports |= b.session.has_inheritable_imports(h);
                            if b.inheritance_inputs_ready(h)? {
                                Ok(())
                            } else {
                                Err(Error::Pending)
                            }
                        },
                        selection,
                        Some(&|h| b.require_redefinitions(h)),
                    )?
                    .into();
                e.insert(if cyclic.get() || imports {
                    None
                } else {
                    b.session
                        .prepend_owned(general, &mut rows, &mut true, selection)?;
                    Some(rows)
                })
            }
        };
        let Some(mut rows) = rows.clone() else {
            return b.effective_ends(owner);
        };
        // Include non-end redefinitions until after masking.
        let check = |h| b.require_redefinitions(h);
        b.session
            .remove_redefined_checked(Some(owner), &mut rows, &mut true, Some(&check))?;
        let mut ends = b.owned_ends(owner)?;
        for (m, t) in rows {
            if b.kind(m)?.is_a(Kind::FeatureMembership) && b.is_end(t)? {
                ends.push(t);
            }
        }
        Ok(ends)
    }
}

impl Batch {
    #[doc(hidden)]
    pub fn owned_ends(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut ends = Vec::new();
        for id in self.related_children(owner, false) {
            let membership = self.session.store.get(id)?;
            if membership.kind.is_a(Kind::FeatureMembership) {
                if let Some(target) = membership.target {
                    if self.session.store.narrow(target, Kind::Feature)?.is_end {
                        ends.push(target);
                    }
                }
            }
        }
        Ok(ends)
    }

    /// The endFeature list before completion: owned ends, then the inherited
    /// ends that no redefinition masks. An unresolved input that could add
    /// or mask an end leaves the whole list pending.
    fn effective_ends(&self, owner: Handle) -> Result<Vec<Handle>> {
        let is_end = |h: Handle| self.session.store.nodes()[h.slot()].is_end;
        let cyclic = std::cell::Cell::new(false);
        let mut contributors = HashSet::new();
        let inherited = self.session.walk_inheritance(
            owner,
            |t| {
                if !self.inheritance_inputs_ready(t)? {
                    return Err(Error::Pending);
                }
                contributors.insert(t);
                Ok(())
            },
            Projection::Ends(&cyclic),
            Some(&|feature| self.require_redefinitions(feature)),
        )?;
        let mut ends = self.owned_ends(owner)?;
        if cyclic.get() {
            // A cycle has no positional masks, so its inherited ends are
            // unreliable. A complete owned pair does not need them.
            // A Succession is binary by definition (KerML 8.3.4.5.4).
            // Its two owned positions suffice even if a cycle exposes
            // unmasked ends. General associations can have more positions.
            return if ends.len() == 2
                && (self.kind(owner)?.is_a(Kind::Succession)
                    || !inherited.iter().any(|&(_, t)| is_end(t)))
            {
                Ok(ends)
            } else {
                Err(Error::Pending)
            };
        }
        for (id, target) in inherited {
            let edge = self.session.store.get(id)?;
            // A re-export can contribute membership without specialization.
            if edge.kind.is_a(Kind::FeatureMembership)
                && is_end(target)
                && edge.parent.is_some_and(|p| contributors.contains(&p))
            {
                ends.push(target);
            }
        }
        Ok(ends)
    }

    pub(super) fn require_connector_inputs(&self, owner: Handle) -> Result<()> {
        for id in self.related_children(owner, false) {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::Specialization)
                && edge.target.is_none()
                && self.unresolved_general_pending(id)?
            {
                return Err(Error::Pending);
            }
            if !edge.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let end = edge.target.ok_or(Error::Pending)?;
            if self.is_end(end)? {
                for reference in self.related_children(end, false) {
                    let subsetting = self.session.store.get(reference)?;
                    if !subsetting.kind.is_a(Kind::ReferenceSubsetting) {
                        continue;
                    }
                    // A missing participant does not remove its end. An
                    // ambiguous participant can still change the answer.
                    if let Some(target) = subsetting.target {
                        self.feature_target(target)?.ok_or(Error::Pending)?;
                    } else if self.unresolved_general_pending(reference)? {
                        return Err(Error::Pending);
                    }
                }
            }
        }
        if self.infers_ends(owner)? {
            if let Some(t) = self.structural_owner(owner) {
                if self.kind(t)?.is_a(Kind::TransitionUsage) {
                    // Pending while the name of the source is missing.
                    self.checked_transition_source(t)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn flow_feature(
        &self,
        flow: Handle,
        property: LinkProperty,
    ) -> Result<Option<Handle>> {
        let ends = self.type_links(flow, LinkProperty::EndFeature)?;
        if matches!(property, LinkProperty::TargetInputFeature) {
            let Some(&target) = ends.get(1) else {
                return Ok(None);
            };
            return self.first_nested_feature(target, false);
        }
        // Source selection flattens ownedFeature across all the ends.
        for end in ends {
            if let Some(feature) = self.first_nested_feature(end, false)? {
                return Ok(Some(feature));
            }
        }
        Ok(None)
    }

    /// The first end features of a type. An inherited end that a supertype
    /// only imports is a member of the type but none of its features.
    #[doc(hidden)]
    pub fn end_prefix(&self, general: Handle, len: usize) -> Result<Vec<Handle>> {
        let mut ends = self.owned_ends(general)?;
        if ends.len() < len {
            let mut contributors = Vec::new();
            let is_end = |h: Handle| self.session.store.nodes()[h.slot()].is_end;
            let inherited = self.session.walk_inheritance(
                general,
                |t| {
                    contributors.push(t);
                    Ok(())
                },
                Projection::Features(&is_end),
                None,
            )?;
            for (membership, feature) in inherited {
                let edge = self.session.store.get(membership)?;
                if edge.kind.is_a(Kind::FeatureMembership)
                    && self.session.store.get(feature)?.is_end
                    && edge.parent.is_some_and(|p| contributors.contains(&p))
                {
                    ends.push(feature);
                    if ends.len() == len {
                        break;
                    }
                }
            }
        }
        Ok(ends)
    }

    // A type can replace only the first of several inherited ends.
    // Install masks on its generals before any dependent reads the
    // inherited suffix. Cyclic dependencies have no ready order,
    // so they cannot supply new positional redefinitions.
    pub(super) fn end_owner_order(&self) -> Result<Vec<Handle>> {
        let mut stack = Vec::new();
        for (_, node) in self.open_nodes().rev().filter(|(_, n)| n.is_end) {
            let Some(parent) = node.parent else { continue };
            let membership = self.session.store.get(parent)?;
            if membership.kind.is_a(Kind::FeatureMembership) {
                if let Some(owner) = membership.parent {
                    if self.kind(owner)?.is_a(Kind::Type) {
                        stack.push((owner, false));
                    }
                }
            }
        }
        let mut seen = HandleSet::default();
        let mut order = Vec::new();
        let mut ready = HandleSet::default();
        while let Some((owner, done)) = stack.pop() {
            if done {
                if self
                    .session
                    .inheritance_generals(owner)?
                    .iter()
                    .all(|h| ready.contains(h))
                {
                    order.push(owner);
                    ready.insert(owner);
                }
            } else if seen.insert(owner) {
                stack.push((owner, true));
                for general in self.session.inheritance_generals(owner)?.into_iter().rev() {
                    stack.push((general, false));
                }
            }
        }
        Ok(order)
    }

    fn no_positional_ends(&self, node: Handle, owner: bool) -> Result<bool> {
        for &edge in self.children(node)? {
            let kind = self.kind(edge)?;
            if kind.is_a(Kind::Conjugation) || (owner && kind == Kind::FeatureChaining) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The owned ends whose positional redefinition is not known because of a
    /// member without a target in a general.
    pub(super) fn undecided_ends(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut ends = self.owned_ends(owner)?;
        if ends.is_empty() || self.no_positional_ends(owner, true)? {
            return Ok(Vec::new());
        }
        for general in self.session.inheritance_generals(owner)? {
            if matches!(self.end_prefix(general, ends.len()), Err(Error::Pending)) {
                ends.retain(|&end| self.no_positional_ends(end, false) == Ok(false));
                return Ok(ends);
            }
        }
        Ok(Vec::new())
    }

    pub(super) fn implied_end_redefinitions(
        &self,
        owner: Handle,
        generals: impl IntoIterator<Item = Handle>,
    ) -> Result<Vec<(Handle, Handle)>> {
        let ends = self.owned_ends(owner)?;
        if ends.is_empty() || self.no_positional_ends(owner, true)? {
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        for general in generals {
            let targets = match self.end_prefix(general, ends.len()) {
                // A member without a target could add or mask an end.
                Err(Error::Pending) => continue,
                targets => targets?,
            };
            for (&end, target) in ends.iter().zip(targets) {
                if end != target && !self.no_positional_ends(end, false)? {
                    result.push((end, target));
                }
            }
        }
        Ok(result)
    }
}
