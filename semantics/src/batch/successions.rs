//! Complete omitted end references in successions and KerML flows.
use super::{Batch, Field};
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};

impl Batch {
    pub(super) fn shorthand_end(&self, end: Handle) -> Result<bool> {
        // A written reference takes priority even when binding is pending.
        for &edge in self.children(end)? {
            if self.kind(edge)?.is_a(Kind::ReferenceSubsetting) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The feature that a succession end refers to, if it is known. Before
    /// completion an omitted reference comes from the supplied pairs.
    #[doc(hidden)]
    pub fn succession_node(
        &self,
        end: Handle,
        omitted: &HashMap<Handle, Handle>,
    ) -> Result<Option<Handle>> {
        match self.first_target(end, Kind::ReferenceSubsetting) {
            Ok(h) => Ok(Some(h)),
            Err(Error::Pending) => Ok(omitted.get(&end).copied()),
            Err(error) => Err(error),
        }
    }

    /// Whether the notation of this succession can omit its ends.
    pub(super) fn infers_ends(&self, edge: Handle) -> Result<bool> {
        let kind = self.kind(edge)?;
        Ok(kind.is_a(Kind::SuccessionAsUsage)
            || (kind == Kind::Succession
                && match self.structural_owner(edge) {
                    Some(owner) => self.kind(owner)?.is_a(Kind::TransitionUsage),
                    None => false,
                }))
    }

    fn succession_predecessor(&self, feature: Handle, owned: bool) -> Result<bool> {
        let kind = self.kind(feature)?;
        if !kind.is_a(Kind::Feature) || kind.is_a(Kind::TransitionUsage) {
            return Ok(false);
        }
        // SysML 7.17.4: an intervening usage that is no occurrence is skipped.
        if owned && kind.is_a(Kind::Usage) && !kind.is_a(Kind::OccurrenceUsage) {
            return Ok(false);
        }
        if self.scalar_text(feature, Field::Direction).is_some() {
            if let Some(member) = self.parent(feature)? {
                if let Some(owner) = self.parent(member)? {
                    let owner_kind = self.kind(owner)?;
                    if owner_kind.is_a(Kind::Behavior) || owner_kind.is_a(Kind::Step) {
                        return Ok(false);
                    }
                }
            }
        }
        // Messages have no owned ends and can supply the predecessor.
        Ok(!kind.is_a(Kind::Connector)
            || (kind.is_a(Kind::FlowUsage) && self.owned_ends(feature)?.is_empty()))
    }

    fn succession_members(&self, owner: Handle, pairs: &mut Vec<(Handle, Handle)>) -> Result<()> {
        let transition = self.kind(owner)?.is_a(Kind::TransitionUsage);
        let mut previous = None;
        // A missing source leaves the target after it as it is.
        let mut missing = false;
        let mut waiting = None;
        for &id in self.children(owner)? {
            let member = self.session.store.get(id)?;
            if !member.kind.is_a(Kind::Membership) {
                continue;
            }
            let owned = member.kind.is_a(Kind::OwningMembership);
            // SysML 7.17.4: only a usage counts. An alias, which has a name,
            // declares none.
            if !owned && (member.has_name || member.short.is_some()) {
                continue;
            }
            let Some(feature) = member.target else {
                previous = None;
                missing = true;
                continue;
            };
            let kind = self.kind(feature)?;
            // The membership of `first a;` stands for `a`, whatever it is.
            if !owned && !kind.is_a(Kind::Feature) {
                previous = None;
                continue;
            }
            if transition {
                if !owned || !kind.is_a(Kind::Succession) {
                    continue;
                }
                // Preserve the chain so the succession retains its source context.
                let Some((source, _)) = self.transition_source_pair(owner)? else {
                    break;
                };
                let Some(&end) = self.owned_ends(feature)?.first() else {
                    break;
                };
                if self.shorthand_end(end)? {
                    pairs.push((end, source));
                }
                break;
            }
            if member.kind.is_a(Kind::FeatureMembership) {
                // SysML 7.13.5: the occurrence usage directly after `then`.
                // An edit can put another member there, which is no target.
                if let Some(end) = waiting.take() {
                    if !kind.is_a(Kind::Usage)
                        || kind.is_a(Kind::OccurrenceUsage) && !kind.is_a(Kind::TransitionUsage)
                    {
                        pairs.push((end, feature));
                    }
                }
                if kind.is_a(Kind::SuccessionAsUsage) {
                    if previous.is_none() && !missing {
                        continue;
                    }
                    let [first, second] = self.owned_ends(feature)?[..] else {
                        continue;
                    };
                    if let Some(source) = previous {
                        if self.shorthand_end(first)? {
                            pairs.push((first, source));
                        }
                    }
                    if self.shorthand_end(second)? {
                        waiting = Some(second);
                    }
                    continue;
                }
            }
            if self.succession_predecessor(feature, owned)? {
                previous = Some(feature);
                missing = false;
            }
        }
        Ok(())
    }

    // KerML 7.4.10.3: without a dotted receiver, the feature owning
    // the redefined input/output supplies the related feature. Resolve
    // through the bound declaration, including aliases, never path text.
    fn flow_references(&self, flow: Handle, pairs: &mut Vec<(Handle, Handle)>) -> Result<()> {
        for end in self.owned_ends(flow)? {
            if self.kind(end)? != Kind::FlowEnd || !self.shorthand_end(end)? {
                continue;
            }
            if let Some(id) = self.flow_redefinition(end)? {
                if let Some(target) = self.session.store.get(id)?.target {
                    if let Some(owner) = self.owning_type(target)? {
                        if self.kind(owner)?.is_a(Kind::Feature) {
                            pairs.push((end, owner));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn flow_redefinition(&self, end: Handle) -> Result<Option<Handle>> {
        if let Some(nested) = self.first_nested_feature(end, false)? {
            for &id in self.children(nested)? {
                if self.kind(id)? == Kind::Redefinition && !self.is_implied(id)? {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }

    /// Whether an unresolved input or output leaves the related feature of
    /// this end open. A flow usage takes none from it.
    #[doc(hidden)]
    pub fn open_flow_end(&self, end: Handle) -> Result<bool> {
        let Some(flow) = self.owning_type(end)? else {
            return Ok(false);
        };
        Ok(self.kind(end)? == Kind::FlowEnd
            && matches!(self.kind(flow)?, Kind::Flow | Kind::SuccessionFlow)
            && self
                .flow_redefinition(end)?
                .is_some_and(|id| self.session.store.nodes()[id.slot()].target.is_none()))
    }

    /// Whether an unresolved name leaves the source open that the notation of
    /// this succession end omits: the source of its transition, or the action
    /// that a preceding `first a;` names.
    #[doc(hidden)]
    pub fn open_omitted_end(&self, end: Handle) -> Result<bool> {
        let Some(edge) = self.owning_type(end)? else {
            return Ok(false);
        };
        if !self.infers_ends(edge)?
            || !self.shorthand_end(end)?
            || self.owned_ends(edge)?.first() != Some(&end)
        {
            return Ok(false);
        }
        let Some(owner) = self.structural_owner(edge) else {
            return Ok(false);
        };
        if self.kind(owner)?.is_a(Kind::TransitionUsage) {
            return Ok(self.checked_transition_source(owner) == Err(Error::Pending));
        }
        // The nearest `first a;` before it, whose membership has no name.
        let own = self.parent(edge)?;
        let nodes = self.session.store.nodes();
        let before = self
            .children(owner)?
            .iter()
            .take_while(|&&m| Some(m) != own);
        let first = before.map(|m| &nodes[m.slot()]).filter(|member| {
            member.kind == Kind::Membership && !member.has_name && member.short.is_none()
        });
        Ok(first.last().is_some_and(|member| member.target.is_none()))
    }

    /// The successions of this type with such an end.
    pub(super) fn open_successions(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut pairs = Vec::new();
        self.succession_members(owner, &mut pairs)?;
        let supplied: HashMap<_, _> = pairs.into_iter().collect();
        let mut open = Vec::new();
        for edge in self.owned_members_of_kind(owner, Kind::OwningMembership, Kind::Succession) {
            if let Some(&end) = self.owned_ends(edge)?.first() {
                if !supplied.contains_key(&end) && self.open_omitted_end(end)? {
                    open.push(edge);
                }
            }
        }
        Ok(open)
    }

    // A target query can use the omitted reference directly. A projection
    // of the relationship itself needs the installed ReferenceSubsetting.
    pub(super) fn omitted_succession_reference(&self, end: Handle) -> Result<Option<Handle>> {
        if self.is_expanded() || !self.session.store.get(end)?.is_end || !self.shorthand_end(end)? {
            return Ok(None);
        }
        let Some(owner) = self.structural_owner(end) else {
            return Ok(None);
        };
        Ok(self.local_succession_references(owner)?.get(&end).copied())
    }

    // A single query only needs the containing type. Batch completion
    // and serialization visit each type once via succession_references.
    pub(super) fn local_succession_references(
        &self,
        edge: Handle,
    ) -> Result<HashMap<Handle, Handle>> {
        let mut pairs = Vec::new();
        if !self.is_expanded() && self.infers_ends(edge)? {
            if let Some(owner) = self.structural_owner(edge) {
                if self.kind(owner)?.is_a(Kind::Type) {
                    self.succession_members(owner, &mut pairs)?;
                }
            }
        }
        if !self.is_expanded() && matches!(self.kind(edge)?, Kind::Flow | Kind::SuccessionFlow) {
            self.flow_references(edge, &mut pairs)?;
        }
        Ok(pairs.into_iter().collect())
    }

    #[doc(hidden)]
    pub fn succession_references(&self) -> Result<Vec<(Handle, Handle)>> {
        // Scan each containing type once, even for long sequences of actions.
        let mut visited = HashSet::new();
        let mut pairs = Vec::new();
        for (i, node) in self.session.store.nodes().iter().enumerate() {
            if matches!(node.kind, Kind::Flow | Kind::SuccessionFlow) {
                self.flow_references(self.session.store.at(i)?, &mut pairs)?;
                continue;
            }
            if !node.kind.is_a(Kind::Succession) || !self.infers_ends(self.session.store.at(i)?)? {
                continue;
            }
            let Some(member) = node.parent else { continue };
            let Some(owner) = self.parent(member)? else {
                continue;
            };
            if self.kind(owner)?.is_a(Kind::Type) && visited.insert(owner) {
                self.succession_members(owner, &mut pairs)?;
            }
        }
        Ok(pairs)
    }
}
