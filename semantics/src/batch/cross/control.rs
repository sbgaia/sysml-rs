//! Crossing multiplicities that control nodes require of their successions.
//! SysML 7.17.3 enforces them in the abstract syntax even when the source
//! shows none. They stand where a written range does, on the owned cross
//! feature. 8.4.13.4 accepts subsets of Base::exactlyOne and zeroOrOne.
use super::Batch;
use crate::{Error, Handle, Kind, Result};
use std::collections::{BTreeMap, HashMap};

/// An end without a cross feature. The generated one has no handle until
/// completion installs it.
pub(super) struct Omitted {
    pub end: Handle,
    pub opposite: Handle,
    pub ranges: Vec<Handle>,
    pub types: Vec<Handle>,
    pub subsets: Vec<Handle>,
    // Redefined ends whose own cross features are generated as well.
    pub redefined: Vec<Handle>,
    pub featuring: Vec<Handle>,
}

#[derive(Default)]
pub(in crate::batch) struct ControlCrosses {
    pub(super) omitted: Vec<Omitted>,
    // Several written chains may lead to the same feature.
    unbounded: BTreeMap<Handle, Vec<Handle>>,
    // A cross feature in the source graph, then a redefined end whose
    // cross feature is generated.
    pub(super) inherited: Vec<(Handle, Handle)>,
}

impl ControlCrosses {
    pub(in crate::batch) fn retain(&mut self, ready: impl Fn(Handle) -> bool) {
        self.omitted.retain(|c| ready(c.end));
        for c in &mut self.omitted {
            c.redefined.retain(|&t| ready(t));
        }
        self.unbounded.retain(|&h, _| ready(h));
        self.inherited.retain(|&(h, t)| ready(h) && ready(t));
    }

    /// The generals that each end reaches through its generated crossing.
    pub(in crate::batch) fn generals(&self) -> impl Iterator<Item = (Handle, Handle)> + '_ {
        self.omitted
            .iter()
            .flat_map(|c| c.subsets.iter().map(|&t| (c.end, t)))
    }

    /// Elements that installation reads, by the subject that needs them.
    pub(in crate::batch) fn inputs(&self) -> impl Iterator<Item = (Handle, Handle)> + '_ {
        let omitted = self.omitted.iter().flat_map(|c| {
            std::iter::once(c.opposite)
                .chain(c.ranges.iter().copied())
                .chain(c.types.iter().copied())
                .chain(c.subsets.iter().copied())
                .chain(c.redefined.iter().copied())
                .chain(c.featuring.iter().copied())
                .map(|t| (c.end, t))
        });
        let unbounded = self
            .unbounded
            .iter()
            .flat_map(|(&cross, ranges)| ranges.iter().map(move |&t| (cross, t)));
        omitted
            .chain(unbounded)
            .chain(self.inherited.iter().copied())
    }
}

impl Batch {
    // SysML 8.3.17 ControlNode::multiplicityHasBounds is existential over
    // supertype ranges. A decision leading to a merge requires BOTH ranges
    // on each crossing. Keep one multiplicity and subset both library ranges.
    pub(super) fn control_ranges(
        &self,
        plan: &mut ControlCrosses,
        end: Handle,
        ends: &[Handle],
        references: &HashMap<Handle, Handle>,
    ) -> Result<Vec<Handle>> {
        let [source, target] = *ends else {
            return Ok(Vec::new());
        };
        let node = |h| {
            self.succession_node(h, references)?
                .map(|t| self.kind(t))
                .transpose()
        };
        let own = node(end)?.is_some_and(|k| k.is_a(Kind::ControlNode));
        let opposite = if end == source {
            node(target)?
        } else {
            node(source)?
        };
        let other = match (end == source, opposite) {
            (true, Some(Kind::MergeNode)) | (false, Some(Kind::DecisionNode)) => Some(false),
            (true, Some(Kind::JoinNode)) | (false, Some(Kind::ForkNode)) => Some(true),
            _ => None,
        };
        let mut ranges = Vec::new();
        for (required, name) in [
            (other == Some(false), "zeroOrOne"),
            (own || other == Some(true), "exactlyOne"),
        ] {
            if required {
                let Some(t) = self.standard_target(&["Base", name])? else {
                    return Ok(Vec::new());
                };
                if !self.kind(t)?.is_a(Kind::MultiplicityRange) {
                    return Ok(Vec::new());
                }
                ranges.push(t);
            }
        }
        if ranges.is_empty() || self.containing_document(end)?.is_none() {
            return Ok(Vec::new());
        }
        // Only a missing crossing needs a new feature. A written chain
        // can point to an existing feature outside this succession.
        let cross = match self.crossed_feature(end) {
            Ok(None) => return Ok(ranges),
            Ok(Some(cross)) => cross,
            Err(Error::Pending) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        match self.multiplicity(cross) {
            Ok(None) => {
                let required = plan.unbounded.entry(cross).or_default();
                for t in ranges {
                    if !required.contains(&t) {
                        required.push(t);
                    }
                }
            }
            Ok(Some(_)) | Err(Error::Pending) => {}
            Err(e) => return Err(e),
        }
        Ok(Vec::new())
    }

    /// Install every generated cross feature before the relationships of
    /// any. One can subset another, whose owner is complete or selected.
    pub(in crate::batch) fn install_control_crosses(
        &mut self,
        plan: &ControlCrosses,
        mut selected: impl FnMut(Handle, usize) -> bool,
    ) -> Result<()> {
        for c in &plan.omitted {
            if selected(c.end, self.session.store.nodes().len()) {
                let cross =
                    self.add_owned_target(c.end, Kind::OwningMembership, Kind::Feature, false)?;
                self.add_chain(c.end, Kind::CrossSubsetting, [c.opposite, cross], true)?;
                self.add_crossing_range(cross, &c.ranges, &c.featuring)?;
            }
        }
        for c in &plan.omitted {
            if !selected(c.end, self.session.store.nodes().len()) {
                continue;
            }
            let cross = self.owned_cross_feature(c.end)?.ok_or(Error::Missing)?;
            for &t in &c.types {
                self.add_edge(cross, Kind::FeatureTyping, t, true)?;
            }
            for &end in &c.redefined {
                let general = self.owned_cross_feature(end)?.ok_or(Error::Missing)?;
                self.add_edge(cross, Kind::Subsetting, general, true)?;
            }
            for &t in &c.subsets {
                self.add_edge(cross, Kind::Subsetting, t, true)?;
            }
            for &t in &c.featuring {
                self.add_edge(cross, Kind::TypeFeaturing, t, true)?;
            }
        }
        for (&cross, ranges) in &plan.unbounded {
            if selected(cross, self.session.store.nodes().len()) {
                // Direct featurings and products are already installed.
                let featuring: Vec<_> = self.featuring_targets(cross).flatten().collect();
                self.add_crossing_range(cross, ranges, &featuring)?;
            }
        }
        for &(cross, end) in &plan.inherited {
            if selected(cross, self.session.store.nodes().len()) {
                let general = self.owned_cross_feature(end)?.ok_or(Error::Missing)?;
                self.add_edge(cross, Kind::Subsetting, general, true)?;
            }
        }
        Ok(())
    }

    // A multiplicity has the same domain as the feature that owns it.
    fn add_crossing_range(
        &mut self,
        cross: Handle,
        ranges: &[Handle],
        featuring: &[Handle],
    ) -> Result<()> {
        let multiplicity =
            self.add_owned_target(cross, Kind::OwningMembership, Kind::Multiplicity, false)?;
        for &range in ranges {
            self.add_edge(multiplicity, Kind::Subsetting, range, true)?;
        }
        for &t in featuring {
            self.add_edge(multiplicity, Kind::TypeFeaturing, t, true)?;
        }
        Ok(())
    }
}
