//! A control crossing checks its own range. An end can also inherit a range.
use super::{known, Batch, Checks, Code, Error, Field, Handle, Kind, Result, Severity};
use sysml_semantics::batch::evaluation::UnlimitedNatural;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Bounds {
    pub(super) lower: Option<UnlimitedNatural>,
    pub(super) upper: Option<UnlimitedNatural>,
}

impl Bounds {
    // None while the known bounds leave the answer open.
    pub(super) fn exactly(self, lower: u128) -> Option<bool> {
        let one = UnlimitedNatural::Natural(1);
        match (self.lower, self.upper) {
            (Some(v), _) if v != UnlimitedNatural::Natural(lower) => Some(false),
            (_, Some(v)) if v != one => Some(false),
            (Some(_), Some(_)) => Some(true),
            _ => None,
        }
    }
}

// The number that all inherited ranges leave, if it is one above 1.
fn common_number(b: &Batch, feature: Handle) -> Result<Option<u128>> {
    use UnlimitedNatural::Natural;
    let (mut low, mut high) = (0, u128::MAX);
    for range in b.multiplicities(feature)? {
        if b.kind(range)? != Kind::MultiplicityRange {
            return Ok(None);
        }
        let own = bounds(b, range)?;
        let (Some(Natural(lower)), Some(upper)) = (own.lower, own.upper) else {
            return Ok(None);
        };
        low = low.max(lower);
        if let Natural(upper) = upper {
            high = high.min(upper);
        }
    }
    Ok((low == high && low > 1).then_some(low))
}

pub(super) fn bounds(b: &Batch, range: Handle) -> Result<Bounds> {
    let result = b.range_bounds(range, |bound| match b.multiplicity_value_of(range, bound) {
        Err(open!()) => Ok(None),
        result => result,
    })?;
    Ok(Bounds {
        lower: result.lower,
        upper: result.upper,
    })
}

pub(super) fn range_matches(b: &Batch, mult: Handle, lower: i128) -> Result<bool> {
    let lower = lower.try_into().map_err(|_| Error::WrongKind)?;
    bounds(b, mult)?.exactly(lower).ok_or(Error::Pending)
}

impl Checks<'_> {
    // These supplemental warnings compare declared ranges on explicit edges.
    // Association end lower bounds are covered by the end multiplicity check.
    pub(super) fn subsetting_bounds(
        &mut self,
        edge: Handle,
        source: Handle,
        target: Option<Handle>,
        redefinition: bool,
    ) -> Result<()> {
        let b = self.batch;
        let end = b.is_end(source)?;
        let range = |feature| match b.declared_range(feature) {
            Ok(range) => Ok(range.map(Some)),
            Err(open!()) => Ok(Some(None)),
            Err(error) => Err(error),
        };
        // The range is None in both while a name leaves it open.
        let general = match target {
            Some(target) if end != b.is_end(target)? => return Ok(()),
            Some(target) => range(target)?,
            None => Some(None),
        };
        let (Some(specific), Some(general)) = (range(source)?, general) else {
            return Ok(());
        };
        if specific.is_some() && specific == general {
            return Ok(());
        }
        let bounds = |range: Option<Handle>| range.map_or(Ok(Bounds::UNKNOWN), |r| bounds(b, r));
        let (specific, general) = (bounds(specific)?, bounds(general)?);
        if redefinition && !end {
            self.at_most(
                edge,
                Code::RedefinitionMultiplicityConformance,
                general.lower,
                specific.lower,
                "The redefinition allows fewer values than its general feature requires.",
            )?;
        }
        self.at_most(
            edge,
            Code::SubsettingMultiplicityConformance,
            specific.upper,
            general.upper,
            "The subset allows more values than its general feature permits.",
        )
    }

    // KerML 8.4.4.12.1: without a multiplicity of its own a feature has the most
    // restrictive one of what it specializes. If that is [4], a part that is
    // listed as one of four wheels is all four of them.
    pub(super) fn inherited_number(&mut self, edge: Handle, feature: Handle) -> Result<()> {
        let b = self.batch;
        // To redefine a feature is to mean all of its values. A value says which
        // of them it is, and a snapshot of three people has three.
        let mut first = None;
        for id in b.owned_relationships(feature, Kind::Subsetting) {
            if b.is_implied(id)? {
                continue;
            }
            match b.kind(id)? {
                Kind::Subsetting => first = first.or(Some(id)),
                kind if kind.is_a(Kind::Redefinition) => return Ok(()),
                _ => {}
            }
        }
        if first != Some(edge)
            || b.scalar_text(feature, Field::PortionKind).is_some()
            || b.is_end(feature)?
            || b.owned_feature_value(feature)?.is_some()
            || known(b.multiplicity(feature))? != Some(None)
        {
            return Ok(());
        }
        let Some(Some(count)) = known(common_number(b, feature))? else {
            return Ok(());
        };
        let name = match b.name(feature)? {
            "" => "This usage".into(),
            name => format!("'{name}'"),
        };
        let message = format!(
            "{name} has no multiplicity of its own, so it has the {count} values of what it \
             subsets. If it is one of them, add [1]."
        );
        let code = Code::SubsettingInheritsMultiplicity;
        self.report(feature, code, Severity::Warning, message)
    }

    fn at_most(
        &mut self,
        edge: Handle,
        code: Code,
        value: Option<UnlimitedNatural>,
        limit: Option<UnlimitedNatural>,
        warning: &str,
    ) -> Result<()> {
        use UnlimitedNatural::*;
        match (value, limit) {
            (_, Some(Infinity)) | (Some(Natural(0)), _) => Ok(()),
            (Some(Natural(n)), Some(Natural(max))) if n <= max => Ok(()),
            (None, _) | (_, None) => {
                self.undecided(edge, code, "A multiplicity bound is unresolved.")
            }
            _ => self.report(edge, code, Severity::Warning, warning),
        }
    }

    pub(super) fn end_multiplicity(&mut self, end: Handle) -> Result<()> {
        let b = self.batch;
        let mut todo = vec![(end, false)];
        let mut seen = std::collections::HashSet::new();
        let mut pending = !b.body_complete(end);
        // An owned multiplicity stops the search along that inheritance path.
        // Its own supertypes can still supply the required range.
        while let Some((h, range)) = todo.pop() {
            if !seen.insert((h, range)) {
                continue;
            }
            if !range {
                match known(b.multiplicity(h))? {
                    Some(Some(m)) => {
                        todo.push((m, true));
                        continue;
                    }
                    Some(None) => (),
                    None => {
                        pending = true;
                        continue;
                    }
                }
            } else if b.kind(h)? == Kind::MultiplicityRange {
                match known(range_matches(b, h, 1))? {
                    Some(true) => return Ok(()),
                    Some(false) => (),
                    None => pending = true,
                }
            }
            pending |= b.open_generals(h);
            for &id in b.children(h)? {
                let edge = b.node(id)?;
                if edge.target.is_none()
                    && (edge.kind.is_a(Kind::Specialization)
                        || edge.kind.is_a(Kind::Conjugation)
                        || edge.kind == Kind::FeatureChaining)
                {
                    pending = true;
                }
            }
            todo.extend(b.inheritance_generals(h)?.into_iter().map(|t| (t, range)));
        }
        if pending {
            self.undecided(
                end,
                Code::FeatureEndMultiplicity,
                "The end multiplicity is unresolved.",
            )
        } else {
            self.report(
                end,
                Code::FeatureEndMultiplicity,
                Severity::Warning,
                "An end feature should have multiplicity [1].",
            )
        }
    }
}
