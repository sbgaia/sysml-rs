use crate::{batch::Batch, views, Handle, Result};
use sysml_evaluation::{Evaluation, Members, OpenReason, QuantityError, ReferenceQuantity};
impl Batch {
    fn quantity_expression(&self, feature: Handle) -> std::result::Result<Handle, QuantityError> {
        let value = self
            .owned_feature_value(feature)?
            .ok_or(QuantityError::NoValue)?;
        views::feature_value::value(self, value)?.ok_or(QuantityError::NoValue)
    }

    /// Evaluate the feature's own value expression in reference units.
    pub fn evaluate_feature_quantity(
        &self,
        feature: Handle,
    ) -> std::result::Result<ReferenceQuantity, QuantityError> {
        self.evaluate_quantity(self.quantity_expression(feature)?)
    }

    /// Evaluate the feature's own value expression in the requested unit.
    pub fn evaluate_feature_quantity_in(
        &self,
        feature: Handle,
        unit: Handle,
    ) -> std::result::Result<f64, QuantityError> {
        self.evaluate_quantity_in(self.quantity_expression(feature)?, unit)
    }

    /// Evaluate the expression authored as the feature's own bound, initial or
    /// default value. This does not select an override or simulate a snapshot.
    pub fn evaluate_feature_value(&self, feature: Handle) -> Result<Evaluation> {
        sysml_evaluation::evaluate_feature_value(self, feature)
    }
    /// Evaluate an expression with calls to calculations, on the features of
    /// the usage or definition that encloses it. A calculation, constraint,
    /// requirement or case usage yields its own result.
    /// Omitted inputs can take a declared default in the function's scope.
    /// A missing reference on the selected path yields Evaluation::Unresolved,
    /// a value that the model leaves open Evaluation::Unsupported, a comparison
    /// that rounding could change Evaluation::TooClose and an
    /// operation without a result Evaluation::NotEvaluable.
    /// This operation is separate from standard model-level evaluation.
    pub fn evaluate_calculation(&self, expression: Handle) -> Result<Evaluation> {
        sysml_evaluation::evaluate_calculation(self, expression)
    }
    /// Like [Batch::evaluate_calculation]. With [Members::AllListed] a
    /// collection such as `part parts[*]` without a value of its own has
    /// exactly the values of the features that subset it.
    pub fn evaluate_calculation_with(
        &self,
        expression: Handle,
        members: Members,
    ) -> Result<Evaluation> {
        sysml_evaluation::evaluate_calculation_with(self, expression, members)
    }
    /// The values of a feature of an instance that is in the answer of
    /// [Batch::evaluate_calculation_with]. Each step takes the value at an
    /// index of the answer so far and a feature of it. The result is that of
    /// a feature chain in the text, so the defaults of the type count.
    pub fn evaluate_member(
        &self,
        expression: Handle,
        members: Members,
        steps: &[(usize, Handle)],
    ) -> Result<Evaluation> {
        sysml_evaluation::evaluate_member(self, expression, members, steps)
    }
    /// What leaves the answer of [Batch::evaluate_calculation_with] open, if it is.
    pub fn open_reason(&self, expression: Handle, members: Members) -> Result<Option<OpenReason>> {
        sysml_evaluation::open_reason(self, expression, members)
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
        &self,
        expression: Handle,
    ) -> std::result::Result<ReferenceQuantity, QuantityError> {
        sysml_evaluation::evaluate_quantity(self, expression)
    }
    /// Return the scalar magnitude expressed in a model-declared measurement
    /// unit. The quantity must be free and convert to the same reference
    /// units as the requested unit. A point requires a scale with an origin.
    pub fn evaluate_quantity_in(
        &self,
        expression: Handle,
        unit: Handle,
    ) -> std::result::Result<f64, QuantityError> {
        sysml_evaluation::evaluate_quantity_in(self, expression, unit)
    }
    /// Reduce one source bracket expression with linear multiplicative
    /// conversions and numeric powers. An unresolved, non-linear, ambiguous
    /// or unsupported conversion has no projection.
    pub fn quantity_in_reference_unit(
        &self,
        expression: Handle,
    ) -> Result<Option<ReferenceQuantity>> {
        sysml_evaluation::quantity_in_reference_unit(self, expression)
    }
}
