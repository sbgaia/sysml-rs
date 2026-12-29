//! Count the distinct result and rendering memberships effective in this type.
use super::{parents::Members, Checks, Code, Handle, Kind, Result, Severity};

impl Checks<'_> {
    pub(super) fn results(
        &mut self,
        h: Handle,
        kind: Kind,
        inherited: Option<&Members>,
    ) -> Result<()> {
        use Code::*;
        let (expressions, parameters) = if kind.is_a(Kind::Expression) {
            (
                ExpressionResultExpressionMembership,
                ExpressionResultParameterMembership,
            )
        } else if kind.is_a(Kind::Function) {
            (
                FunctionResultExpressionMembership,
                FunctionResultParameterMembership,
            )
        } else if kind.is_a(Kind::ViewDefinition) {
            return self.effective_limit(
                h,
                inherited,
                Kind::ViewRenderingMembership,
                ViewDefinitionOnlyOneViewRendering,
            );
        } else if kind.is_a(Kind::ViewUsage) {
            return self.effective_limit(
                h,
                inherited,
                Kind::ViewRenderingMembership,
                ViewUsageOnlyOneViewRendering,
            );
        } else {
            return Ok(());
        };
        self.effective_limit(h, inherited, Kind::ResultExpressionMembership, expressions)?;
        self.effective_limit(h, inherited, Kind::ReturnParameterMembership, parameters)
    }

    fn effective_limit(
        &mut self,
        h: Handle,
        inherited: Option<&Members>,
        role: Kind,
        code: Code,
    ) -> Result<()> {
        let b = self.batch;
        let mut own = Vec::new();
        for &id in b.children(h)? {
            if b.kind(id)? == role {
                own.push(id);
            }
        }
        let mut count = 0;
        if let Some(rows) = inherited {
            for &(id, _) in rows {
                if b.kind(id)? != role || own.contains(&id) {
                    continue;
                }
                // Rendering and return parameters count featureMembership.
                // An imported member not declared by a supertype is excluded.
                // Result expressions instead count membership.
                if role != Kind::ResultExpressionMembership {
                    let Some(owner) = b.parent(id)? else { continue };
                    if !b.specializes(h, owner)? {
                        continue;
                    }
                }
                count += 1;
            }
        }
        let text = match role {
            Kind::ResultExpressionMembership => {
                "Only one result expression is allowed, inherited ones included."
            }
            Kind::ReturnParameterMembership => {
                "Only one return parameter is allowed, inherited ones included."
            }
            _ => {
                "A view can have at most one rendering across its declared and inherited features."
            }
        };
        self.limit(h, code, &own, inherited.map(|_| count), text)?;
        if role == Kind::ReturnParameterMembership
            && own.is_empty()
            && inherited.is_some()
            && count == 0
        {
            // Evaluation can supply the required return even without a
            // declaration in the source. Its absence needs a complete graph.
            let complete = match b.standard_target(&["Performances", "Evaluation"])? {
                Some(eval) if b.kind(eval)?.is_a(Kind::Function) => {
                    b.is_completed(h)? && b.specializes(h, eval)?
                }
                _ => false,
            };
            let (severity, message) = if complete {
                (
                    Severity::Error,
                    "No return parameter is declared or inherited.",
                )
            } else {
                (
                    Severity::Undecided,
                    "The library function that supplies the return parameter is unresolved.",
                )
            };
            self.report(h, code, severity, message)?;
        }
        Ok(())
    }
}
