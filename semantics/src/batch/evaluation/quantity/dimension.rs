//! Scalar quantity evidence comes from the mounted systems of quantities.
//! Dimension factors name base quantities by identity. A dimension alone
//! cannot distinguish two declared scalar kinds or a point from a difference.
use super::formula::QuantityIssue;
use super::{Answer, Batch, Budget, Error, Field, Handle, Kind, Literal, Stop, UnitPower};
use std::collections::{BTreeMap, HashSet};

/// A base quantity, or a unit of a model that does not say what it measures.
/// Such a unit agrees with itself. Whether it agrees with others is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Base {
    Quantity(Handle),
    Unit(Handle),
}

#[derive(Default, Debug, Clone, PartialEq)]
pub(in crate::batch::evaluation) struct Dimension(BTreeMap<Base, UnitPower>);

impl Dimension {
    fn add(&mut self, base: Base, power: UnitPower) -> Answer<()> {
        let exponent = self.0.entry(base).or_insert(UnitPower::ZERO);
        *exponent = exponent.add(power)?;
        if *exponent == UnitPower::ZERO {
            self.0.remove(&base);
        }
        Ok(())
    }

    pub(super) fn agree(&self, other: &Self) -> std::result::Result<(), QuantityIssue> {
        let known = |base: &Base| matches!(base, Base::Quantity(_));
        if self == other {
            Ok(())
        } else if self.0.keys().chain(other.0.keys()).all(known) {
            Err(QuantityIssue::Dimension)
        } else {
            Err(QuantityIssue::UnknownDimension)
        }
    }

    pub(super) fn product(mut self, op: &str, other: Self) -> Answer<Self> {
        for (quantity, exponent) in other.0 {
            let power = if op == "/" {
                exponent.negate()?
            } else {
                exponent
            };
            self.add(quantity, power)?;
        }
        Ok(self)
    }

    pub(super) fn power(mut self, power: UnitPower) -> Answer<Self> {
        if power == UnitPower::ZERO {
            return Ok(Self::default());
        }
        for exponent in self.0.values_mut() {
            *exponent = exponent.multiply(power)?;
        }
        Ok(self)
    }
}

#[derive(Default, Debug, Clone)]
pub(in crate::batch::evaluation) struct Quantity {
    pub dimension: Option<Dimension>,
    pub kind: Option<Handle>,
    pub bound: Option<bool>,
    pub difference: Option<Handle>,
}

impl Quantity {
    pub(super) fn free(dimension: Dimension) -> Self {
        Self {
            dimension: Some(dimension),
            bound: Some(false),
            ..Self::default()
        }
    }

    pub(super) fn free_dimension(self) -> Answer<Dimension> {
        if self.bound != Some(false) {
            return Err(Stop::Unsupported);
        }
        self.dimension.ok_or(Stop::Unsupported)
    }
}

// Absence of one fact cannot erase other evidence on the same quantity.
pub(in crate::batch::evaluation) fn evidence<T>(fact: Answer<T>) -> crate::Result<Option<T>> {
    match fact {
        Ok(value) => Ok(Some(value)),
        Err(
            Stop::Error(
                Error::Pending
                | Error::Cycle
                | Error::Unsupported
                | Error::Limit
                | Error::Duplicate,
            )
            | Stop::NotEvaluable
            | Stop::Unresolved(_)
            | Stop::Unbounded
            | Stop::Quantity(_)
            | Stop::Unsupported,
        ) => Ok(None),
        Err(Stop::Error(e)) => Err(e),
    }
}

const QUANTITY_DIMENSION: &[&str] = &[
    "MeasurementReferences",
    "ScalarMeasurementReference",
    "quantityDimension",
];
const REFERENCE: &[&str] = &["Quantities", "TensorQuantityValue", "mRef"];
const SCALE_UNIT: &[&str] = &["MeasurementReferences", "MeasurementScale", "unit"];

impl Batch {
    fn quantity_property(&self, owner: Handle, path: &[&str]) -> Answer<Handle> {
        self.quantity_role(owner, path)?.ok_or(Stop::Unsupported)
    }

    fn scalar_property(&self, owner: Handle, path: &[&str]) -> Answer<Literal> {
        // An inherited role can supply its own value, for example the
        // isBound default of TensorMeasurementReference. An unresolved
        // redefinition never reaches this fallback.
        let field = match self.quantity_role(owner, path)? {
            Some(field) => field,
            None => self.standard_target(path)?.ok_or(Stop::Unsupported)?,
        };
        let expression = self.first_target(field, Kind::FeatureValue)?;
        let mut values = self.immediate(expression, &mut Budget(1 << 20))?;
        if values.len() != 1 {
            return Err(Stop::Unsupported);
        }
        Ok(values.remove(0))
    }

    fn quantity_bound(&self, owner: Handle, path: &[&str]) -> Answer<bool> {
        match self.scalar_property(owner, path)? {
            Literal::Boolean(bound) => Ok(bound),
            _ => Err(Stop::Unsupported),
        }
    }

    pub(super) fn quantity_referent(&self, expression: Handle) -> Answer<Handle> {
        if self.kind(expression)? != Kind::FeatureReferenceExpression {
            return Err(Stop::Unsupported);
        }
        self.feature_referent(expression)?
            .ok_or(Stop::Error(Error::Pending))
    }

    // A factor list identifies model declarations. Keep the references
    // instead of evaluating them as a sequence of measurement values.
    pub(super) fn factor_pair(&self, expression: Handle) -> Answer<Option<[Handle; 2]>> {
        if self.kind(expression)? == Kind::OperatorExpression
            && self.scalar_text(expression, Field::Operator) == Some(",")
        {
            return self.quantity_pair(expression).map(Some);
        }
        Ok(None)
    }

    // A reference identifies a factor directly. An inline body describes
    // a single factor only when its declared multiplicity establishes one.
    pub(super) fn factor_declaration(&self, item: Handle) -> Answer<Handle> {
        use crate::batch::evaluation::UnlimitedNatural::Natural;
        if self.kind(item)?.is_a(Kind::Expression) {
            return self.quantity_referent(item);
        }
        let range = self.multiplicity(item)?.ok_or(Stop::Unsupported)?;
        if self.kind(range)? != Kind::MultiplicityRange {
            return Err(Stop::Unsupported);
        }
        let (lo, hi) = self.multiplicity_bounds(range)?;
        let one = Some(Natural(1));
        if self.multiplicity_value_of(range, hi)? != one
            || lo.is_some() && self.multiplicity_value_of(range, lo)? != one
        {
            return Err(Stop::Unsupported);
        }
        Ok(item)
    }

    fn visit_factors(
        &self,
        expression: Handle,
        mut visit: impl FnMut(Handle) -> Answer<()>,
    ) -> Answer<()> {
        let mut factors = vec![expression];
        let mut terms = Budget(4096);
        while let Some(h) = factors.pop() {
            terms.spend(1)?;
            if let Some(pair) = self.factor_pair(h)? {
                factors.extend(pair);
                continue;
            }
            visit(h)?;
        }
        Ok(())
    }

    fn dimension_factors(&self, expression: Handle) -> Answer<Dimension> {
        let mut dimension = Dimension::default();
        self.visit_factors(expression, |h| {
            let factor = self.factor_declaration(h)?;
            let read =
                |name| self.scalar_property(factor, &["Quantities", "QuantityPowerFactor", name]);
            let Literal::Element(quantity) = read("quantity")? else {
                return Err(Stop::Unsupported);
            };
            let power = UnitPower::read(&read("exponent")?)?;
            dimension.add(Base::Quantity(quantity), power)
        })?;
        Ok(dimension)
    }

    // VerifyUnitPowerFactors compares the declared dimensions, independently
    // of whether the numeric conversion factors can be evaluated.
    #[doc(hidden)]
    pub fn unit_dimension_mismatch(&self, unit: Handle) -> crate::Result<bool> {
        let check = || -> Answer<bool> {
            let Some(factors) = self.derived_unit_factors(unit)? else {
                return Ok(false);
            };
            let required = self.measurement(unit)?.free_dimension()?;
            let mut actual = Dimension::default();
            let mut budget = Budget(1 << 20);
            self.visit_factors(factors, |h| {
                let (reference, exponent) = self.unit_factor(h, &mut budget)?;
                let quantity = self.unit_expression(reference, super::formula::DEPTH)?;
                let dimension = quantity.free_dimension()?.power(exponent)?;
                for (base, power) in dimension.0 {
                    actual.add(base, power)?;
                }
                Ok(())
            })?;
            Ok(actual.agree(&required) == Err(QuantityIssue::Dimension))
        };
        Ok(evidence(check())?.unwrap_or(false))
    }

    fn direct_dimension(&self, reference: Handle) -> Answer<Dimension> {
        let dimension = self.quantity_property(reference, QUANTITY_DIMENSION)?;
        let factors = self.quantity_property(
            dimension,
            &["Quantities", "QuantityDimension", "quantityPowerFactors"],
        )?;
        match self.first_target(factors, Kind::FeatureValue) {
            Ok(expr) => return self.dimension_factors(expr),
            Err(Error::Pending) => (),
            Err(e) => return Err(e.into()),
        }
        if self.multiplicity(factors)?.is_some() {
            return self.dimension_factors(factors);
        }
        // A unit can merge two declarations of the factors. Both bindings
        // must independently establish the same dimension.
        let mut common = None;
        for &id in self.children(factors)? {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::Redefinition) {
                let field = edge.target.ok_or(Stop::Unsupported)?;
                let value = self.first_target(field, Kind::FeatureValue)?;
                agree(&mut common, self.dimension_factors(value)?)?;
            }
        }
        common.ok_or(Stop::Unsupported)
    }

    // A usage without a multiplicity has that of the usages that it subsets.
    // With one it could be several units, and so it could over a path.
    fn has_no_number(&self, unit: Handle) -> Answer<bool> {
        let (mut todo, mut seen) = (vec![unit], HashSet::new());
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            let mut path = self.owned_relationships(h, Kind::FeatureChaining);
            if self.multiplicity(h)?.is_some() || path.next().is_some() {
                return Ok(false);
            }
            for edge in self.owned_relationships(h, Kind::Subsetting) {
                if !self.is_implied(edge)? {
                    todo.push(self.session.store.get(edge)?.target.ok_or(Error::Pending)?);
                }
            }
        }
        Ok(true)
    }

    // A unit that a package declares without a dimension has that of the units
    // it is reduced to. One that depends on no other stands for itself.
    fn own_dimension(&self, unit: Handle) -> Answer<Option<Dimension>> {
        if self.owning_type(unit)?.is_some()
            || !self.has_no_number(unit)?
            || !self.specializes(unit, self.measurement_type("MeasurementUnit")?)?
            || self.quantity_role(unit, QUANTITY_DIMENSION)?.is_some()
        {
            return Ok(None);
        }
        let product = self.unit_product(unit, &mut Budget(1 << 20), &Default::default())?;
        let mut dimension = Dimension::default();
        for (base, power) in product.units {
            if base == unit || self.quantity_role(base, QUANTITY_DIMENSION)?.is_none() {
                dimension.add(Base::Unit(base), power)?;
            } else {
                let stated = self.direct_dimension(base)?.power(power)?;
                dimension = dimension.product("*", stated)?;
            }
        }
        Ok(Some(dimension))
    }

    fn reference_dimension(&self, reference: Handle) -> Answer<Dimension> {
        if let Some(d) = evidence(self.direct_dimension(reference))? {
            return Ok(d);
        }
        let one = ["MeasurementReferences", "DimensionOneUnit"];
        if self.specializes_standard(reference, &one)? {
            return Ok(Dimension::default());
        }
        if let Some(own) = self.own_dimension(reference)? {
            return Ok(own);
        }
        let unit = self.quantity_property(reference, SCALE_UNIT)?;
        let target = match self.first_target(unit, Kind::FeatureValue) {
            Ok(expr) => self.quantity_referent(expr)?,
            Err(Error::Pending) => unit,
            Err(e) => return Err(e.into()),
        };
        // The unit of a scale can be of dimension one, but is no scale itself.
        if self.specializes(target, self.measurement_type("MeasurementScale")?)? {
            return Err(Stop::Unsupported);
        }
        self.reference_dimension(target)
    }

    pub(super) fn measurement(&self, reference: Handle) -> Answer<Quantity> {
        if !self.specializes(
            reference,
            self.measurement_type("ScalarMeasurementReference")?,
        )? {
            return Err(Stop::Unsupported);
        }
        let bound = self.quantity_bound(
            reference,
            &[
                "MeasurementReferences",
                "TensorMeasurementReference",
                "isBound",
            ],
        );
        Ok(Quantity {
            dimension: evidence(self.reference_dimension(reference))?,
            bound: evidence(bound)?,
            ..Quantity::default()
        })
    }

    fn scalar_kind(&self, feature: Handle, scalar: Handle) -> Answer<Option<Handle>> {
        let mut todo = self.complete_types(feature)?;
        let mut seen = HashSet::new();
        let mut kind = None;
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            let generals = self.session.inheritance_generals(h)?;
            if self.kind(h)? == Kind::AttributeDefinition && generals.contains(&scalar) {
                agree(&mut kind, h)?;
            }
            todo.extend(generals);
        }
        Ok(kind)
    }

    // A scale can name the concrete unit type of its differences. Require
    // both a single base quantity and an exact match to that unit type.
    fn difference_kind(
        &self,
        reference: Handle,
        dimension: &Dimension,
        scalar: Handle,
    ) -> Answer<Handle> {
        let mut powers = dimension.0.iter();
        let Some((&Base::Quantity(base), UnitPower::Integer(1))) = powers.next() else {
            return Err(Stop::Unsupported);
        };
        if powers.next().is_some() || !self.kind(base)?.is_a(Kind::Feature) {
            return Err(Stop::Unsupported);
        }
        let scale_unit = self.quantity_property(reference, SCALE_UNIT)?;
        let base_unit = self.quantity_property(base, REFERENCE)?;
        let units = self.complete_types(scale_unit)?;
        let [unit] = units.as_slice() else {
            return Err(Stop::Unsupported);
        };
        if self.boolean(*unit, Field::IsAbstract)? || self.complete_types(base_unit)? != units {
            return Err(Stop::Unsupported);
        }
        self.scalar_kind(base, scalar)?.ok_or(Stop::Unsupported)
    }

    pub(in crate::batch::evaluation) fn scalar_quantity(
        &self,
        feature: Handle,
    ) -> Answer<Quantity> {
        self.scalar_quantity_with(feature, |reference| self.measurement(reference))
    }

    // The caller can already know the measurement of a reference.
    pub(super) fn scalar_quantity_with(
        &self,
        feature: Handle,
        measure: impl FnOnce(Handle) -> Answer<Quantity>,
    ) -> Answer<Quantity> {
        let scalar = self
            .standard_target(&["Quantities", "ScalarQuantityValue"])?
            .ok_or(Stop::Unsupported)?;
        if !self.specializes(feature, scalar)? {
            return Err(Stop::Unsupported);
        }
        let kind = evidence(self.scalar_kind(feature, scalar))?.flatten();
        let mut q = if let Some(reference) = evidence(self.quantity_property(feature, REFERENCE))? {
            let mut q = measure(reference)?;
            if let Some(dimension) = q.dimension.as_ref() {
                if q.bound == Some(true) {
                    q.difference = evidence(self.difference_kind(reference, dimension, scalar))?;
                }
            }
            q
        } else {
            Quantity::default()
        };
        q.kind = kind;
        let bound = self.quantity_bound(feature, &["Quantities", "TensorQuantityValue", "isBound"]);
        q.bound = evidence(bound)?.or(q.bound);
        Ok(q)
    }
}

pub(super) fn agree<T: PartialEq>(common: &mut Option<T>, value: T) -> Answer<()> {
    if common.as_ref().is_some_and(|prior| *prior != value) {
        return Err(Stop::Unsupported);
    }
    *common = Some(value);
    Ok(())
}
