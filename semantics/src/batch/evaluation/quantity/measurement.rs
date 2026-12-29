//! Resolve model roles by declaration and redefinition, never by the spelling
//! of the user's unit, prefix or conversion.
use super::{operators, Answer, Batch, Budget, Handle, Kind, Literal, Stop, UnitPower};

const UNIT_FACTORS: &[&str] = &[
    "MeasurementReferences",
    "MeasurementUnit",
    "unitPowerFactors",
];

impl Batch {
    pub(super) fn measurement_type(&self, name: &str) -> Answer<Handle> {
        let t = self
            .standard_target(&["MeasurementReferences", name])?
            .ok_or(Stop::Unsupported)?;
        if !self.kind(t)?.is_a(Kind::Type) {
            return Err(Stop::Unsupported);
        }
        Ok(t)
    }

    // Only the effective declaration can provide the conversion. An
    // unresolved or ambiguous override cannot turn a unit into a base unit.
    pub(super) fn quantity_role(&self, context: Handle, path: &[&str]) -> Answer<Option<Handle>> {
        let role = self.standard_target(path)?.ok_or(Stop::Unsupported)?;
        if !self.kind(role)?.is_a(Kind::Feature) {
            return Err(Stop::Unsupported);
        }
        let field = self
            .effective_feature(context, role)?
            .ok_or(Stop::Unsupported)?;
        Ok((field != role).then_some(field))
    }

    pub(super) fn measurement_binding(
        &self,
        context: Handle,
        owner: &str,
        name: &str,
    ) -> Answer<Handle> {
        let field = self
            .quantity_role(context, &["MeasurementReferences", owner, name])?
            .ok_or(Stop::Unsupported)?;
        self.first_target(field, Kind::FeatureValue)
            .map_err(Into::into)
    }

    // A one-dimensional placement supplies an offset in the source frame.
    // Require a direct unit, an unrotated frame and an origin expressed in
    // the declared source. A quantity mapping alone is not a placement.
    pub(super) fn interval_placement(&self, scale: Handle) -> Answer<(Handle, Handle)> {
        if !self.specializes(scale, self.measurement_type("IntervalScale")?)? {
            return Err(Stop::Unsupported);
        }
        let transformation = &["MeasurementReferences", "CoordinateFrame", "transformation"];
        let placement = self
            .quantity_role(scale, transformation)?
            .ok_or(Stop::Unsupported)?;
        if !self.specializes(
            placement,
            self.measurement_type("CoordinateFramePlacement")?,
        )? || self
            .quantity_role(
                placement,
                &[
                    "MeasurementReferences",
                    "CoordinateFramePlacement",
                    "basisDirections",
                ],
            )?
            .is_some()
        {
            return Err(Stop::Unsupported);
        }
        // The standard transformation sets target to its own frame.
        // An overriding target can designate a different coordinate system.
        if let Some(target) = self.quantity_role(
            placement,
            &[
                "MeasurementReferences",
                "CoordinateTransformation",
                "target",
            ],
        )? {
            if self.owning_type(target)? != self.standard_target(transformation)? {
                return Err(Stop::Unsupported);
            }
        }
        let unit = self.measurement_binding(scale, "MeasurementScale", "unit")?;
        let source = self.measurement_binding(placement, "CoordinateTransformation", "source")?;
        let origin = self.measurement_binding(placement, "CoordinateFramePlacement", "origin")?;
        let origin = if self.kind(origin)? == Kind::FeatureReferenceExpression {
            self.bound_quantity_value(self.quantity_referent(origin)?)?
        } else {
            origin
        };
        let [_, reference] = self.bracket_operands(origin)?.ok_or(Stop::Unsupported)?;
        let source = self.quantity_referent(source)?;
        let interval = self.quantity_referent(unit)?;
        if self.quantity_referent(reference)? != source
            || self.measurement(interval)?.free_dimension()?
                != self.measurement(source)?.free_dimension()?
        {
            return Err(Stop::Unsupported);
        }
        Ok((unit, origin))
    }

    #[doc(hidden)]
    pub fn unit_factors_role(&self) -> crate::Result<Option<Handle>> {
        self.standard_target(UNIT_FACTORS)
    }

    // A SimpleUnit names itself as its only factor. Only a DerivedUnit
    // can declare dependencies through a list of UnitPowerFactors.
    pub(super) fn derived_unit_factors(&self, unit: Handle) -> Answer<Option<Handle>> {
        if !self.specializes_standard(unit, &["MeasurementReferences", "DerivedUnit"])? {
            return Ok(None);
        }
        let Some(field) = self.quantity_role(unit, UNIT_FACTORS)? else {
            return Ok(None);
        };
        if self.owned_feature_value(field)?.is_some() {
            self.bound_quantity_value(field).map(Some)
        } else {
            Ok(Some(field))
        }
    }

    pub(super) fn unit_factor(
        &self,
        expression: Handle,
        budget: &mut Budget,
    ) -> Answer<(Handle, UnitPower)> {
        let factor = self.factor_declaration(expression)?;
        if !self.specializes(factor, self.measurement_type("UnitPowerFactor")?)? {
            return Err(Stop::Unsupported);
        }
        let unit = self.measurement_binding(factor, "UnitPowerFactor", "unit")?;
        let power = self.measurement_binding(factor, "UnitPowerFactor", "exponent")?;
        let power = self.quantity_number(power, budget)?;
        Ok((unit, UnitPower::read(&power)?))
    }

    // Return the linked reference-unit expression and scalar factor.
    // Prefix conversions obtain the scalar from the prefix declaration.
    pub(super) fn unit_conversion(
        &self,
        unit: Handle,
        budget: &mut Budget,
    ) -> Answer<Option<(Handle, Literal)>> {
        let Some(conversion) = self.quantity_role(
            unit,
            &["MeasurementReferences", "MeasurementUnit", "unitConversion"],
        )?
        else {
            return Ok(None);
        };
        if !self.specializes(conversion, self.measurement_type("UnitConversion")?)? {
            return Err(Stop::Unsupported);
        }
        let reference = self.measurement_binding(conversion, "UnitConversion", "referenceUnit")?;
        let factor =
            if self.specializes(conversion, self.measurement_type("ConversionByPrefix")?)? {
                let expr = self.measurement_binding(conversion, "ConversionByPrefix", "prefix")?;
                if self.kind(expr)? != Kind::FeatureReferenceExpression {
                    return Err(Stop::Unsupported);
                }
                let prefix = self.feature_referent(expr)?.ok_or(Stop::Unsupported)?;
                let expr = self.measurement_binding(prefix, "UnitPrefix", "conversionFactor")?;
                let factor = self.quantity_number(expr, budget)?;
                // Decimal and binary prefixes are positive multiples.
                if !operators::binary_less(&Literal::Integer(0), &factor) {
                    return Err(Stop::Unsupported);
                }
                factor
            } else {
                let expr =
                    self.measurement_binding(conversion, "UnitConversion", "conversionFactor")?;
                self.quantity_number(expr, budget)?
            };
        Ok(Some((reference, factor)))
    }
}
