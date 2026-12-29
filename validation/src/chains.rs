//! A feature chain checks each successive pair. A dot expression checks
//! its target against the result of the argument bound to the operator.
use super::{
    expressions::input, featuring::featured_within, known, Batch, Checks, Code, Error, Field,
    Handle, Kind, Result,
};
use sysml_semantics::batch::queries::Anchor;

impl Checks<'_> {
    pub(super) fn chain_link(
        &mut self,
        owner: Handle,
        edge: Handle,
        previous: Option<Handle>,
        next: Option<Handle>,
    ) -> Result<()> {
        if self.in_implied || self.batch.is_required(owner)? || self.batch.is_required(edge)? {
            return Ok(());
        }
        let code = Code::FeatureChainingFeatureConformance;
        let valid = match (previous, next) {
            (Some(source), Some(target)) => featured_within(self.batch, target, Some(source))?,
            _ => None,
        };
        match valid {
            Some(true) => Ok(()),
            Some(false) => self.error(
                edge,
                code,
                "Choose a feature accessible from the previous feature in the chain.",
            ),
            None => self.undecided(
                edge,
                code,
                "The chaining features or their featuring types are unresolved.",
            ),
        }
    }

    pub(super) fn chain_expression(
        &mut self,
        expression: Handle,
        operator: Option<Handle>,
    ) -> Result<()> {
        let b = self.batch;
        let Some(member) = b.reference_member(expression)? else {
            return Ok(());
        };
        let code = Code::FeatureChainExpressionConformance;
        let valid = match b.node(member)?.target {
            None => None,
            Some(t) if !b.kind(t)?.is_a(Kind::Feature) => Some(false),
            Some(_) if b.scalar_text(expression, Field::Operator) != Some(".") => return Ok(()),
            Some(_) if !b.body_complete(expression) => None,
            Some(target) => match known(dot_result(b, expression, operator))? {
                Some(Some(result)) => featured_within(b, target, Some(result))?,
                Some(None) => return Ok(()),
                None => None,
            },
        };
        match valid {
            Some(true) => Ok(()),
            Some(false) => self.error(
                member,
                code,
                "Select a feature accessible from the result of the preceding expression.",
            ),
            None => self.undecided(
                member,
                code,
                "The target or the result of the chain's argument is unresolved.",
            ),
        }
    }
}

// InvocationExpression::argument selects valuations through redefinitions
// of the invoked input. A completed dot with no argument imposes no test.
fn dot_result(b: &Batch, expression: Handle, operator: Option<Handle>) -> Result<Option<Handle>> {
    let Some(operator) = operator else {
        return match b.standard_anchor(&["ControlFunctions", "."])? {
            Anchor::Missing => Ok(None),
            _ => Err(Error::Pending),
        };
    };
    let Some(formal) = b.first_nested_feature(operator, true)? else {
        return Ok(None);
    };
    let actual = b.first_target(expression, Kind::ParameterMembership)?;
    if !input(b, formal) || !input(b, actual) {
        return Ok(None);
    }
    if !b.redefines_role(actual, formal)? {
        return if b.open_redefinitions(actual) {
            Err(Error::Pending)
        } else {
            Ok(None)
        };
    }
    // A parameter has at most one valuation. During edits a second
    // FeatureValue makes the source ambiguous even before it has a value.
    let mut values = b.owned_relationships(actual, Kind::FeatureValue);
    let value = values.next().ok_or(Error::Pending)?;
    if values.next().is_some() {
        return Ok(None);
    }
    let argument = b.node(value)?.target.ok_or(Error::Pending)?;
    match b.effective_result(argument)? {
        None if b.completion_deferred(argument) => Err(Error::Pending),
        result => Ok(result),
    }
}
