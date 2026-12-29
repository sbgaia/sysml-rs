//! Provisional inheritance during binding. Only declarations in mounted
//! libraries can contribute defaults. These are lookup inputs, not
//! additional source relationships.
mod prune;
mod roles;
mod rules;
mod undecided;
use super::{Batch, Field, Value};
use crate::defaults::{defaults, Facts, Typing};
use crate::handles::HandleSet;
use crate::lists::Lists;
use crate::{Error, Handle, Kind, Result};
pub(super) use rules::RuleTargets;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum Anchor {
    Found(Handle),
    Missing,
    Ambiguous,
}

impl Batch {
    // A move into or out of a mounted standard library changes the
    // declaration's role, while its source identity stays fixed.
    #[doc(hidden)]
    pub fn in_standard_library(&self, h: Handle) -> Result<bool> {
        let Some(package) = self.library_namespace(h)? else {
            return Ok(false);
        };
        Ok(self.flag(package, Field::IsStandard) && self.in_library_source(package)?)
    }

    #[doc(hidden)]
    pub fn standard_target(&self, path: &[&str]) -> Result<Option<Handle>> {
        Ok(match self.standard_anchor(path)? {
            Anchor::Found(target) => Some(target),
            Anchor::Missing | Anchor::Ambiguous => None,
        })
    }

    // The one owned member with this name among those that are accepted.
    fn unique_member(
        &self,
        memberships: &[Handle],
        name: &str,
        accept: impl Fn(Handle) -> Result<bool>,
    ) -> Result<Anchor> {
        let mut target = None;
        for &id in memberships {
            let m = self.session.store.get(id)?;
            if m.owned_as_related
                || !m.kind.is_a(Kind::OwningMembership)
                || (m.name != name && m.short.as_deref() != Some(name))
            {
                continue;
            }
            let Some(t) = m.target else { continue };
            if self.parent(t)? != Some(id) || !accept(t)? {
                continue;
            }
            if target.replace(t).is_some_and(|prior| prior != t) {
                return Ok(Anchor::Ambiguous);
            }
        }
        Ok(target.map_or(Anchor::Missing, Anchor::Found))
    }

    // Only unique names contribute provisional defaults. Queries can
    // distinguish an absent library from a conflicting pair of declarations.
    // Any package of a library source can hold them, but a standard library
    // package comes before another one with its name.
    #[doc(hidden)]
    pub fn standard_anchor(&self, path: &[&str]) -> Result<Anchor> {
        let Some(&root) = path.first() else {
            return Ok(Anchor::Missing);
        };
        let Some(members) = self.roots.get(root) else {
            return Ok(Anchor::Missing);
        };
        let mut children = members.library.as_slice();
        let mut anchor = self.unique_member(children, root, |t| self.in_standard_library(t))?;
        if anchor == Anchor::Missing {
            anchor = self.unique_member(children, root, |t| self.in_library_source(t))?;
        }
        for (index, &name) in path.iter().enumerate() {
            if index > 0 {
                anchor = self.unique_member(children, name, |_| Ok(true))?;
            }
            let Anchor::Found(t) = anchor else {
                return Ok(anchor);
            };
            // Check the unique declaration, so a wrong-kind namesake cannot
            // disambiguate a conflict. KerML 9.2.2.2.1, SysML 9.2.4.2.2.
            let valid = match (path, index) {
                (["Base", "Anything"] | ["Base", "Anything", "self"], 1) => {
                    self.kind(t)?.is_a(Kind::Classifier)
                }
                (["Base", "Anything", "self"], 2) => self.kind(t)?.is_a(Kind::Feature),
                (["Parts", "parts"], 1) => {
                    // KerML projections use plain Feature for this role.
                    // Other Feature subtypes must actually be PartUsages.
                    let kind = self.kind(t)?;
                    kind.is_a(Kind::PartUsage)
                        || (kind == Kind::Feature
                            && self
                                .containing_document(t)?
                                .is_some_and(|doc| self.documents[doc].source.entry == "kerml"))
                }
                _ => true,
            };
            if !valid {
                return Ok(Anchor::Missing);
            }
            children = self.children(t)?;
        }
        Ok(anchor)
    }

    // Generated members have no source record or stored text attributes.
    #[doc(hidden)]
    pub fn scalar_text(&self, h: Handle, field: Field) -> Option<&str> {
        if field == Field::Direction && h.slot() >= self.details.len() {
            let membership = self.owning_relationship(h)?;
            return self.parameter_direction(membership).ok();
        }
        self.details
            .get(h.slot())?
            .values()
            .iter()
            .find_map(|a| match &a.value {
                Value::Text(value) if a.field == field => Some(value.as_str()),
                _ => None,
            })
    }

    fn typing(
        &self,
        receiver: Handle,
        implied: Option<&HashMap<Handle, Handle>>,
        semantic: &BTreeMap<Handle, Vec<Handle>>,
    ) -> Result<Typing> {
        let mut typing = Typing::default();
        for id in self.related_children(receiver, false) {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::FeatureTyping) && edge.source == Some(receiver) {
                if let Some(target) = edge.target {
                    typing.add(self.kind(target)?);
                } else {
                    typing.pending = true;
                }
            }
        }
        if let Some(&target) = implied.and_then(|map| map.get(&receiver)) {
            typing.add(self.kind(target)?);
        }
        // A non-feature base type is an additional feature typing and
        // can change the choice of ordinary library defaults.
        if let Some(generals) = semantic.get(&receiver) {
            for &t in generals {
                let kind = self.kind(t)?;
                if !kind.is_a(Kind::Feature) {
                    typing.add(kind);
                }
            }
        }
        Ok(typing)
    }

    // A feature chain denotes its last link. An unresolved final link
    // cannot be replaced by an earlier member of the chain.
    #[doc(hidden)]
    pub fn feature_target(&self, feature: Handle) -> Result<Option<Handle>> {
        for &link in self.children(feature)?.iter().rev() {
            let edge = self.session.store.get(link)?;
            if !edge.owned_as_related && edge.kind == Kind::FeatureChaining {
                return Ok(edge.target);
            }
        }
        Ok(Some(feature))
    }

    pub(super) fn transition_source(&self, transition: Handle) -> Result<Option<Handle>> {
        Ok(self
            .transition_source_pair(transition)?
            .map(|(_, action)| action))
    }

    // The succession references the source Feature itself. The transition
    // uses its target ActionUsage, which can be the last link in a chain.
    pub(super) fn transition_source_pair(
        &self,
        transition: Handle,
    ) -> Result<Option<(Handle, Handle)>> {
        match self.checked_transition_source(transition) {
            Err(Error::Pending) => Ok(None),
            result => result,
        }
    }

    #[doc(hidden)]
    pub fn checked_transition_source(
        &self,
        transition: Handle,
    ) -> Result<Option<(Handle, Handle)>> {
        for &id in self.children(transition)? {
            let member = self.session.store.get(id)?;
            if !member.kind.is_a(Kind::Membership) || member.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            // A later member cannot decide an earlier unresolved source.
            let Some(feature) = member.target else {
                if self.sites_of(id).next().is_some() {
                    return Err(Error::Pending);
                }
                // A shorthand transition with no state before it. No name
                // can supply this source.
                continue;
            };
            if !self.kind(feature)?.is_a(Kind::Feature) {
                continue;
            }
            let target = self.feature_target(feature)?.ok_or(Error::Pending)?;
            if self.kind(target)?.is_a(Kind::ActionUsage) {
                return Ok(Some((feature, target)));
            }
        }
        Ok(None)
    }

    // Binding provisionally uses declared positions. Once positional masks
    // are installed the kernel rules count the remaining inherited ends too.
    fn binary_after_binding(&self, h: Handle, owned: usize) -> Result<Option<bool>> {
        if owned > 2 {
            return Ok(None);
        }
        let kind = self.kind(h)?;
        if !kind.is_a(Kind::Connector) && !kind.is_a(Kind::Association) {
            return Ok(None);
        }
        let ends = match self.type_links(h, super::LinkProperty::EndFeature) {
            Ok(ends) => ends,
            Err(Error::Pending) => return Ok(None),
            Err(error) => return Err(error),
        };
        if ends.len() != 2 || owned == 2 {
            return Ok(Some(ends.len() == 2));
        }
        // Independent inherited ends cannot fill the two positions of
        // BinaryLink. Adding its ends would create a nonbinary association.
        for general in self.session.inheritance_generals(h)? {
            if self.end_prefix(general, 3)?.len() == 2 {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    fn facts(
        &self,
        h: Handle,
        implied: Option<&HashMap<Handle, Handle>>,
        semantic: &BTreeMap<Handle, Vec<Handle>>,
    ) -> Result<Facts> {
        let member = self.owning_relationship(h);
        // A feature value belongs to the valued feature without making its
        // expression an owned feature. Multiplicity defaults instead depend
        // on the type that owns the multiplicity via an owning membership.
        let membership = if self.kind(h)? == Kind::Multiplicity {
            Kind::OwningMembership
        } else {
            Kind::FeatureMembership
        };
        let owner = match member {
            Some(m) if self.kind(m)?.is_a(membership) => self.owning_related_element(m),
            _ => None,
        };
        let mut ends = 0;
        let mut conjugated = false;
        for id in self.related_children(h, false) {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::Conjugation) {
                conjugated = true;
            }
            if edge.kind.is_a(Kind::FeatureMembership) {
                if let Some(t) = edge.target {
                    ends += usize::from(self.session.store.get(t)?.is_end);
                }
            }
        }
        let role = member.and_then(|m| self.scalar_text(m, Field::Kind));
        let portion_kind = self.scalar_text(h, Field::PortionKind);
        let owner_kind = owner.map(|o| self.kind(o)).transpose()?;
        let stated = |edge| self.is_implied(edge) == Ok(false);
        Ok(Facts {
            owner: owner_kind.filter(|k| k.is_a(Kind::Type)),
            membership: member.map(|m| self.kind(m)).transpose()?,
            typing: self.typing(h, implied, semantic)?,
            owner_typing: match owner {
                Some(t) if self.kind(t)?.is_a(Kind::Feature) => {
                    self.typing(t, implied, semantic)?
                }
                _ => Typing::default(),
            },
            owned_ends: Some(ends),
            effective_binary: None,
            conjugated,
            composite: self.flag(h, Field::IsComposite),
            individual: self.flag(h, Field::IsIndividual),
            portion: self.flag(h, Field::IsPortion),
            end: self.session.store.get(h)?.is_end,
            negated: self.flag(h, Field::IsNegated),
            timeslice: portion_kind == Some("timeslice"),
            snapshot: portion_kind == Some("snapshot"),
            parallel_owner: owner.map(|o| self.flag(o, Field::IsParallel)),
            assumption: role.map(|r| r == "assumption"),
            trigger_action: match member {
                Some(m) if role.is_none() && self.unset_kind(m)? => None,
                _ => Some(role == Some("trigger")),
            },
            do_action: role == Some("do"),
            stated_range: membership == Kind::OwningMembership
                && self
                    .owned_relationships(h, Kind::Specialization)
                    .any(stated),
            state_source: if self.kind(h)? == Kind::TransitionUsage {
                // Without an action as its source neither rule applies.
                match self.checked_transition_source(h) {
                    Err(Error::Pending) => None,
                    source => Some(match source? {
                        Some((_, action)) => Some(self.kind(action)?.is_a(Kind::StateUsage)),
                        None => None,
                    }),
                }
            } else {
                None
            },
            else_action: if self.kind(h)? == Kind::IfActionUsage {
                Some(self.if_action_else(h)?.is_some())
            } else {
                None
            },
        })
    }

    // An explicit general can rename the ends of the binary default.
    // The original end names still designate redefinition targets, even
    // when the default is redundant in the final specialization list.
    pub(super) fn default_end(
        &self,
        owner: Handle,
        name: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        for c in defaults(
            self.kind(owner)?,
            &self.facts(owner, None, &BTreeMap::new())?,
        )
        .candidates
        {
            let Some(t) = self.standard_target(c.path)? else {
                continue;
            };
            if t == owner || !self.kind(t)?.is_a(c.expected) {
                continue;
            }
            for &id in self.children(t)? {
                let m = self.session.store.get(id)?;
                if !m.owned_as_related
                    && m.kind.is_a(Kind::FeatureMembership)
                    && (m.name == name || m.short.as_deref() == Some(name))
                {
                    if let Some(end) = m.target {
                        if self.session.store.get(end)?.is_end {
                            return Ok(Some((end, id)));
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) fn explicit_generals(&self, h: Handle, into: &mut Vec<Handle>) -> Result<()> {
        for id in self.related_children(h, false) {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::Specialization) && edge.source == Some(h) {
                if let Some(t) = edge.target {
                    into.push(t);
                    // A subsetting of a chain specializes its terminal feature.
                    // The chain's own chaining edges are not specializations.
                    if edge.kind.is_a(Kind::Subsetting) {
                        into.extend(self.feature_target(t)?.filter(|&v| v != t));
                    }
                }
            }
        }
        Ok(())
    }

    // A parameter or end can redefine a general at the same position.
    // Keep these dependencies separate from source edges and declarations.
    pub(super) fn infer_roles(&mut self) -> Result<()> {
        // The arguments of a constructed value hide what its type declares.
        let mut arguments = Vec::new();
        for &result in self.session.valued.values() {
            if let Some(call) = self.constructor_of(result)? {
                match self.constructor_arguments(call, None, &mut arguments) {
                    // A member without a target could add or mask a feature.
                    Err(Error::Pending) => {}
                    result => result?,
                }
            }
        }
        self.add_roles(arguments)?;
        self.infer_parameter_roles()?;
        for owner in self.end_owner_order()? {
            if owner.slot() < self.settled {
                continue;
            }
            let generals = self.session.inheritance_generals(owner)?;
            self.add_roles(self.implied_end_redefinitions(owner, generals)?)?;
        }
        Ok(())
    }

    // Assignment targets are resolved in the final binding wave. Their
    // nested reference parameters need these redefinitions to determine
    // variability even before implicit relationships are materialized.
    pub(super) fn assignment_roles(&mut self) -> Result<()> {
        let mut pairs = Vec::new();
        for (slot, node) in self.open_nodes() {
            if node.kind == Kind::AssignmentActionUsage {
                self.assignment_arguments(self.session.store.at(slot)?, &mut pairs)?;
            }
        }
        self.add_roles(pairs)
    }

    fn add_roles(&mut self, pairs: Vec<(Handle, Handle)>) -> Result<()> {
        for (feature, general) in pairs {
            let mut explicit = false;
            for edge in self.related_children(feature, false) {
                let item = self.session.store.get(edge)?;
                if item.kind.is_a(Kind::Redefinition)
                    && item.source == Some(feature)
                    && item.target == Some(general)
                {
                    explicit = true;
                    break;
                }
            }
            if !explicit {
                self.session.may_redefine(feature)?;
                let group = self.session.role_redefinitions.entry(feature).or_default();
                if !group.contains(&general) {
                    group.push(general);
                }
            }
        }
        Ok(())
    }

    pub(super) fn refresh_defaults(&mut self) -> Result<Lists> {
        let mut defaults = self.provisional_defaults()?;
        // Completion later installs these generals. Until then they supply
        // inherited names and positions, and can make a default redundant:
        // the value of an untyped feature and the variation of a variant.
        let mut implied = HashMap::<_, Vec<_>>::new();
        let mut valued = self.settled_part(&self.session.valued);
        // Before completion builds the chain owned by the payload's
        // subsetting, expose its final link for lookup in guards and effects.
        let mut payloads = Vec::new();
        for (slot, node) in self.open_nodes() {
            if node.kind == Kind::FeatureValue {
                let general = self.valued_general(self.session.store.at(slot)?)?;
                let Some((feature, result)) = general else {
                    continue;
                };
                valued.insert(feature, result);
                implied.entry(feature).or_default().push(result);
                if let Some(call) = self.constructor_of(result)? {
                    implied.insert(result, Vec::from_iter(self.instantiated_type(call)?));
                }
            } else if node.kind == Kind::VariantMembership {
                if let Some(usage) = node.target {
                    if let Some(variation) = self.variant_general(usage, Kind::Type)? {
                        implied.entry(usage).or_default().push(variation);
                    }
                }
            } else if node.kind == Kind::TransitionUsage {
                let owner = self.session.store.at(slot)?;
                if let Some((source, [_, tail])) = self.trigger_payload_chain(owner)? {
                    payloads.push((source, vec![tail]));
                }
            }
        }
        self.prune_defaults(&mut defaults, &implied)?;
        // Both can occur without a mounted library.
        if defaults.is_empty() && !(implied.is_empty() && payloads.is_empty()) {
            defaults.resize(self.details.len());
        }
        for (owner, targets) in implied.into_iter().chain(payloads) {
            defaults.prepend(owner.slot(), targets);
        }
        self.session.valued = valued;
        Ok(std::mem::replace(
            &mut self.session.library_generals,
            defaults.compact(),
        ))
    }

    // A cycle of named features with the same defaults needs only
    // one copy. Keep it on the least name so reordering declarations does
    // not change which feature owns the implied relationships.
    fn share_cycle_defaults<'a>(
        &self,
        defaults: &mut Lists,
        parents: impl Fn(usize) -> &'a [Handle],
        seen: &mut [usize],
    ) {
        let nodes = self.session.store.nodes();
        for start in self.settled..defaults.len() {
            if seen[start] != 0 || defaults.at(start).is_empty() {
                continue;
            }
            let visit = start + 1;
            let mut slot = start;
            while seen[slot] == 0 && defaults.at(slot) == defaults.at(start) {
                let [next] = parents(slot) else { break };
                let node = &nodes[slot];
                // A missing exit cannot yet supply a path to the default.
                // Keep one provisional edge on the same feature in either
                // declaration order. Binding the exit recomputes the paths.
                if !node.has_name
                    || !node
                        .children
                        .iter()
                        .all(|id| nodes[id.slot()].kind == Kind::Subsetting)
                    || !node
                        .children
                        .iter()
                        .any(|id| nodes[id.slot()].target == Some(*next))
                {
                    break;
                }
                seen[slot] = visit;
                slot = next.slot();
            }
            if seen[slot] != visit {
                continue;
            }
            // Only the repeated suffix is a cycle. Every member has exactly
            // one resolved parent, including the last edge back to slot.
            let mut keep = slot;
            let mut next = parents(slot)[0].slot();
            while next != slot {
                if nodes[next].name < nodes[keep].name {
                    defaults.clear(keep);
                    keep = next;
                } else {
                    defaults.clear(next);
                }
                next = parents(next)[0].slot();
            }
        }
    }
}
