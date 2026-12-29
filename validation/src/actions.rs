//! Owned action inputs, state subactions and transition roles.
use super::{known, Checks, Code, Error, Field, Handle, Kind, Result, Severity};

impl Checks<'_> {
    pub(super) fn action(&mut self, h: Handle, kind: Kind) -> Result<()> {
        use Code::*;
        match kind {
            Kind::StateDefinition => self.state_roles(h, StateDefinitionStateSubactionKind),
            k if k.is_a(Kind::StateUsage) => self.state_roles(h, StateUsageStateSubactionKind),
            Kind::StateSubactionMembership => {
                let owner = self.batch.parent(h)?.ok_or(Error::Missing)?;
                let k = self.batch.kind(owner)?;
                if k.is_a(Kind::StateDefinition) || k.is_a(Kind::StateUsage) {
                    return Ok(());
                }
                self.error(
                    h,
                    StateSubactionMembershipOwningType,
                    "An entry, do or exit action requires an enclosing state.",
                )
            }
            Kind::TransitionFeatureMembership => self.transition_role(h),
            Kind::TransitionUsage => self.transition(h),
            Kind::AcceptActionUsage => self.inputs(h, AcceptActionUsageParameters, 2),
            Kind::AssignmentActionUsage => self.assignment(h),
            Kind::SendActionUsage => self.send(h),
            Kind::IfActionUsage => self.inputs(h, IfActionUsageParameters, 2),
            Kind::WhileLoopActionUsage => self.inputs(h, WhileLoopActionUsage, 2),
            Kind::ForLoopActionUsage => {
                let first = self.batch.first_nested_feature(h, false)?;
                let kind = first.map(|f| self.batch.kind(f)).transpose()?;
                if !kind.is_some_and(|k| k.is_a(Kind::ReferenceUsage)) {
                    self.error(
                        h,
                        ForLoopActionUsageLoopVariable,
                        "The first owned feature of a for loop must be a reference usage.",
                    )?;
                }
                self.inputs(h, ForLoopActionUsageParameters, 2)
            }
            _ => Ok(()),
        }
    }

    fn inputs(&mut self, h: Handle, code: Code, required: usize) -> Result<()> {
        let count = self.batch.action_inputs(h)?.count();
        let exact = code == Code::ForLoopActionUsageParameters;
        if count < required || (exact && count > required) {
            let expected = match (exact, required) {
                (true, _) => "exactly two owned input parameters",
                (_, 3) => "at least three owned input parameters",
                (_, 1) => "at least one owned input parameter",
                _ => "at least two owned input parameters",
            };
            self.error(
                h,
                code,
                format!("This action needs {expected}. Found {count}."),
            )?;
        }
        Ok(())
    }

    // Retain role-specific diagnostics for edited positional inputs.
    fn send_parameters(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        let inputs = b.input_parameters(h)?;
        if inputs.len() >= 3 {
            return Ok(());
        }
        let mut slots = 0;
        let mut lost = Vec::new();
        for id in b.owned_relationships(h, Kind::ParameterMembership) {
            let member = b.node(id)?;
            // Other parameter memberships have their own required directions.
            if member.kind != Kind::ParameterMembership {
                continue;
            }
            // The membership check reports an unavailable parameter.
            let Some(parameter) = member.target else {
                continue;
            };
            slots += 1;
            if !inputs.contains(&parameter) {
                lost.push(match slots {
                    1 => "payload",
                    2 => "sender",
                    3 => "receiver",
                    _ => "additional",
                });
            }
        }
        if lost.is_empty() {
            return self.inputs(h, Code::SendActionParameters, 3);
        }
        let (noun, verb) = if lost.len() == 1 {
            ("parameter", "is not an input")
        } else {
            ("parameters", "are not inputs")
        };
        self.error(
            h,
            Code::SendActionParameters,
            format!(
                "A send action needs owned inputs for its payload, sender and receiver. \
                 The {} {noun} {verb}.",
                lost.join(" and ")
            ),
        )
    }

    // A port after "to" is the receiver itself. A "via" clause selects an
    // outgoing route and supplies no receiver argument.
    fn receiver(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        let code = Code::SendActionUsageReceiver;
        let open = "The receiver is unresolved.";
        let receiver = match b.action_argument(h, 3) {
            Ok(Some(receiver)) => receiver,
            Ok(None) | Err(Error::WrongKind) => return Ok(()),
            Err(open!()) => return self.undecided(h, code, open),
            Err(error) => return Err(error),
        };
        let referent = b.feature_referent(receiver)?;
        let target = match (b.kind(receiver)?, referent) {
            (Kind::FeatureReferenceExpression, t) => t,
            (Kind::FeatureChainExpression, Some(chain)) => b.feature_target(chain)?,
            (Kind::FeatureChainExpression, None) => None,
            _ => return Ok(()),
        };
        match target.map(|t| b.kind(t)).transpose()? {
            Some(Kind::PortUsage) => self.report(
                receiver,
                code,
                Severity::Warning,
                "This sends to the port itself. Use 'via' to route the message through it.",
            ),
            Some(_) => Ok(()),
            None => self.undecided(receiver, code, open),
        }
    }

    fn send(&mut self, h: Handle) -> Result<()> {
        self.send_parameters(h)?;
        let b = self.batch;
        self.receiver(h)?;

        let Some(member) = b.owning_relationship(h) else {
            return Ok(());
        };
        if !matches!(
            b.kind(member)?,
            Kind::TransitionFeatureMembership | Kind::StateSubactionMembership
        ) {
            return Ok(());
        }
        let code = Code::SendActionUsagePayloadArgument;
        match b.action_argument(h, 1) {
            Ok(Some(_)) => Ok(()),
            Ok(None) | Err(Error::WrongKind) => self.error(
                h,
                code,
                "A send action in a state or transition needs a payload expression.",
            ),
            Err(open!()) => self.undecided(h, code, "The payload expression is unresolved."),
            Err(error) => Err(error),
        }
    }

    fn assignment(&mut self, h: Handle) -> Result<()> {
        use sysml_semantics::batch::queries::AssignmentReferent;
        let b = self.batch;
        let (id, referent) = match b.assignment_referent(h)? {
            AssignmentReferent::Found {
                membership,
                feature,
            } => (membership, feature),
            AssignmentReferent::Unresolved(id) => {
                return self.undecided(
                    id,
                    Code::AssignmentActionUsageReferent,
                    "The assignment referent is unresolved.",
                );
            }
            AssignmentReferent::Invalid(id) => {
                return self.error(
                    id,
                    Code::AssignmentActionUsageReferent,
                    "An assignment must reference a feature other than metadata.",
                );
            }
        };
        let code = Code::AssignmentActionUsageReferentIsTimeVarying;
        let Some(target) = b.feature_target(referent)? else {
            return self.undecided(id, code, "The assigned feature chain is unresolved.");
        };
        self.require_variable(
            target,
            id,
            code,
            "The assigned feature must be able to vary over time.",
        )
    }

    fn state_roles(&mut self, state: Handle, code: Code) -> Result<()> {
        let b = self.batch;
        let mut seen = [false; 3];
        for &id in b.children(state)? {
            if b.kind(id)? != Kind::StateSubactionMembership {
                continue;
            }
            // The finding of the membership itself says that its kind is missing.
            let Some(role) = b.scalar_text(id, Field::Kind) else {
                continue;
            };
            let index = match role {
                "entry" => 0,
                "do" => 1,
                "exit" => 2,
                _ => return Err(Error::Unsupported),
            };
            if seen[index] {
                self.error(
                    id,
                    code,
                    format!("This state already declares the '{role}' action."),
                )?;
            }
            seen[index] = true;
        }
        Ok(())
    }

    fn transition_role(&mut self, member: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let role = b.node(member)?;
        let owner = role.parent.ok_or(Error::Missing)?;
        if b.kind(owner)? != Kind::TransitionUsage {
            self.error(
                member,
                TransitionFeatureMembershipOwningType,
                "Only a transition can own a trigger, guard or effect.",
            )?;
        }
        let item = role.target.map(|h| b.kind(h)).transpose()?;
        match b.scalar_text(member, Field::Kind) {
            Some("trigger") if !item.is_some_and(|k| k.is_a(Kind::AcceptActionUsage)) => self
                .error(
                    member,
                    TransitionFeatureMembershipTriggerAction,
                    "The trigger of this transition must be an accept action.",
                ),
            Some("guard") => self.transition_guard(member, role.target),
            Some("effect") if !item.is_some_and(|k| k.is_a(Kind::ActionUsage)) => self.error(
                member,
                TransitionFeatureMembershipEffectAction,
                "The effect of this transition must be an action.",
            ),
            _ => Ok(()),
        }
    }

    fn transition(&mut self, h: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        // sourceFeature() filters out non-actions. Distinguish an explicit
        // feature rejected by that filter from an unresolved membership.
        let mut open = false;
        let (source, mut missing) = match b.checked_transition_source(h) {
            Ok(Some((_, action))) => (Some(action), false),
            Ok(None) => (None, true),
            Err(open!()) => {
                open = true;
                self.undecided(
                    h,
                    TransitionUsageSource,
                    "The source of this transition is unresolved.",
                )?;
                (None, false)
            }
            Err(e) => return Err(e),
        };
        let mut succession = None;
        let mut triggered = false;
        for &id in b.children(h)? {
            let m = b.node(id)?;
            if missing
                && m.kind.is_a(Kind::Membership)
                && !m.kind.is_a(Kind::FeatureMembership)
                && m.target
                    .is_none_or(|t| b.nodes()[t.slot()].kind.is_a(Kind::Feature))
            {
                let message = match m.target {
                    Some(_) => "The source of a transition must designate an action usage.",
                    None => "This transition has no source. No state or entry action precedes it.",
                };
                self.error(h, TransitionUsageSource, message)?;
                missing = false;
            }
            if !m.kind.is_a(Kind::OwningMembership) {
                continue;
            }
            let Some(feature) = m.target else { continue };
            let item = b.kind(feature)?;
            if item.is_a(Kind::Succession) && succession.is_none() {
                succession = m.target;
            }
            if m.kind == Kind::TransitionFeatureMembership
                && b.scalar_text(id, Field::Kind) == Some("trigger")
                && item.is_a(Kind::AcceptActionUsage)
            {
                triggered = true;
                match source {
                    Some(source) if !b.kind(source)?.is_a(Kind::StateUsage) => {
                        self.error(
                            id,
                            TransitionUsageTriggerActions,
                            "A triggered transition requires a state as its source.",
                        )?;
                    }
                    None if open => {
                        self.undecided(
                            id,
                            TransitionUsageTriggerActions,
                            "The source of this triggered transition is unresolved.",
                        )?;
                    }
                    _ => {}
                }
            }
        }
        self.inputs(h, TransitionUsageParameters, if triggered { 2 } else { 1 })?;
        let target = self.transition_succession(h, succession)?;
        self.parallel_state(h, source, target)
    }

    // Only the first target determines TransitionUsage.target. All the
    // succession's target ends must designate actions.
    fn transition_succession(
        &mut self,
        h: Handle,
        succession: Option<Handle>,
    ) -> Result<Option<Handle>> {
        use Code::TransitionUsageSuccession;
        let b = self.batch;
        let Some(succession) = succession else {
            self.error(
                h,
                TransitionUsageSuccession,
                "This transition has no owned succession.",
            )?;
            return Ok(None);
        };
        let ends = known(b.end_prefix(succession, 2))?.unwrap_or_default();
        let mut pending = ends.len() < 2;
        let mut first_action = None;
        for (index, &end) in ends.iter().enumerate().skip(1) {
            let target = match known(b.first_target(end, Kind::ReferenceSubsetting))? {
                Some(feature) => b.feature_target(feature)?,
                None => None,
            };
            match target {
                Some(t) if !b.kind(t)?.is_a(Kind::ActionUsage) => {
                    self.error(
                        h,
                        TransitionUsageSuccession,
                        "The succession of this transition must target an action.",
                    )?;
                    return Ok(first_action);
                }
                Some(t) if index == 1 => first_action = Some(t),
                None => pending = true,
                _ => {}
            }
        }
        if pending {
            self.undecided(
                h,
                TransitionUsageSuccession,
                "The target of this transition is unresolved.",
            )?;
        }
        Ok(first_action)
    }
}
