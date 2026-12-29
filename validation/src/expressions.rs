//! Check expressions against the same declarations and relationships used
//! in completion. An unavailable callee cannot decide argument conformance.
use super::{known, Checks, Code, Error, Field, Handle, Kind, Result, Severity, Visibility};
use std::collections::HashSet;
use sysml_semantics::batch::LinkProperty;

pub(super) use sysml_semantics::batch::queries::input;
use sysml_semantics::batch::queries::{direction, direction_of};

impl Checks<'_> {
    pub(super) fn expression(&mut self, h: Handle, kind: Kind) -> Result<()> {
        use Code::*;
        let b = self.batch;
        if h.slot() >= b.explicit_count() {
            return Ok(());
        }
        let operator = match kind {
            Kind::CollectExpression => Some(("collect", CollectExpressionOperator)),
            Kind::SelectExpression => Some(("select", SelectExpressionOperator)),
            Kind::IndexExpression => Some(("#", IndexExpressionOperator)),
            Kind::FeatureChainExpression => Some((".", FeatureChainExpressionOperator)),
            _ => None,
        };
        if let Some((expected, code)) = operator {
            if b.scalar_text(h, Field::Operator) != Some(expected) {
                self.error(h, code, format!("The required operator is '{expected}'."))?;
            }
        }
        if kind.is_a(Kind::MetadataAccessExpression) && b.designation(h)?.is_none() {
            self.error(
                h,
                MetadataAccessExpressionReferencedElement,
                "A metadata access requires a membership for its referenced element.",
            )?;
        }
        let reference = kind.is_a(Kind::FeatureReferenceExpression);
        if !reference && !kind.is_a(Kind::InstantiationExpression) {
            return Ok(());
        }
        // Ownership and uniqueness are independent constraints. A second
        // return does not make the first one cease to belong to this type.
        let result = b
            .first_owned_return(h)
            .and_then(|id| b.nodes()[id.slot()].target);
        if result.is_none() {
            let code = if reference {
                FeatureReferenceExpressionResult
            } else {
                InstantiationExpressionResult
            };
            self.error(h, code, "The expression must own its result parameter.")?;
        }
        if reference {
            let mut message = "The reference must identify a feature.".to_owned();
            let severity = match b.reference_member(h)? {
                None if b.implicit_self_operand(h)? => {
                    if b.standard_target(&["Base", "Anything", "self"])?.is_some() {
                        return Ok(());
                    }
                    Severity::Undecided
                }
                None => Severity::Error,
                Some(member) => match b.node(member)?.target {
                    Some(t) if b.kind(t)?.is_a(Kind::Feature) => return Ok(()),
                    Some(t) => {
                        if let Some(name) = known(self.names.qualified_name(t))?.flatten() {
                            message += &format!(" {name} is of kind {}.", b.kind(t)?.name());
                        }
                        Severity::Error
                    }
                    None => {
                        message = "What this name means is open, so it may be no feature.".into();
                        Severity::Undecided
                    }
                },
            };
            return self.report(
                h,
                FeatureReferenceExpressionReferentIsFeature,
                severity,
                message,
            );
        }
        self.instantiation(h, kind, result)
    }

    fn instantiation(&mut self, h: Handle, kind: Kind, result: Option<Handle>) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let invocation = kind.is_a(Kind::InvocationExpression);
        let constructor = kind.is_a(Kind::ConstructorExpression);
        // The derived result is the first return, even if a duplicate
        // independently violates the result membership limit.
        let result = if invocation {
            b.effective_result(h)?
        } else {
            result
        };
        let mut bound = false;
        let mut pending = false;
        for id in b.owned_relationships(h, Kind::FeatureMembership) {
            let edge = b.node(id)?;
            let Some(feature) = edge.target else {
                continue;
            };
            if Some(feature) == result {
                continue;
            }
            if constructor {
                self.error(
                    feature,
                    ConstructorExpressionOwnedFeatures,
                    "Only the result belongs directly to a constructor.",
                )?;
                continue;
            }
            if !invocation {
                continue;
            }
            // KerML 8.3.4.8.8 requires a behavior binding to be an owned
            // feature. Its endpoints and direction are independent checks.
            let binding = b.kind(feature)?.is_a(Kind::BindingConnector);
            let result_binding = if binding {
                match known(b.links(feature, LinkProperty::RelatedFeature))? {
                    Some(ends) => ends.contains(&h) && result.is_some_and(|r| ends.contains(&r)),
                    None => {
                        pending = true;
                        false
                    }
                }
            } else {
                false
            };
            bound |= result_binding;
            // Completion adds the result binding every behavior call requires.
            // It is part of a valid call, not an argument with a wrong direction.
            let required = result_binding && b.is_implied(feature)?;
            if !required && direction(b, feature) != Some("in") {
                self.error(
                    feature,
                    InvocationExpressionOwnedFeatures,
                    if binding {
                        "A binding owned as an invocation feature must have input direction."
                    } else {
                        "An invocation argument requires the input direction."
                    },
                )?;
            }
        }
        let target = if kind.is_a(Kind::OperatorExpression) {
            b.operator_function(b.scalar_text(h, Field::Operator).unwrap_or_default())?
        } else if kind == Kind::TriggerInvocationExpression {
            b.trigger_function(h)?
        } else if let Some(member) = b.designation(h)? {
            b.node(member)?.target
        } else {
            self.error(
                h,
                InstantiationExpressionInstantiatedType,
                "The expression has no instantiated type.",
            )?;
            if invocation {
                self.error(
                    h,
                    InvocationExpressionInstantiatedType,
                    "The invocation has no behavior.",
                )?;
            }
            return Ok(());
        };
        if kind == Kind::FeatureChainExpression {
            self.chain_expression(h, target)?;
        }
        let Some(callee) = target else {
            self.undecided(
                h,
                InstantiationExpressionInstantiatedType,
                "The instantiated type is unresolved.",
            )?;
            if invocation {
                self.undecided(
                    h,
                    InvocationExpressionInstantiatedType,
                    "The invoked behavior is unresolved.",
                )?;
            }
            return Ok(());
        };
        let k = b.kind(callee)?;
        if !k.is_a(Kind::Type) {
            self.error(
                h,
                InstantiationExpressionInstantiatedType,
                "The instantiated element must be a type.",
            )?;
        }
        if invocation {
            // Resolve the behavior once for both the type and binding
            // checks. A feature with unsettled types cannot decide either.
            let behavior = if k.is_a(Kind::Feature) {
                match known(b.complete_types(callee))? {
                    Some(types) if b.is_completed(callee)? => match types.as_slice() {
                        [t] => Some(b.kind(*t)?),
                        _ => Some(k),
                    },
                    _ => None,
                }
            } else {
                Some(k)
            };
            let valid = behavior.map(|t| t.is_a(Kind::Behavior));
            if kind == Kind::InvocationExpression
                && result.is_some()
                && !bound
                && b.body_complete(h)
                && !b.completion_deferred(h)
                && behavior.is_some_and(|t| t.is_a(Kind::Behavior) && !t.is_a(Kind::Function))
            {
                self.report(
                    h,
                    InvocationExpressionBehaviorBindingConnector,
                    if pending {
                        Severity::Undecided
                    } else {
                        Severity::Error
                    },
                    "A behavior invocation must own a binding between itself and its result.",
                )?;
            }
            if valid != Some(true) {
                self.report(
                    h,
                    InvocationExpressionInstantiatedType,
                    if valid.is_none() {
                        Severity::Undecided
                    } else {
                        Severity::Error
                    },
                    "An invocation requires a behavior or a feature typed by one behavior.",
                )?;
            }
            if k.is_a(Kind::Type) {
                self.arguments(h, callee, false)?;
            }
        } else if constructor && k.is_a(Kind::Type) {
            if let Some(result) = result {
                self.arguments(result, callee, true)?;
            }
        }
        Ok(())
    }

    // Whether a missing general can supply the input that an argument names or
    // redefines by position. The answer is kept for the other arguments.
    fn open_inputs(&mut self, callee: Handle, known: &mut Option<bool>) -> Result<bool> {
        if let Some(open) = *known {
            return Ok(open);
        }
        let open = self.parents.inherited(self.batch, callee)?.is_none()
            || self.parents.incomplete_names.contains(&callee);
        *known = Some(open);
        Ok(open)
    }

    // An invocation counts only input targets for arity, but any effective
    // feature for uniqueness. Constructors count only public features for both.
    fn arguments(&mut self, owner: Handle, callee: Handle, constructor: bool) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let mut bound = HashSet::new();
        let mut inherited = None;
        let mut open = None;
        // Positional constructor arguments can still acquire a target only
        // while there is a public feature at the corresponding position.
        let mut slots = if constructor && self.parents.inherited(b, callee)?.is_some() {
            Some(b.public_features(callee)?.len())
        } else {
            None
        };
        let mut type_operand = !constructor && b.scalar_text(owner, Field::Operator) == Some("all");
        for m in b.owned_relationships(owner, Kind::FeatureMembership) {
            let row = b.node(m)?;
            let Some(actual) = row.target else { continue };
            if !constructor && !input(b, actual) {
                continue;
            }
            let mut seen = HashSet::new();
            let mut count = 0;
            let mut unresolved = constructor && slots.is_none();
            let mut duplicate = false;
            let mut positional = true;
            for id in b.owned_relationships(actual, Kind::Redefinition) {
                positional = false;
                let edge = b.node(id)?;
                let Some(formal) = edge.target else {
                    // The missing name has its own finding. What the argument
                    // redefines follows from it.
                    unresolved = true;
                    continue;
                };
                if !seen.insert(formal) {
                    continue;
                }
                let Some(membership) = b.owning_relationship(formal) else {
                    continue;
                };
                let member = b.node(membership)?;
                if !member.kind.is_a(Kind::FeatureMembership)
                    || (constructor && member.visibility != Visibility::Public)
                {
                    continue;
                }
                let Some(declaring) = b.owning_related_element(membership) else {
                    continue;
                };
                if declaring != callee {
                    if !b.kind(declaring)?.is_a(Kind::Type) {
                        continue;
                    }
                    if inherited.is_none() {
                        inherited = Some(self.parents.inherited(b, callee)?);
                    }
                    let Some(Some(rows)) = &inherited else {
                        unresolved = true;
                        continue;
                    };
                    if !rows.contains(&(membership, formal)) || !b.specializes(callee, declaring)? {
                        continue;
                    }
                }
                // KerML deriveTypeInput uses the direction relative to the
                // invoked type. Conjugation can reverse an inherited formal,
                // but never changes which features count for duplicates.
                if constructor {
                    count += 1;
                } else {
                    match direction_of(b, callee, formal) {
                        Ok(Some("in" | "inout")) => count += 1,
                        Ok(_) => {}
                        Err(open!()) => unresolved = true,
                        Err(error) => return Err(error),
                    }
                }
                duplicate |= !bound.insert(formal);
            }
            // The first operand of 'all' identifies a type, not a value argument.
            if std::mem::take(&mut type_operand)
                && positional
                && !unresolved
                && b.owned_relationships(actual, Kind::FeatureTyping)
                    .next()
                    .is_some()
            {
                continue;
            }
            let pending = unresolved
                || (positional
                    && count == 0
                    && slots != Some(0)
                    && (!b.is_completed(actual)? || self.open_inputs(callee, &mut open)?));
            slots = slots.map(|n| n.saturating_sub(1));
            let (code, message) = if constructor {
                (
                    ConstructorExpressionResultFeatureRedefinition,
                    "An argument must redefine one public feature of the constructed type.",
                )
            } else {
                (
                    InvocationExpressionParameterRedefinition,
                    "Match this argument to one input parameter of the invoked type.",
                )
            };
            if count > 1 || (!pending && count == 0) {
                self.error(actual, code, message)?;
            } else if pending {
                self.undecided(actual, code, "The argument's redefinitions are incomplete.")?;
            }
            if duplicate {
                let code = if constructor {
                    ConstructorExpressionNoDuplicateFeatureRedefinition
                } else {
                    InvocationExpressionNoDuplicateParameterRedefinition
                };
                let message = if !constructor && seen.len() == 1 && count == 1 {
                    "Remove the duplicate argument for this input parameter."
                } else {
                    "Remove the duplicate argument for this feature."
                };
                self.error(actual, code, message)?;
            }
        }
        Ok(())
    }
}
