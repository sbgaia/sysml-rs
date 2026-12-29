use super::{kernel, require, Batch, Error, Handle, Kind, QuantityError, ReferenceQuantity, Stop};

fn calculation_error(error: Stop) -> QuantityError {
    match error {
        Stop::NotEvaluable => QuantityError::Model(Error::Unsupported),
        other => other.into(),
    }
}

/// Evaluate a scalar quantity with linear units, numeric powers,
/// products, quotients, sums and differences. Interval scales require
/// an explicit one-dimensional placement with a unit and origin.
/// Cyclic ratio and logarithmic scales use their declared modulus
/// or reference quantity. The reference units retain their identities.
///
/// Follow persistent feature bindings and check model dimensions,
/// declared kinds and reference unit identities. Rational arithmetic is
/// exact. Other functions and the final public number use finite binary64.
/// An exact integer outside that precision yields `Precision`.
/// A missing binding yields `NoValue`.
///
/// Integer sums and products stay exact until then, with a limit on the
/// work. Powers of two are combined before scaling, so `2^1100 / 4^500`
/// does not overflow. A real factor whose power leaves the normal range
/// needs an integer exponent below 1024 in absolute value.
pub fn evaluate_quantity(
    batch: &Batch,
    expression: Handle,
) -> Result<ReferenceQuantity, QuantityError> {
    let result = calculate_quantity(batch, expression)?.into_reference()?;
    Ok(ReferenceQuantity {
        expression,
        number: kernel::real(&result.number).map_err(|_| QuantityError::Precision)?,
        units: result.units,
    })
}

/// Return the scalar magnitude expressed in a model-declared measurement
/// unit. The quantity must be free and convert to the same reference
/// units as the requested unit. A point requires a scale with an origin.
pub fn evaluate_quantity_in(
    batch: &Batch,
    expression: Handle,
    unit: Handle,
) -> Result<f64, QuantityError> {
    kernel::require_measurement_unit(batch, unit)?;
    let value = calculate_quantity(batch, expression)?.converted(batch, unit)?;
    kernel::real(&value).map_err(|_| QuantityError::Precision)
}

fn calculate_quantity(
    batch: &Batch,
    expression: Handle,
) -> Result<kernel::Magnitude, QuantityError> {
    require(batch, expression, Kind::Expression)?;
    if !batch.is_bound() {
        return Err(Error::Pending.into());
    }
    if let Some(issue) = kernel::quantity_issue(batch, expression)? {
        return Err(issue.into());
    }
    kernel::measure(batch, expression).map_err(calculation_error)
}

/// Reduce one source bracket expression with linear multiplicative
/// conversions and numeric powers. An unresolved, non-linear, ambiguous
/// or unsupported conversion has no projection.
pub fn quantity_in_reference_unit(
    batch: &Batch,
    expression: Handle,
) -> sysml_semantics::Result<Option<ReferenceQuantity>> {
    require(batch, expression, Kind::Expression)?;
    if !batch.is_bound() {
        return Err(Error::Pending);
    }
    match kernel::project(batch, expression) {
        Ok(quantity) => Ok(Some(quantity)),
        Err(
            Stop::Error(Error::Pending | Error::Duplicate)
            | Stop::Unresolved(_)
            | Stop::NotEvaluable
            | Stop::Unsupported
            | Stop::Quantity(_)
            | Stop::Unbounded,
        ) => Ok(None),
        Err(Stop::Error(e)) => Err(e),
    }
}
