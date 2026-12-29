//! Candidate implicit redefinitions used for parameter masks and inherited names.
//! No names or relationships are stored here. A later binding wave can
//! change an ancestor or expose competing candidates.
use super::super::bind::changes::Renamed;
use super::super::inferred::Deferred;
use super::{Batch, Field, Handle, HandleSet, Kind, Result};
use crate::handles::HandleMap;
use crate::lookup::{Search, Selection};
use crate::Error;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::batch) enum Position {
    Result,
    Parameter(usize),
}

/// The feature at each position that one pass has asked for. Most
/// expressions share a few library generals.
pub(in crate::batch) type Positions = HandleMap<Vec<(Position, Option<Handle>)>>;

pub(super) fn is_parameter_owner(kind: Kind) -> bool {
    kind.is_a(Kind::Behavior) || kind.is_a(Kind::Step)
}

/// The position of the next parameter. The first one belongs to the subject
/// (SysML 8.4.17.1), so an actor or stakeholder that is declared before it, or
/// without one, takes the second.
pub(super) fn next_position(ordinal: &mut usize, membership: Kind) -> Position {
    let subject = membership.is_a(Kind::SubjectMembership);
    if subject
        || membership.is_a(Kind::ActorMembership)
        || membership.is_a(Kind::StakeholderMembership)
    {
        *ordinal = (*ordinal).max(1);
    }
    if subject {
        return Position::Parameter(0);
    }
    *ordinal += 1;
    Position::Parameter(*ordinal - 1)
}

impl Batch {
    // All directed owned features count, even when held by ordinary feature
    // memberships. Return parameters have a separate, non-positional role.
    pub(super) fn own_position(&self, owner: Handle, position: Position) -> Result<Option<Handle>> {
        let mut ordinal = 0;
        for &id in self.children(owner)? {
            let member = self.session.store.get(id)?;
            if !member.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(feature) = member.target else {
                continue;
            };
            let current = if member.kind.is_a(Kind::ReturnParameterMembership) {
                Position::Result
            } else if self.scalar_text(feature, Field::Direction).is_some() {
                next_position(&mut ordinal, member.kind)
            } else {
                continue;
            };
            if current == position {
                return Ok(Some(feature));
            }
        }
        Ok(None)
    }

    pub(super) fn role_anchor(
        &self,
        owner: Handle,
        member: Handle,
        child: Handle,
        first: bool,
    ) -> Result<Option<Handle>> {
        let home = self.kind(owner)?;
        let feature = self.kind(child)?;
        let role = self.scalar_text(member, Field::Kind);
        let path: &[&str] = match (self.kind(member)?, role) {
            // Only saved records have it. Construction adds no such feature.
            (Kind::FeatureMembership, _) if self.saved_transition_link(member.slot()) => &[
                "TransitionPerformances",
                "TransitionPerformance",
                "transitionLink",
            ],
            (Kind::TransitionFeatureMembership, Some("guard"))
                if home == Kind::TransitionUsage && feature.is_a(Kind::Expression) =>
            {
                // The standard guard may be inherited by TransitionAction.
                let Some(action) = self.standard_target(&["Actions", "TransitionAction"])? else {
                    return Ok(None);
                };
                let Selection::Bound(target, _) =
                    self.session
                        .select_local(action, "guard", Search::Visible, None)?
                else {
                    return Ok(None);
                };
                return Ok((target != child
                    && self.kind(target)?.is_a(Kind::Expression)
                    && self.in_library_source(target)?)
                .then_some(target));
            }
            (Kind::TransitionFeatureMembership, Some("trigger"))
                if home == Kind::TransitionUsage && feature == Kind::AcceptActionUsage =>
            {
                &["Actions", "TransitionAction", "accepter"]
            }
            (Kind::TransitionFeatureMembership, Some("effect"))
                if home == Kind::TransitionUsage && feature.is_a(Kind::ActionUsage) =>
            {
                &["Actions", "TransitionAction", "effect"]
            }
            (Kind::StateSubactionMembership, Some(role))
                if (home.is_a(Kind::StateUsage) || home.is_a(Kind::StateDefinition))
                    && feature.is_a(Kind::ActionUsage) =>
            {
                match role {
                    "entry" => &["States", "StateAction", "entryAction"],
                    "do" => &["States", "StateAction", "doAction"],
                    "exit" => &["States", "StateAction", "exitAction"],
                    _ => return Ok(None),
                }
            }
            (_, _)
                if first && home == Kind::ForLoopActionUsage && feature == Kind::ReferenceUsage =>
            {
                &["Actions", "ForLoopAction", "var"]
            }
            _ => return Ok(None),
        };
        let Some(target) = self.standard_target(path)? else {
            return Ok(None);
        };
        Ok((child != target && self.kind(target)?.is_a(Kind::Feature)).then_some(target))
    }

    // A value is specialized through a chain, which is no Behavior, Step or
    // Case and so has no positions or roles to redefine
    // (checkFeatureParameterRedefinition, checkFeatureResultRedefinition).
    pub(super) fn positional_generals(&self, node: Handle) -> Result<Vec<Handle>> {
        let mut generals = self.session.inheritance_generals(node)?;
        if let Some(value) = self.session.valued.get(&node) {
            generals.retain(|g| g != value);
        }
        Ok(generals)
    }

    fn position_candidates(
        &self,
        owner: Handle,
        slot: Position,
        anchor: Option<Handle>,
    ) -> Result<Vec<(Handle, Handle)>> {
        self.inherited_role_candidates(
            owner,
            anchor,
            |k| k.is_a(Kind::Behavior) || k.is_a(Kind::Feature),
            |node| self.own_position(node, slot),
            |node| self.positional_generals(node),
        )
    }

    fn inherited_role_candidates(
        &self,
        owner: Handle,
        anchor: Option<Handle>,
        eligible: impl Fn(Kind) -> bool,
        role: impl Fn(Handle) -> Result<Option<Handle>>,
        generals: impl Fn(Handle) -> Result<Vec<Handle>>,
    ) -> Result<Vec<(Handle, Handle)>> {
        let mut todo = vec![owner];
        let mut seen = HandleSet::default();
        let mut selected = Vec::new();
        while let Some(node) = todo.pop() {
            if !seen.insert(node) {
                continue;
            }
            let k = self.kind(node)?;
            if !eligible(k) {
                continue;
            }
            if node != owner {
                if let Some(feature) = role(node)? {
                    selected.push((node, feature));
                    continue;
                }
            }
            if node == owner {
                if let Some(known) = anchor {
                    todo.push(known);
                    continue;
                }
            }
            // The rules for positions read the specializations alone, so that
            // even a known original type supplies none. A missing value matters
            // as little as a known one (see positional_generals).
            for &id in self.children(node)? {
                if self.kind(id)?.is_a(Kind::Conjugation) || self.missing_general(id)? == Some(node)
                {
                    return Ok(Vec::new());
                }
            }
            todo.extend(generals(node)?.into_iter().rev());
        }
        self.retain_specific_roles(&mut selected)?;
        Ok(selected)
    }

    pub(in crate::batch) fn retain_specific_roles(
        &self,
        selected: &mut Vec<(Handle, Handle)>,
    ) -> Result<()> {
        // The same role can be reached through general
        // owners and their specializations on parallel inheritance paths.
        // Each unrelated branch supplies a distinct positional redefinition.
        // On each branch keep only the most specific owner.
        if selected.len() > 1 {
            let mut seen = HandleSet::default();
            let mut todo = Vec::new();
            for &(source, _) in selected.iter() {
                todo.extend(self.session.inheritance_generals(source)?);
            }
            while let Some(node) = todo.pop() {
                if seen.insert(node) {
                    todo.extend(self.session.inheritance_generals(node)?);
                }
            }
            selected.retain(|(source, _)| !seen.contains(source));
        }
        Ok(())
    }

    fn position_target(&self, owner: Handle, slot: Position) -> Result<Option<Handle>> {
        let selected = self.position_candidates(owner, slot, None)?;
        Ok(match selected.as_slice() {
            [(_, feature)] => Some(*feature),
            _ => None,
        })
    }

    // Case objectives are selected by membership, independently of names
    // and ordinary parameter positions. A general may inherit its objective.
    fn case_pair(
        &self,
        owner: Handle,
        general: Handle,
        kind: Kind,
    ) -> Result<Option<(Handle, Handle)>> {
        let Some(local) = self.own_role_feature(owner, kind)? else {
            return Ok(None);
        };
        let mut target = self.own_role_feature(general, kind)?;
        if target.is_none() {
            let inherited = match self.session.inherited(general) {
                // A member without a target could add or mask a role.
                Err(Error::Pending) => return Ok(None),
                rows => rows?,
            };
            for (member, feature) in inherited {
                if self.kind(member)?.is_a(kind) {
                    target = Some(feature);
                    break;
                }
            }
        }
        Ok(target.filter(|&t| t != local).map(|t| (local, t)))
    }

    /// The subject and objective whose redefinition is not known because of a
    /// member without a target in a general.
    pub(super) fn undecided_case_roles(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut roles = Vec::new();
        for kind in [Kind::SubjectMembership, Kind::ObjectiveMembership] {
            let Some(local) = self.own_role_feature(owner, kind)? else {
                continue;
            };
            for general in self.positional_generals(owner)? {
                if self.own_role_feature(general, kind)?.is_none()
                    && matches!(self.session.inherited(general), Err(Error::Pending))
                {
                    roles.push(local);
                    break;
                }
            }
        }
        Ok(roles)
    }

    fn case_roles(&self, owner: Handle, pairs: &mut Vec<(Handle, Handle)>) -> Result<()> {
        for general in self.positional_generals(owner)? {
            let Some(general) = self.feature_target(general)? else {
                continue;
            };
            let kind = self.kind(general)?;
            if general == owner || !(kind.is_a(Kind::CaseDefinition) || kind.is_a(Kind::CaseUsage))
            {
                continue;
            }
            pairs.extend(self.case_pair(owner, general, Kind::SubjectMembership)?);
            if let Some((objective, base)) =
                self.case_pair(owner, general, Kind::ObjectiveMembership)?
            {
                pairs.push((objective, base));
                pairs.extend(self.case_pair(objective, base, Kind::SubjectMembership)?);
            }
        }
        Ok(())
    }

    // The feature nested in each FlowEnd redefines both its explicit
    // endpoint and one side of Transfer. The payload is a separate role,
    // including for a message that has no FlowEnds.
    fn transfer_roles(&self, flow: Handle, pairs: &mut Vec<(Handle, Handle)>) -> Result<()> {
        for feature in
            self.owned_members_of_kind(flow, Kind::FeatureMembership, Kind::PayloadFeature)
        {
            if let Some(target) = self.standard_target(&["Transfers", "Transfer", "payload"])? {
                if self.kind(target)?.is_a(Kind::Feature) && feature != target {
                    pairs.push((feature, target));
                }
            }
        }
        let ends = self.owned_ends(flow)?;
        let [source, target] = ends.as_slice() else {
            return Ok(());
        };
        for (&end, side, role) in [
            (source, "source", "sourceOutput"),
            (target, "target", "targetInput"),
        ] {
            if self.kind(end)? != Kind::FlowEnd {
                continue;
            }
            let Some(feature) = self.first_nested_feature(end, false)? else {
                continue;
            };
            if let Some(general) = self.standard_target(&["Transfers", "Transfer", side, role])? {
                if self.kind(general)?.is_a(Kind::Feature) && feature != general {
                    pairs.push((feature, general));
                }
            }
        }
        Ok(())
    }

    // A nested step inherits positions through its own redefinitions.
    // Finish each enclosing level first, including any later declarations.
    pub(in crate::batch) fn infer_parameter_roles(&mut self) -> Result<()> {
        let mut owners = Vec::new();
        let mut fixed = Vec::new();
        let mut renderings = Vec::new();
        for (index, node) in self.open_nodes() {
            if node.kind.is_a(Kind::Flow) {
                self.transfer_roles(self.session.store.at(index)?, &mut fixed)?;
            } else if node.kind == Kind::ViewRenderingMembership {
                let (Some(view), Some(rendering)) = (node.parent, node.target) else {
                    continue;
                };
                let Some(base) = self.standard_target(&["Views", "View", "viewRendering"])? else {
                    continue;
                };
                if self.kind(rendering)? != Kind::RenderingUsage
                    || self.kind(base)? != Kind::RenderingUsage
                    || rendering == base
                {
                    continue;
                }
                renderings.push(index);
                // SysML 8.4.22.6. Redefine the inherited feature in the
                // view, not a standalone rendering it references.
                let inherited = self.inherited_role_candidates(
                    view,
                    None,
                    |k| matches!(k, Kind::ViewDefinition | Kind::ViewUsage),
                    |v| self.own_role_feature(v, Kind::ViewRenderingMembership),
                    |v| self.session.inheritance_generals(v),
                )?;
                if inherited.is_empty() {
                    fixed.push((rendering, base));
                } else {
                    for (_, target) in inherited {
                        if target != rendering && self.kind(target)? == Kind::RenderingUsage {
                            fixed.push((rendering, target));
                        }
                    }
                }
            }
            if !is_parameter_owner(node.kind) {
                continue;
            }
            let owner = self.session.store.at(index)?;
            if let Some(member) = node.parent {
                let edge = self.session.store.get(member)?;
                if edge.kind.is_a(Kind::FeatureMembership)
                    && edge.target == Some(owner)
                    && node.kind.is_a(Kind::Feature)
                    && edge.parent.is_some_and(|h| {
                        is_parameter_owner(self.session.store.nodes()[h.slot()].kind)
                    })
                {
                    continue;
                }
            }
            owners.push(owner);
        }
        self.add_roles(fixed)?;
        // Replace provisional reference spellings once all parent views
        // have contributed their rendering roles, including forward references.
        self.refresh_names_of(renderings, &mut Renamed::default())?;
        while !owners.is_empty() {
            let mut nested = Vec::new();
            let pairs = self.role_candidates(&owners, &mut nested)?;
            self.add_roles(pairs)?;
            owners = nested;
        }
        Ok(())
    }

    fn role_candidates(
        &self,
        owners: &[Handle],
        nested: &mut Vec<Handle>,
    ) -> Result<Vec<(Handle, Handle)>> {
        let mut pairs = Vec::new();
        for &owner in owners {
            let home = self.kind(owner)?;
            // The parameters of operators and calls need their operands and
            // callee. Those of a declared expression need only its generals.
            if home.is_a(Kind::Expression)
                && (home.is_a(Kind::Usage)
                    || home == Kind::Expression
                    || home.is_a(Kind::BooleanExpression))
            {
                let (deferred, positions) = (&mut Deferred::default(), &mut Positions::default());
                self.expression_parameters(owner, None, &mut pairs, deferred, positions)?;
            }
            if home.is_a(Kind::CaseDefinition) || home.is_a(Kind::CaseUsage) {
                self.case_roles(owner, &mut pairs)?;
            }
            let mut first = true;
            let mut ordinal = 0;
            let mut anchor = None;
            if home == Kind::AcceptActionUsage {
                if let Some(member) = self.parent(owner)? {
                    if let Some(container) = self.parent(member)? {
                        anchor = self.role_anchor(container, member, owner, false)?;
                    }
                }
            }
            for &member in self.children(owner)? {
                let relation = self.session.store.get(member)?;
                if !relation.kind.is_a(Kind::FeatureMembership) {
                    continue;
                }
                let Some(feature) = relation.target else {
                    continue;
                };
                let item = self.session.store.get(feature)?;
                if item.parent != Some(member) || !item.kind.is_a(Kind::Feature) {
                    continue;
                }
                if is_parameter_owner(item.kind) {
                    nested.push(feature);
                }
                let role = self.role_anchor(owner, member, feature, first)?;
                first = false;
                let position = if relation.kind.is_a(Kind::ReturnParameterMembership) {
                    Some(Position::Result)
                } else if self.scalar_text(feature, Field::Direction).is_some() {
                    Some(next_position(&mut ordinal, relation.kind))
                } else {
                    None
                };
                if role.is_none() && (position.is_none() || home.is_a(Kind::Expression)) {
                    continue;
                }
                if item.is_end
                    || relation.kind.is_a(Kind::EndFeatureMembership)
                    || item.children.iter().any(|id| {
                        let kind = self.session.store.nodes()[id.slot()].kind;
                        kind.is_a(Kind::Conjugation) || kind.is_a(Kind::FeatureChaining)
                    })
                {
                    continue;
                }
                if let Some(target) = role {
                    pairs.push((feature, target));
                } else if let Some(slot) = position {
                    for (_, target) in self.position_candidates(owner, slot, anchor)? {
                        if target != feature {
                            pairs.push((feature, target));
                        }
                    }
                }
            }
        }
        Ok(pairs)
    }
}

impl Batch {
    pub(in crate::batch) fn inherited_result(&self, h: Handle) -> Result<Option<Handle>> {
        self.position_target(h, Position::Result)
    }

    pub(in crate::batch) fn expression_parameters(
        &self,
        h: Handle,
        invoked: Option<Handle>,
        pairs: &mut Vec<(Handle, Handle)>,
        deferred: &mut Deferred,
        positions: &mut Positions,
    ) -> Result<()> {
        let kind = self.kind(h)?;
        let trigger = kind == Kind::TriggerInvocationExpression;
        if trigger && invoked.is_none() {
            // A trigger requires its mounted Function even when a general
            // evaluation already supplies an inherited result.
            deferred.generals(h);
        }
        let valuing_reference = kind == Kind::FeatureReferenceExpression
            && self
                .parent(h)?
                .is_some_and(|p| self.kind(p) == Ok(Kind::FeatureValue));
        let mut generals = Vec::new();
        self.explicit_generals(h, &mut generals)?;
        // Classifier invocations add a typing before default generals.
        // A feature invocation instead subsets its callee after them.
        // Both count when testing whether a default is redundant.
        let subsetting = match invoked {
            Some(t) if self.kind(t)?.is_a(Kind::Feature) => Some(t),
            _ => {
                generals.extend(invoked);
                None
            }
        };
        if let Some(extra) = self.session.role_redefinitions.get(&h) {
            generals.extend(extra);
        }
        // A redefined feature already supplies the positions of every
        // default it specializes. Only independent defaults introduce roles.
        if let Some(extra) = self.session.library_generals.get(h) {
            let known = generals.len();
            // As in positional_generals.
            let value = self.session.valued.get(&h);
            'candidate: for &t in extra.iter().filter(|&t| Some(t) != value) {
                for &g in generals[..known].iter().chain(&subsetting) {
                    if self.kind(g)?.is_a(Kind::Feature) && self.specializes(g, t)? {
                        continue 'candidate;
                    }
                }
                generals.push(t);
            }
        }
        generals.extend(subsetting);
        let mut ordinal = 0;
        for &id in self.children(h)? {
            let item = self.session.store.get(id)?;
            if !item.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(t) = item.target else { continue };
            let slot = if item.kind == Kind::ReturnParameterMembership {
                Position::Result
            } else if self.scalar_text(t, Field::Direction).is_some() {
                next_position(&mut ordinal, item.kind)
            } else {
                continue;
            };
            if kind.is_a(Kind::InvocationExpression)
                && matches!(slot, Position::Parameter(_))
                && self.named_argument(t)?
            {
                continue;
            }
            let mut used = Vec::new();
            for &general in &generals {
                let known = positions.entry(general).or_default();
                let feature = match known.iter().find(|(at, _)| *at == slot) {
                    Some(&(_, feature)) => feature,
                    None => {
                        let feature = match self.own_position(general, slot)? {
                            Some(v) => Some(v),
                            None => self.position_target(general, slot)?,
                        };
                        known.push((slot, feature));
                        feature
                    }
                };
                if let Some(v) = feature {
                    if v != t && !used.contains(&v) {
                        pairs.push((t, v));
                        used.push(v);
                    }
                }
            }
            // Defer only the parameter that cannot select its role. Its
            // explicit identity is still a valid binding endpoint.
            let missing_role = match slot {
                Position::Parameter(_) => trigger && used.is_empty(),
                Position::Result => valuing_reference && used.is_empty(),
            };
            if (trigger && invoked.is_none()) || missing_role {
                deferred.generals(t);
            }
        }
        Ok(())
    }
}
