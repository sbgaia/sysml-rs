//! Read installed TypeFeaturing relationships. Projecting missing ones here
//! would hide a mismatch between a feature and its multiplicity.
use super::{known, Batch, Checks, Code, Error, Handle, Kind, Result};
use std::collections::HashSet;
use sysml_semantics::batch::queries::featuring_types;

// A classifier never supplies a domain. A single known type disproves the
// constraint even before completion or when another target is unresolved.
fn empty_domain(b: &Batch, mut m: Handle) -> Result<bool> {
    let mut pending = false;
    let mut seen = HashSet::new();
    loop {
        for target in b.featuring_targets(m) {
            if target.is_some() {
                return Ok(false);
            }
            pending = true;
        }
        let Some(next) = b.first_chaining_feature(m)? else {
            break;
        };
        if !seen.insert(m) {
            break;
        }
        m = next;
    }
    if pending {
        Err(Error::Pending)
    } else {
        Ok(true)
    }
}

// A member without a written domain has that of its owning type, or the
// snapshots of it, and so has its multiplicity.
fn shares_domain(b: &Batch, owner: Handle, multiplicity: Handle) -> Result<bool> {
    Ok(b.structural_owner(multiplicity) == Some(owner)
        && b.owning_type(owner)?.is_some()
        && known(b.is_variable(owner))?.is_some()
        && b.featuring_targets(owner).next().is_none()
        && b.featuring_targets(multiplicity).next().is_none()
        && b.standard_target(&["Occurrences", "Occurrence", "snapshots"])?
            .is_some())
}

impl Checks<'_> {
    pub(super) fn multiplicity_domain(
        &mut self,
        owner: Handle,
        kind: Kind,
        multiplicity: Handle,
    ) -> Result<()> {
        let b = self.batch;
        let (code, valid, message) = if kind.is_a(Kind::Classifier) {
            (
                Code::ClassifierMultiplicityDomain,
                empty_domain(b, multiplicity),
                "A classifier's multiplicity must have no featuring types.",
            )
        } else if kind.is_a(Kind::Feature) {
            (
                Code::FeatureMultiplicityDomain,
                match featuring_types(b, owner)
                    .and_then(|types| Ok(types == featuring_types(b, multiplicity)?))
                {
                    Err(Error::Pending) if shares_domain(b, owner, multiplicity)? => Ok(true),
                    same => same,
                },
                "A feature and its multiplicity must have the same featuring types in order.",
            )
        } else {
            return Ok(());
        };
        let open = "The featuring types needed to check the multiplicity are incomplete.";
        self.decide(owner, code, valid, message, open)
    }
}
