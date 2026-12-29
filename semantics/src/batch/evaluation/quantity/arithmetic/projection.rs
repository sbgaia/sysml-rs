//! Project a measured reading to reference units and convert a free
//! quantity to a requested measurement unit.
use super::super::{dimension::Dimension, Reduced};
use super::{
    arithmetic, evidence, operators, ratios, rounded, same_units, Batch, Budget, Error, Handle,
    Kind, Literal, Magnitude, Numeric, Quantity, QuantityError, QuantityIssue, Reading, UnitPower,
    DEPTH,
};
use crate::batch::evaluation::integers;

impl Batch {
    pub(in crate::batch::evaluation::quantity) fn require_measurement_unit(
        &self,
        unit: Handle,
    ) -> Numeric<()> {
        let kind = self.kind(unit)?;
        if !self.bound {
            return Err(Error::Pending.into());
        }
        if !kind.is_a(Kind::Feature) || kind.is_a(Kind::Expression) {
            return Err(QuantityError::ExpectedUnit);
        }
        // An unresolved typing cannot disprove membership in MeasurementUnit.
        self.complete_types(unit)?;
        if !self.specializes(unit, self.measurement_type("MeasurementUnit")?)? {
            return Err(QuantityError::ExpectedUnit);
        }
        Ok(())
    }

    pub(super) fn convert_number(&self, value: &Magnitude, unit: Handle) -> Numeric<Literal> {
        let measure = value.measure.as_ref().ok_or(Error::WrongKind)?;
        let target = self.measurement(unit)?;
        measure.compare(&target)?;
        if measure.bound == Some(true) {
            return Err(QuantityIssue::Role.into());
        }
        self.number_in(value, unit, &Default::default())
    }

    // How many of the unit a quantity is.
    pub(super) fn number_in(
        &self,
        value: &Magnitude,
        unit: Handle,
        bindings: &super::UnitBindings,
    ) -> Numeric<Literal> {
        if let Some(raw) = value.reading.as_ref().filter(|r| r.linear) {
            if self.kind(raw.reference)? == Kind::FeatureReferenceExpression
                && self.quantity_referent(raw.reference)? == unit
            {
                return Ok(raw.number.clone());
            }
        }
        let mut budget = Budget(1 << 20);
        let scale = self.reduce_bound_number(Literal::Integer(1), unit, &mut budget, bindings)?;
        if !same_units(&value.units, &scale.units) {
            return Err(QuantityError::NoConversion);
        }
        let number = arithmetic("/", &value.number, &scale.number, &mut budget)?;
        // An integer reading tells the caller when binary64 cannot hold it.
        let integer = value.reading().is_some_and(|raw| {
            value.is_linear() && matches!(raw, Literal::Integer(_) | Literal::BigInteger(_))
        });
        let whole = integers::whole(&number).filter(|_| integer);
        Ok(whole.unwrap_or(number))
    }

    pub(in crate::batch::evaluation) fn measured_number(
        &self,
        number: Literal,
        unit: Handle,
        bindings: std::sync::Arc<super::UnitBindings>,
    ) -> Numeric<Magnitude> {
        let measure = self.bound_unit_expression(unit, DEPTH, &bindings)?;
        let (projection, linear, cycle) = match measure.bound {
            Some(true) => (self.placed_quantity(number.clone(), unit)?, false, None),
            Some(false) if !bindings.factors.is_empty() || !bindings.powers.is_empty() => (
                self.reduce_bound_number(number.clone(), unit, &mut Budget(1 << 20), &bindings)?,
                true,
                None,
            ),
            Some(false) => self.ratio_quantity(number.clone(), unit)?,
            None => return Err(QuantityIssue::UnknownRole.into()),
        };
        self.check_projection(unit, &measure, &projection.units)?;
        Ok(Magnitude {
            number: projection.number,
            reading: Some(Reading {
                number,
                reference: unit,
                bindings,
                linear,
                cycle: cycle.map(Box::new),
            }),
            measure: Some(measure),
            units: projection.units,
        })
    }

    /// One of the unit that a quantity was written with. None if it was
    /// computed.
    pub(in crate::batch::evaluation) fn unit_of(
        &self,
        quantity: &Magnitude,
    ) -> Numeric<Option<Magnitude>> {
        let unit = |raw: &Reading| {
            self.measured_number(Literal::Integer(1), raw.reference, raw.bindings.clone())
        };
        quantity.reading.as_ref().map(unit).transpose()
    }

    fn check_projection(
        &self,
        unit: Handle,
        measure: &Quantity,
        units: &[(Handle, UnitPower)],
    ) -> Numeric<()> {
        let declared = measure
            .dimension
            .as_ref()
            .ok_or(QuantityIssue::UnknownDimension)?;
        // An unchanged simple unit has already supplied the declared
        // dimension. A conversion or product needs an independent check.
        if let [(reference, UnitPower::Integer(1))] = units {
            if measure.bound == Some(false)
                && self.kind(unit)? == Kind::FeatureReferenceExpression
                && self.quantity_referent(unit)? == *reference
            {
                return Ok(());
            }
        }
        let mut dimension = Dimension::default();
        for &(reference, exponent) in units {
            let factor = self
                .measurement(reference)?
                .free_dimension()?
                .power(exponent)?;
            dimension = dimension.product("*", factor)?;
        }
        Ok(dimension.agree(declared)?)
    }

    // A cyclic scale gives its period in the scale's unit. A logarithmic
    // scale gives a reference quantity that may use a different unit.
    fn ratio_quantity(
        &self,
        mut value: Literal,
        reference: Handle,
    ) -> Numeric<(Reduced, bool, Option<Literal>)> {
        let mut budget = Budget(1 << 20);
        let mut cycle = None;
        let mut unit = reference;
        if self.kind(reference)? == Kind::FeatureReferenceExpression {
            let scale = self.quantity_referent(reference)?;
            let uses = |name| self.specializes_standard(scale, &["MeasurementReferences", name]);
            if uses("MeasurementScale")? {
                unit = self.measurement_binding(scale, "MeasurementScale", "unit")?;
                value = match (uses("CyclicRatioScale")?, uses("LogarithmicScale")?) {
                    (true, false) => {
                        let modulus =
                            self.measurement_binding(scale, "CyclicRatioScale", "modulus")?;
                        let period = self.quantity_number(modulus, &mut budget)?;
                        let zero = Literal::Integer(0);
                        if !operators::binary_less(&zero, &period) {
                            return Err(QuantityError::Arithmetic);
                        }
                        let whole = self.reduce_number(period.clone(), unit, &mut budget)?;
                        cycle = Some(whole.number);
                        let rest = arithmetic("%", &value, &period, &mut budget)?;
                        let order = operators::compare(&rest, &zero);
                        if order.ok_or(QuantityError::Close)?.is_lt() {
                            arithmetic("+", &rest, &period, &mut budget)?
                        } else {
                            rest
                        }
                    }
                    (false, true) => {
                        let result = self.logarithmic_quantity(scale, unit, &value, &mut budget)?;
                        return Ok((result, false, None));
                    }
                    _ => return Err(QuantityError::NoConversion),
                };
            }
        }
        Ok((
            self.reduce_number(value, unit, &mut budget)?,
            unit == reference,
            cycle,
        ))
    }

    // Invert v = factor * log_base((x / reference)^exponent) for a positive
    // ratio. Compute in reference units so a change of prefix cancels out.
    fn logarithmic_quantity(
        &self,
        scale: Handle,
        unit: Handle,
        value: &Literal,
        budget: &mut Budget,
    ) -> Numeric<Reduced> {
        let (mut result, base, divisor) = self.logarithm(scale, unit, budget)?;
        // Exact where the ratio is a whole power of the base.
        let power = rounded("/", value, &divisor, budget)?;
        let ratio = rounded("^", &base, &power, budget)?;
        result.number = rounded("*", &result.number, &ratio, budget)?;
        Ok(result)
    }

    /// The reading of a quantity on a logarithmic scale.
    pub(super) fn logarithmic_reading(
        &self,
        scale: Handle,
        number: &Literal,
        budget: &mut Budget,
    ) -> Numeric<Literal> {
        if !self.specializes(scale, self.measurement_type("LogarithmicScale")?)? {
            return Err(Error::Unsupported.into());
        }
        let unit = self.measurement_binding(scale, "MeasurementScale", "unit")?;
        let (reference, base, divisor) = self.logarithm(scale, unit, budget)?;
        let ratio = rounded("/", number, &reference.number, budget)?;
        if !operators::binary_less(&Literal::Integer(0), &ratio) {
            return Err(QuantityError::Arithmetic);
        }
        let [top, bottom] = [&ratio, &base].map(|n| ratios::function("ln", f64::ln, n));
        let mut power = rounded("/", &top?, &bottom?, budget)?;
        if let Some(whole) = ratios::whole("round", &power) {
            if operators::equal(&rounded("^", &base, &whole, budget)?, &ratio) {
                power = whole;
            }
        }
        rounded("*", &divisor, &power, budget)
    }

    // The reference quantity, the base, and the factor times the exponent.
    fn logarithm(
        &self,
        scale: Handle,
        unit: Handle,
        budget: &mut Budget,
    ) -> Numeric<(Reduced, Literal, Literal)> {
        let binding = |name| self.measurement_binding(scale, "LogarithmicScale", name);
        let mut reference = binding("referenceQuantity")?;
        if self.kind(reference)? == Kind::FeatureReferenceExpression {
            reference = self.bound_quantity_value(self.quantity_referent(reference)?)?;
        }
        let [magnitude, source] = self
            .bracket_operands(reference)?
            .ok_or(QuantityError::NoConversion)?;
        let number = self.quantity_number(magnitude, budget)?;
        let result = self.reduce_number(number, source, budget)?;
        let source_unit = self.quantity_referent(source)?;
        let scale_unit = self.quantity_referent(unit)?;
        if source_unit != scale_unit {
            let scale = self.reduce_number(Literal::Integer(1), unit, budget)?;
            if !same_units(&result.units, &scale.units)
                || self.measurement(source_unit)?.free_dimension()?
                    != self.measurement(scale_unit)?.free_dimension()?
            {
                return Err(QuantityError::NoConversion);
            }
        }
        let mut number = |name| self.quantity_number(binding(name)?, budget);
        let [base, factor, exponent] = [
            number("logarithmBase")?,
            number("factor")?,
            number("exponent")?,
        ];
        let divisor = rounded("*", &factor, &exponent, budget)?;
        let is = |n, limit| operators::equal(n, &Literal::Integer(limit));
        let positive = |n| operators::binary_less(&Literal::Integer(0), n);
        if !positive(&result.number) || !positive(&base) || is(&base, 1) || is(&divisor, 0) {
            return Err(QuantityError::Arithmetic);
        }
        Ok((result, base, divisor))
    }

    fn placed_quantity(&self, number: Literal, reference: Handle) -> Numeric<Reduced> {
        let scale = self.quantity_referent(reference)?;
        let (unit, origin) =
            evidence(self.interval_placement(scale))?.ok_or(QuantityError::AbsoluteScale)?;
        let mut distance = self.reduce_number(number, unit, &mut Budget(1 << 20))?;
        let offset = self.reduce_quantity(origin)?;
        if !same_units(&distance.units, &offset.units) {
            return Err(QuantityError::NoConversion);
        }
        distance.number = arithmetic("+", &distance.number, &offset.number, &mut Budget(1 << 20))?;
        Ok(distance)
    }
}
