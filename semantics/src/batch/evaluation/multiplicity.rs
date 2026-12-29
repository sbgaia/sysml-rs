//! Evaluate range bounds without confusing a missing bound expression with
//! a default value, a rejected expression or an unavailable answer.
use super::{Batch, Error, Evaluation, Handle, Kind, Literal, Result};
use crate::batch::LinkProperty;
use std::collections::HashSet;

/// A nonnegative multiplicity or the unbounded value denoted by *.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnlimitedNatural {
    Natural(u128),
    Infinity,
}

/// The bounds of a range as far as they are known.
#[derive(Clone, Copy, PartialEq)]
pub struct Bounds {
    pub lower: Option<UnlimitedNatural>,
    pub upper: Option<UnlimitedNatural>,
}

impl Batch {
    /// The first owned multiplicity, if declared directly on this type.
    pub fn multiplicity(&self, owner: Handle) -> Result<Option<Handle>> {
        self.session.store.narrow(owner, Kind::Type)?;
        for &m in self.children(owner)? {
            let edge = self.session.store.get(m)?;
            if edge.kind.is_a(Kind::OwningMembership) {
                if let Some(t) = edge.target {
                    if self.kind(t)?.is_a(Kind::Multiplicity) {
                        return Ok(Some(t));
                    }
                } else {
                    return Err(Error::Pending);
                }
            }
        }
        Ok(None)
    }

    /// Collect nearest multiplicities on each specialization branch in
    /// depth-first order. An owned multiplicity ends that branch.
    pub fn multiplicities(&self, owner: Handle) -> Result<Vec<Handle>> {
        if !self.is_bound() {
            return Err(Error::Dirty);
        }
        let mut result = Vec::new();
        let mut todo = vec![owner];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            if let Some(m) = self.multiplicity(h)? {
                result.push(m);
            } else {
                todo.extend(self.supertypes(h, false)?.into_iter().rev());
            }
        }
        Ok(result)
    }

    /// The first two owned expressions, in membership order.
    pub fn multiplicity_bound_expressions(&self, range: Handle) -> Result<Vec<Handle>> {
        self.session.store.narrow(range, Kind::MultiplicityRange)?;
        let members = self.links(range, LinkProperty::OwnedMember(Kind::OwningMembership))?;
        Ok(self.first_bounds(&members))
    }

    #[doc(hidden)]
    pub fn first_bounds(&self, members: &[Handle]) -> Vec<Handle> {
        members
            .iter()
            .copied()
            .filter(|t| {
                self.session.store.nodes()[t.slot()]
                    .kind
                    .is_a(Kind::Expression)
            })
            .take(2)
            .collect()
    }

    /// The lower and upper expressions. A single expression is the upper.
    pub fn multiplicity_bounds(&self, range: Handle) -> Result<(Option<Handle>, Option<Handle>)> {
        let expressions = self.multiplicity_bound_expressions(range)?;
        Ok(match expressions.as_slice() {
            [lower, upper] => (Some(*lower), Some(*upper)),
            [upper] => (None, Some(*upper)),
            _ => (None, None),
        })
    }

    // An ordinary multiplicity can take its range from a subsetted multiplicity.
    // Prefer the declared subsetting over a redefinition of an inherited range.
    #[doc(hidden)]
    pub fn declared_range(&self, owner: Handle) -> Result<Option<Handle>> {
        let Some(mut current) = self.multiplicity(owner)? else {
            return Ok(None);
        };
        let mut seen = HashSet::new();
        while self.kind(current)? != Kind::MultiplicityRange {
            if !seen.insert(current) {
                return Ok(None);
            }
            let subsetting = self
                .related_children(current, false)
                .map(|r| &self.session.store.nodes()[r.slot()])
                .filter(|r| r.kind.is_a(Kind::Subsetting) && r.source == Some(current))
                .min_by_key(|r| r.kind.is_a(Kind::Redefinition));
            let Some(subsetting) = subsetting else {
                return Ok(None);
            };
            let next = subsetting.target.ok_or(Error::Pending)?;
            if !self.kind(next)?.is_a(Kind::Multiplicity) {
                return Ok(None);
            }
            current = next;
        }
        Ok(Some(current))
    }

    /// The bounds of this range, with the values that `value` finds for them.
    #[doc(hidden)]
    pub fn range_bounds<E: From<Error>>(
        &self,
        range: Handle,
        mut value: impl FnMut(Option<Handle>) -> std::result::Result<Option<UnlimitedNatural>, E>,
    ) -> std::result::Result<Bounds, E> {
        use UnlimitedNatural::*;
        let (lo, hi) = self.multiplicity_bounds(range)?;
        let upper = value(hi)?;
        // A lone star means zero or more. An unavailable written lower bound
        // stays unknown even when the upper bound can be evaluated.
        let lower = match lo {
            Some(_) => value(lo)?,
            None if upper == Some(Infinity) => Some(Natural(0)),
            None => upper,
        };
        Ok(Bounds { lower, upper })
    }

    /// Evaluate an expression in the context of this range. A missing or
    /// ineligible expression and a non-natural result have no bound value.
    pub fn multiplicity_value_of(
        &self,
        range: Handle,
        expression: Option<Handle>,
    ) -> Result<Option<UnlimitedNatural>> {
        use UnlimitedNatural::*;
        self.session.store.narrow(range, Kind::MultiplicityRange)?;
        if !self.bound {
            return Err(Error::Dirty);
        }
        let Some(bound) = expression else {
            return Ok(None);
        };
        match self.session.store.narrow(bound, Kind::Expression)?.kind {
            Kind::LiteralInfinity => return Ok(Some(Infinity)),
            Kind::LiteralInteger => {
                let digits = self.literal_integer_text(bound)?;
                if digits.starts_with('-') {
                    return Ok(None);
                }
                return digits
                    .parse()
                    .map(Natural)
                    .map(Some)
                    .map_err(|_| Error::Limit);
            }
            _ if !self.is_model_level_evaluable(bound)? => return Ok(None),
            _ => (),
        }
        match self.evaluate(bound, self.structural_owner(range))? {
            Evaluation::Values(v) => Ok(match v.as_slice() {
                [Literal::Integer(n)] if *n >= 0 => Some(Natural(*n as u128)),
                [Literal::BigInteger(n)] if n.sign() != num_bigint::Sign::Minus => Some(Natural(
                    u128::try_from(n.as_ref()).map_err(|_| Error::Limit)?,
                )),
                [Literal::Infinity] => Some(Infinity),
                _ => None,
            }),
            Evaluation::NotEvaluable => Ok(None),
            Evaluation::Unresolved(_) => Err(Error::Pending),
            Evaluation::Unbounded => Err(Error::Cycle),
            Evaluation::Unsupported | Evaluation::TooClose => Err(Error::Unsupported),
        }
    }

    /// Check a range against the specified bounds, applying the lower default
    /// only when reading values. The stored expressions remain unchanged.
    pub fn range_has_bounds(
        &self,
        range: Handle,
        lower: u128,
        upper: UnlimitedNatural,
    ) -> Result<bool> {
        let (lo, hi) = self.multiplicity_bounds(range)?;
        if self.multiplicity_value_of(range, hi)? != Some(upper) {
            return Ok(false);
        }
        let given = self.multiplicity_value_of(range, lo)?;
        let default = if upper == UnlimitedNatural::Infinity {
            UnlimitedNatural::Natural(0)
        } else {
            upper
        };
        Ok(given.unwrap_or(default) == UnlimitedNatural::Natural(lower))
    }

    /// Check the given multiplicity range or, for a plain multiplicity, any
    /// inherited range. A match decides the query despite pending siblings.
    pub fn multiplicity_has_bounds(
        &self,
        multiplicity: Handle,
        lower: u128,
        upper: UnlimitedNatural,
    ) -> Result<bool> {
        let kind = self
            .session
            .store
            .narrow(multiplicity, Kind::Multiplicity)?
            .kind;
        if !self.bound {
            return Err(Error::Dirty);
        }
        if kind == Kind::MultiplicityRange {
            return self.range_has_bounds(multiplicity, lower, upper);
        }
        let mut pending = false;
        let mut todo = vec![multiplicity];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            if self.kind(h)? == Kind::MultiplicityRange {
                match self.range_has_bounds(h, lower, upper) {
                    Ok(true) => return Ok(true),
                    Ok(false) => (),
                    Err(Error::Pending | Error::Cycle | Error::Limit | Error::Unsupported) => {
                        pending = true
                    }
                    Err(error) => return Err(error),
                }
            }
            todo.extend(self.session.inheritance_generals(h)?);
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }
}
