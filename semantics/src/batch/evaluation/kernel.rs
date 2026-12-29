//! Intrinsic operations shared with downstream calculation queries.
pub use super::instances::{trace, InstanceQuery};
pub use super::operators::real;
pub use super::quantity::{project, require_measurement_unit, Magnitude, QuantityFacts};
pub use super::Stop;
use super::*;

pub fn symbolic(batch: &Batch, expression: Handle) -> Result<Evaluation> {
    Evaluation::from_answer(batch.evaluate_values(
        expression,
        &mut Budget(1 << 20),
        Execution::Calculation,
    ))
}

pub fn name_the_open(
    batch: &Batch,
    expression: Handle,
    answer: Result<Evaluation>,
) -> Result<Evaluation> {
    batch.name_the_open(expression, answer)
}

pub fn enumerated(batch: &Batch, feature: Handle) -> Result<bool> {
    batch.enumerated(feature)
}

pub fn feature_expression(batch: &Batch, feature: Handle) -> Result<Handle> {
    batch.first_target(feature, Kind::FeatureValue)
}

pub fn quantity_issue(batch: &Batch, expression: Handle) -> Result<Option<QuantityIssue>> {
    batch.quantity_issue(expression)
}

pub fn measure(batch: &Batch, expression: Handle) -> Answer<Magnitude> {
    batch.evaluate_instance_quantity(expression)
}
