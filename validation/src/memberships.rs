//! Only the immediate owner and the actual member participate in these
//! checks. Inherited parameters retain their original declaring type.
use super::{Batch, Checks, Code, Error, Field, Handle, Kind, Result};

fn constructor_result(b: &Batch, owner: Handle) -> Result<bool> {
    let Some(ret) = b.parent(owner)? else {
        return Ok(false);
    };
    if !b.kind(ret)?.is_a(Kind::ReturnParameterMembership) {
        return Ok(false);
    }
    let Some(call) = b.parent(ret)? else {
        return Ok(false);
    };
    Ok(b.kind(call)?.is_a(Kind::ConstructorExpression))
}

fn is_objective(b: &Batch, owner: Handle) -> Result<bool> {
    if !b.kind(owner)?.is_a(Kind::RequirementUsage) {
        return Ok(false);
    }
    match b.parent(owner)? {
        Some(membership) => Ok(b.kind(membership)? == Kind::ObjectiveMembership),
        None => Ok(false),
    }
}

impl Checks<'_> {
    pub(super) fn membership(&mut self, id: Handle, kind: Kind) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let m = b.node(id)?;
        let owner = m.parent.ok_or(Error::Missing)?;
        let parent = b.kind(owner)?;
        if kind.is_a(Kind::ParameterMembership) {
            let accepted = parent.is_a(Kind::Behavior)
                || parent.is_a(Kind::Step)
                || constructor_result(b, owner)?;
            if !accepted {
                self.error(
                    id,
                    ParameterMembershipOwningType,
                    "This parameter requires a behavior, step or constructor result as its owner.",
                )?;
            }
            let direction = b.parameter_direction(id)?;
            if let Some(t) = m.target {
                if t.slot() < b.explicit_count()
                    && b.scalar_text(t, Field::Direction) != Some(direction)
                {
                    self.error(
                        t,
                        ParameterMembershipParameterDirection,
                        format!("The required direction for this parameter is '{direction}'."),
                    )?;
                }
            } else {
                self.undecided(
                    id,
                    ParameterMembershipParameterDirection,
                    "The direction of this parameter is not known.",
                )?;
            }
        }

        let requirement =
            parent.is_a(Kind::RequirementDefinition) || parent.is_a(Kind::RequirementUsage);
        let case = parent.is_a(Kind::CaseDefinition) || parent.is_a(Kind::CaseUsage);
        let expression = parent.is_a(Kind::Function) || parent.is_a(Kind::Expression);
        let invalid = match kind {
            Kind::ActorMembership if !requirement && !case => Some((
                ActorMembershipOwningType,
                "This actor must belong to a requirement or case.",
            )),
            Kind::SubjectMembership if !requirement && !case => Some((
                SubjectMembershipOwningType,
                "This subject must belong to a requirement or case.",
            )),
            Kind::StakeholderMembership if !requirement => Some((
                StakeholderMembershipOwningType,
                "This stakeholder must belong to a requirement.",
            )),
            Kind::ObjectiveMembership if !case => Some((
                ObjectiveMembershipOwningType,
                "An objective belongs to a case definition or usage.",
            )),
            Kind::ViewRenderingMembership
                if !parent.is_a(Kind::ViewDefinition) && !parent.is_a(Kind::ViewUsage) =>
            {
                Some((
                    ViewRenderingMembershipOwningType,
                    "This rendering requires an enclosing view.",
                ))
            }
            Kind::ReturnParameterMembership if !expression => Some((
                ReturnParameterMembershipOwningType,
                "Only a function or expression can own a return parameter.",
            )),
            Kind::ResultExpressionMembership if !expression => Some((
                ResultExpressionMembershipOwningType,
                "Only a function or expression can own a result expression.",
            )),
            Kind::RequirementVerificationMembership if !is_objective(b, owner)? => Some((
                RequirementVerificationMembershipOwningType,
                "The enclosing requirement must be the objective of a case.",
            )),
            _ => None,
        };
        if let Some((code, text)) = invalid {
            self.error(id, code, text)?;
        }
        if kind.is_a(Kind::RequirementConstraintMembership) {
            if !requirement {
                self.error(
                    id,
                    RequirementConstraintMembershipOwningType,
                    "This constraint requires an enclosing requirement definition or usage.",
                )?;
            }
            self.composite_member(id, RequirementConstraintMembershipIsComposite)?;
            if b.scalar_text(id, Field::Kind) != Some("requirement") {
                let code = match kind {
                    Kind::RequirementVerificationMembership => {
                        RequirementVerificationMembershipKind
                    }
                    Kind::FramedConcernMembership => FramedConcernMembershipConstraintKind,
                    _ => return Ok(()),
                };
                self.error(
                    id,
                    code,
                    "This membership must have constraint kind 'requirement'.",
                )?;
            }
        } else if kind == Kind::ObjectiveMembership {
            self.composite_member(id, ObjectiveMembershipIsComposite)?;
        }
        Ok(())
    }

    fn composite_member(&mut self, id: Handle, code: Code) -> Result<()> {
        let b = self.batch;
        match b.node(id)?.target {
            Some(feature) if feature.slot() < b.explicit_count() => {
                if !b.flag(feature, Field::IsComposite) {
                    self.error(
                        id,
                        code,
                        "The member feature of this relationship must be composite.",
                    )?;
                }
                Ok(())
            }
            _ => self.undecided(id, code, "The member's composition is unresolved."),
        }
    }
}
