//! A cross subsetting identifies an opposite end and a feature on it.
//! Its second link also constrains the feature that owns the subsetting.
use super::{known, Checks, Code, Error, Handle, Kind, Result};
use sysml_semantics::batch::LinkProperty;

impl Checks<'_> {
    // CrossGraph::candidate skips the entire candidate when any inherited
    // end's crossing is unresolved, even if other generals are known.
    pub(super) fn cross_withheld(&self, cross: Handle) -> Result<bool> {
        let b = self.batch;
        let Some(end) = b.structural_owner(cross) else {
            return Ok(false);
        };
        if !b.is_end(end)? || b.owned_cross_feature(end)? != Some(cross) {
            return Ok(false);
        }
        for id in b.owned_relationships(end, Kind::Redefinition) {
            let Some(general) = b.ends(id)?.1 else {
                continue;
            };
            if general != end && b.is_end(general)? && known(b.crossed_feature(general))?.is_none()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Validate the owned feature independently of the selected crossing.
    pub(super) fn owned_cross(&mut self, end: Handle, cross: Handle) -> Result<bool> {
        use Code::*;
        let b = self.batch;
        let context = self.cross_context(end, cross);
        let end_types = self.final_types(end)?;
        let pending = matches!(context, Err(open!()))
            || !b.inheritance_inputs_ready(cross)?
            || end_types.is_none();
        let types = end_types.ok_or(Error::Pending).and_then(|types| {
            for t in types {
                if !b.specializes_type(cross, t)? {
                    return Ok(false);
                }
            }
            Ok(true)
        });
        let subsets = (|| {
            let owned: Vec<_> = b
                .owned_relationships(cross, Kind::Subsetting)
                .map(|id| b.nodes()[id.slot()].target)
                .collect();
            for id in b.owned_relationships(end, Kind::Redefinition) {
                let general = b.ends(id)?.1.ok_or(Error::Pending)?;
                if let Some(target) = b.crossed_feature(general)? {
                    if !owned.contains(&Some(target)) {
                        if owned.contains(&None) {
                            return Err(Error::Pending);
                        }
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })();
        let withheld = self.cross_withheld(cross)?;
        // A missing implied relationship is evidence only once the
        // corresponding construction inputs have settled.
        let installed = !pending && b.is_completed(cross)? && b.is_completed(end)?;
        let ready = installed && !withheld;
        // An explicit context and a conjugator's original type are
        // independent of the missing relationships on the cross feature.
        let context_ready = ready || installed && b.featuring_targets(cross).next().is_some();
        let types_ready = ready || installed && b.is_conjugated(cross)?;
        let settled = |result, ready: bool| match result {
            Ok(false) if !ready => Err(Error::Pending),
            other => other,
        };
        self.require(
            cross,
            FeatureOwnedCrossFeatureTypeFeaturing,
            settled(context, context_ready),
            "Write 'featured by' and the type of the other end. With more than two ends, write a feature there \
             that has the type of the last other end and is itself featured by the ones before, in order. \
             If the end redefines another, that feature must specialize the one used there.",
        )?;
        self.require(
            cross,
            FeatureOwnedCrossFeatureSpecialization,
            settled(types, types_ready),
            "The cross feature must specialize every type of its end.",
        )?;
        self.require(
            cross,
            FeatureOwnedCrossFeatureRedefinitionSpecialization,
            settled(subsets, ready),
            "The cross feature must directly subset each redefined end's cross feature.",
        )?;
        Ok(pending || withheld)
    }

    fn cross_context(&mut self, end: Handle, cross: Handle) -> Result<bool> {
        let b = self.batch;
        let owner = b.owning_type(end)?.ok_or(Error::Pending)?;
        let known = self.parents.inherited(b, owner)?.is_some();
        let ends = self.final_ends(owner, known)?.ok_or(Error::Pending)?;
        let mut factors = Vec::new();
        // Exclude the owning end, as in the binary and ternary examples
        // in 8.4.4.5.1 (the OCL says excluding(self) on the cross).
        for &other in &ends {
            if other != end {
                factors.extend(self.final_types(other)?.ok_or(Error::Pending)?);
            }
        }
        let domains = b.featuring_types(cross)?;
        if ends.len() == 2 {
            return Ok(domains == factors);
        }
        let [product] = domains[..] else {
            return Ok(false);
        };
        if !b.kind(product)?.is_a(Kind::Feature)
            || !b.is_cartesian_product(product)?
            || b.as_cartesian_product(product)? != factors
        {
            return Ok(false);
        }
        for id in b.owned_relationships(end, Kind::Redefinition) {
            let general = b.ends(id)?.1.ok_or(Error::Pending)?;
            if let Some(target) = b.crossed_feature(general)? {
                let inherited = b.featuring_types(target)?;
                if inherited.is_empty() && b.is_owned_cross_feature(target)? {
                    return Err(Error::Pending);
                }
                for required in inherited {
                    if !b.all_supertypes(product)?.contains(&required) {
                        // Only the last factor types a product. Inference
                        // of its subsetting depends on every earlier factor too.
                        if b.structural_owner(product) == Some(cross)
                            && b.kind(required)?.is_a(Kind::Feature)
                            && b.is_cartesian_product(required)?
                        {
                            let general = b.as_cartesian_product(required)?;
                            if general.len() == factors.len() {
                                for (&factor, target) in factors.iter().zip(general) {
                                    if !b.specializes_type(factor, target)? {
                                        return Ok(false);
                                    }
                                }
                            }
                        }
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    pub(super) fn crossing(&mut self, edge: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let relation = b.node(edge)?;
        let Some(end) = relation.source else {
            return self.undecided(
                edge,
                CrossSubsettingCrossingFeature,
                "The crossing feature is unresolved.",
            );
        };
        let owner = b.links(end, LinkProperty::OwningType)?.first().copied();
        match owner {
            Some(owner) if b.is_end(end)? => self.cross_path(edge, end, owner, relation.target)?,
            _ => self.error(
                edge,
                CrossSubsettingCrossingFeature,
                "A crossing feature must be an end owned by a type.",
            )?,
        }
        // Only the first owned cross subsetting defines the cross feature.
        if b.links(end, LinkProperty::OwnedCrossSubsetting)?.first() != Some(&edge) {
            return Ok(());
        }
        let cross = match b.crossed_feature(end) {
            Ok(Some(h)) => h,
            Ok(None) => return Ok(()),
            Err(open!()) => {
                for code in [FeatureCrossFeatureType, FeatureCrossFeatureSpecialization] {
                    self.undecided(edge, code, "The cross feature is unresolved.")?;
                }
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        match (self.final_types(end)?, self.final_types(cross)?) {
            (Some(a), Some(z)) => {
                if a.len() != z.len() || !a.iter().all(|t| z.contains(t)) {
                    self.error(
                        edge,
                        FeatureCrossFeatureType,
                        "The cross feature and its end must have the same types.",
                    )?;
                }
            }
            _ => self.undecided(
                edge,
                FeatureCrossFeatureType,
                "The cross feature types are incomplete.",
            )?,
        }
        self.cross_specialization(edge, end, cross)
    }

    fn cross_path(
        &mut self,
        edge: Handle,
        end: Handle,
        owner: Handle,
        target: Option<Handle>,
    ) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let inherited_known = self.parents.inherited(b, owner)?.is_some();
        let ends = self.final_ends(owner, inherited_known)?;
        match &ends {
            Some(ends) if ends.len() < 2 => self.error(
                edge,
                CrossSubsettingCrossingFeature,
                "A cross subsetting needs at least two ends.",
            )?,
            None if b.owned_ends(owner)?.len() < 2 => self.undecided(
                edge,
                CrossSubsettingCrossingFeature,
                "The inherited ends are unresolved.",
            )?,
            _ => (),
        }
        let code = CrossSubsettingCrossedFeature;
        let Some(chain) = target else {
            return self.undecided(edge, code, "The crossed feature is unresolved.");
        };
        let links = b.links(
            chain,
            LinkProperty::OwnedRelationship(Kind::FeatureChaining),
        )?;
        let [first, _] = links[..] else {
            return self.error(
                edge,
                code,
                "A crossed feature must be a chain of two features.",
            );
        };
        let Some(ends) = ends else {
            return self.undecided(edge, code, "The opposite end is unresolved.");
        };
        if let [a, z] = ends[..] {
            let other = if a == end { z } else { a };
            match b.node(first)?.target {
                Some(t) if t != other => self.error(
                    edge,
                    code,
                    "A binary crossing must start at the opposite end.",
                )?,
                None => self.undecided(edge, code, "The first link is unresolved.")?,
                _ => (),
            }
        }
        Ok(())
    }

    fn cross_specialization(&mut self, edge: Handle, end: Handle, cross: Handle) -> Result<()> {
        let b = self.batch;
        let code = Code::FeatureCrossFeatureSpecialization;
        let mut pending = !b.body_complete(end) || b.completion_deferred(end);
        for id in b.links(end, LinkProperty::OwnedRelationship(Kind::Redefinition))? {
            let Some(redefined) = b.node(id)?.target else {
                pending = true;
                continue;
            };
            match b.crossed_feature(redefined) {
                Ok(Some(general)) if !b.specializes(cross, general)? => {
                    if b.body_complete(cross)
                        && !b.completion_deferred(cross)
                        && self.parents.inherited(b, cross)?.is_some()
                    {
                        return self.error(
                            edge,
                            code,
                            "The cross feature must specialize that of each redefined end.",
                        );
                    }
                    pending = true;
                }
                Ok(None) if b.completion_deferred(redefined) => pending = true,
                Ok(_) => (),
                Err(open!()) => pending = true,
                Err(error) => return Err(error),
            }
        }
        if pending {
            self.undecided(
                edge,
                code,
                "The cross feature specializations are incomplete.",
            )?;
        }
        Ok(())
    }
}
