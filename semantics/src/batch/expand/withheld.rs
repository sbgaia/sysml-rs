//! Settled implied relationships of a subject whose expansion is incomplete.
//! KerML 8.3.2.1.2 installs all of them or none, so they stay outside the
//! graph and only answer queries on specialization, typing and featuring.
use super::super::inferred::{Deferred, Plan, Undecided};
use super::{Batch, Handle, HashMap, Kind, Result};

#[derive(Default)]
pub(in crate::batch) struct Withheld {
    pub(super) redefined: HashMap<Handle, Vec<Handle>>,
    pub(super) generals: HashMap<Handle, Vec<Handle>>,
    domains: HashMap<Handle, Vec<Handle>>,
}

impl Withheld {
    /// Relationships to generated features have no target to name yet, so
    /// they leave the corresponding part of their subject open.
    pub(super) fn select(b: &Batch, plan: &Plan, deferred: &mut Deferred) -> Result<Self> {
        let mut found = Self::default();
        if deferred.is_empty() {
            return Ok(found);
        }
        for row in &plan.direct {
            if !deferred.contains(row.owner) {
                continue;
            }
            let rows = match row.kind {
                Kind::BindingConnector => {
                    let kind = b.binding_membership(row.owner, row.source, row.target)?;
                    if kind.is_a(Kind::FeatureMembership) {
                        deferred.feature(row.owner);
                    }
                    continue;
                }
                Kind::TypeFeaturing => &mut found.domains,
                Kind::Redefinition => &mut found.redefined,
                _ => &mut found.generals,
            };
            rows.entry(row.source).or_default().push(row.target);
        }
        // Typings precede the other generals, as in an installed subject.
        for rows in found.generals.values_mut() {
            rows.sort_by_key(|t| b.session.store.nodes()[t.slot()].kind.is_a(Kind::Feature));
        }
        let chains = plan.chains.iter().map(|&(h, _)| (h, Undecided::General));
        let crossings = plan.crossings.iter().map(|c| (c.end, Undecided::Crossing));
        let control = plan.control.inputs().map(|(h, _)| (h, Undecided::General));
        for (h, case) in chains.chain(crossings).chain(control) {
            if deferred.contains(h) {
                deferred.general(h, case);
            }
        }
        for t in &plan.triggers {
            for h in [t.owner, t.call] {
                if deferred.contains(h) {
                    deferred.parameter(h);
                }
            }
        }
        for p in &plan.products {
            for &h in p.dependents.iter().chain([&p.cross]) {
                if deferred.contains(h) {
                    deferred.domain(h);
                }
            }
        }
        Ok(found)
    }

    pub(in crate::batch) fn domains(&self, h: Handle) -> &[Handle] {
        self.domains.get(&h).map_or(&[], Vec::as_slice)
    }
}
