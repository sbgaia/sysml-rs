//! Occurrence definitions are read from the same typing closure as feature queries.
use super::{Checks, Code, Error, Field, Handle, Kind, Result, Severity};

impl Checks<'_> {
    pub(super) fn individual_multiplicity(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        // An individual declaration creates an owned multiplicity. A flag
        // edit alone cannot create a missing declaration.
        let check = || {
            let Some(m) = b.multiplicity(h)? else {
                return Ok(false);
            };
            let target = b
                .standard_target(&["Base", "zeroOrOne"])?
                .ok_or(Error::Pending)?;
            if !b.kind(target)?.is_a(Kind::Feature) {
                return Err(Error::Pending);
            }
            if b.specializes_type(m, target)? {
                Ok(true)
            } else if !b.body_complete(m) {
                Err(Error::Pending)
            } else {
                Ok(false)
            }
        };
        let code = Code::OccurrenceDefinitionMultiplicitySpecialization;
        self.decide(
            h,
            code,
            check(),
            "An individual definition must own a multiplicity specializing Base::zeroOrOne.",
            "The individual definition's multiplicity cannot yet be checked against Base::zeroOrOne.",
        )
    }

    pub(super) fn occurrence(&mut self, h: Handle, definitions: Option<&[Handle]>) -> Result<()> {
        use Code::*;
        let b = self.batch;
        if b.scalar_text(h, Field::PortionKind).is_some() {
            if !b.flag(h, Field::IsPortion) {
                self.error(
                    h,
                    OccurrenceUsageIsPortion,
                    "A snapshot or timeslice must be a portion.",
                )?;
            }
            let owner = b.owning_type(h)?.map(|t| b.kind(t)).transpose()?;
            if !owner.is_some_and(|k| {
                k.is_a(Kind::OccurrenceUsage) || k.is_a(Kind::OccurrenceDefinition)
            }) {
                self.error(
                    h,
                    OccurrenceUsagePortionKind,
                    "A portion requires an occurrence owner.",
                )?;
            }
        }
        let individual = b.flag(h, Field::IsIndividual);
        let part = b.kind(h)?.is_a(Kind::PartUsage);
        let Some(definitions) = definitions else {
            self.undecided(
                h,
                OccurrenceUsageIndividualDefinition,
                "Occurrence types are incomplete.",
            )?;
            if part {
                self.undecided(
                    h,
                    PartUsagePartDefinition,
                    "The part definitions are unresolved.",
                )?;
            }
            if individual {
                self.undecided(
                    h,
                    OccurrenceUsageIndividualUsage,
                    "The individual definition is unresolved.",
                )?;
            }
            return Ok(());
        };
        let mut count = 0;
        let untyped = definitions.is_empty();
        let mut has_part_definition = false;
        for &t in definitions {
            has_part_definition |= b.kind(t)?.is_a(Kind::PartDefinition);
            if t.slot() < b.explicit_count()
                && b.kind(t)?.is_a(Kind::OccurrenceDefinition)
                && b.flag(t, Field::IsIndividual)
            {
                count += 1;
            }
        }
        if part && !has_part_definition {
            // Without the library even a fully expanded graph can be missing
            // the default typing contributed by Parts::parts.
            if !b.body_complete(h) || (untyped && b.standard_target(&["Parts", "parts"])?.is_none())
            {
                self.undecided(h, PartUsagePartDefinition, "The part types are incomplete.")?;
            } else {
                self.error(
                    h,
                    PartUsagePartDefinition,
                    "A part usage requires a part definition.",
                )?;
            }
        }
        if count > 1 {
            self.error(
                h,
                OccurrenceUsageIndividualDefinition,
                "Only one individual definition is allowed.",
            )?;
        }
        if individual && count == 0 {
            self.error(
                h,
                OccurrenceUsageIndividualUsage,
                "An individual usage requires an individual definition.",
            )?;
        }
        Ok(())
    }

    pub(super) fn flow(&mut self, h: Handle, kind: Kind) -> Result<()> {
        use Code::*;
        let b = self.batch;
        if kind.is_a(Kind::Flow)
            && b.owned_members_of_kind(h, Kind::FeatureMembership, Kind::PayloadFeature)
                .nth(1)
                .is_some()
        {
            self.error(
                h,
                FlowPayloadFeature,
                "A flow may own at most one payload feature.",
            )?;
        }
        if kind.is_a(Kind::FlowEnd) {
            if !b.is_end(h)? {
                self.error(h, FlowEndIsEnd, "A flow end must be an end feature.")?;
            }
            let features = b
                .owned_members_of_kind(h, Kind::FeatureMembership, Kind::Feature)
                .count();
            if features != 1 {
                self.error(
                    h,
                    FlowEndNestedFeature,
                    "A flow end must own one nested feature.",
                )?;
            }
            if features == 1 {
                self.flow_subsetting(h)?;
            }
            let owner = b.owning_type(h)?.map(|t| b.kind(t)).transpose()?;
            if !owner.is_some_and(|k| k.is_a(Kind::Flow)) {
                self.error(
                    h,
                    FlowEndOwningType,
                    "The owning type of a flow end must be a flow.",
                )?;
            }
        }
        Ok(())
    }

    // A dotted path supplies an explicit reference subsetting. Otherwise
    // the nested feature can identify an endpoint only through a feature
    // that owns the declaration it redefines.
    fn flow_subsetting(&mut self, end: Handle) -> Result<()> {
        let b = self.batch;
        let mut declared = false;
        for id in b.related_children(end, false) {
            let edge = b.node(id)?;
            if edge.source != Some(end) || !edge.kind.is_a(Kind::Subsetting) {
                continue;
            }
            if !edge.kind.is_a(Kind::Redefinition) {
                return Ok(());
            }
            declared |= !b.is_implied(id)?;
        }
        let Some(nested) = b.first_nested_feature(end, false)? else {
            return Ok(());
        };
        let mut redefinition = None;
        for id in b.related_children(nested, false) {
            let edge = b.node(id)?;
            if edge.source == Some(nested) && edge.kind.is_a(Kind::Redefinition) {
                let implied = b.is_implied(id)?;
                redefinition.get_or_insert((implied, edge.target));
                if !implied {
                    redefinition = Some((false, edge.target));
                    break;
                }
            }
        }
        let code = Code::FlowEndSubsetting;
        if let Some((implied, Some(target))) = redefinition {
            if let Some(owner) = b.owning_type(target)? {
                if b.kind(owner)?.is_a(Kind::Feature) {
                    if !declared && !implied {
                        self.report(
                            end,
                            Code::FlowEndImplicitSubsetting,
                            Severity::Warning,
                            "Specify the endpoint and its nested feature with a dotted path.",
                        )?;
                    }
                    return Ok(());
                }
            }
        } else if redefinition.is_some()
            || !b.body_complete(nested)
            || b.completion_deferred(nested)
        {
            return self.undecided(end, code, "The flow endpoint is unresolved.");
        }
        self.error(
            end,
            code,
            "A flow end must identify a feature that supplies the transfer endpoint.",
        )
    }
}
