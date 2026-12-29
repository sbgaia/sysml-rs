//! A usage narrows Feature::type by redefining its definition property.
//! Read the complete typing closure before filtering by the required kind.
use super::{known, Checks, Code, Handle, Kind, Result};

#[derive(Clone, Copy)]
enum Count {
    One,
    Many,
}

// Prefer a redefinition over the inherited property. Subsets, such as a
// PartUsage's partDefinition, impose a separate existence constraint.
fn definition(kind: Kind) -> (Code, Kind, Count) {
    use Code::*;
    use Count::*;
    use Kind::*;
    match kind {
        EnumerationUsage => (EnumerationUsageType, EnumerationDefinition, One),
        AttributeUsage => (AttributeUsageType, DataType, Many),
        // SysML 7.10.2 restricts every defining type, even though the
        // derived itemDefinition property selects a subset in 8.3.10.
        ItemUsage | PartUsage => (ItemUsageType, Structure, Many),
        PortUsage => (PortUsageType, PortDefinition, Many),
        InterfaceUsage => (InterfaceUsageType, InterfaceDefinition, Many),
        AllocationUsage => (AllocationUsageType, AllocationDefinition, Many),
        ConnectionUsage => (ConnectionUsageType, Association, Many),
        FlowUsage | SuccessionFlowUsage => (FlowUsageType, Interaction, Many),
        StateUsage | ExhibitStateUsage => (StateUsageType, Behavior, Many),
        AnalysisCaseUsage => (AnalysisCaseUsageType, AnalysisCaseDefinition, One),
        VerificationCaseUsage => (VerificationCaseUsageType, VerificationCaseDefinition, One),
        UseCaseUsage | IncludeUseCaseUsage => (UseCaseUsageType, UseCaseDefinition, One),
        CaseUsage => (CaseUsageType, CaseDefinition, One),
        CalculationUsage => (CalculationUsageType, Function, One),
        ConcernUsage => (ConcernUsageType, ConcernDefinition, One),
        ViewpointUsage => (ViewpointUsageType, ViewpointDefinition, One),
        RequirementUsage | SatisfyRequirementUsage => {
            (RequirementUsageType, RequirementDefinition, One)
        }
        ConstraintUsage | AssertConstraintUsage => (ConstraintUsageType, Predicate, One),
        ViewUsage => (ViewUsageType, ViewDefinition, One),
        RenderingUsage => (RenderingUsageType, RenderingDefinition, One),
        MetadataUsage => (MetadataUsageType, Metaclass, One),
        _ if kind.is_a(ActionUsage) => (ActionUsageType, Behavior, Many),
        _ if kind.is_a(OccurrenceUsage) => (OccurrenceUsageType, Class, Many),
        _ => (UsageType, Classifier, Many),
    }
}

impl Checks<'_> {
    pub(super) fn usage(&mut self, h: Handle, kind: Kind) -> Result<()> {
        let b = self.batch;
        if h.slot() >= b.explicit_count() {
            return Ok(());
        }
        let types = known(b.complete_types(h))?;
        if kind.is_a(Kind::OccurrenceUsage) {
            self.occurrence(h, types.as_deref())?;
        }
        let (mut code, mut required, count) = definition(kind);
        let Some(types) = types else {
            return self.undecided(h, code, "The usage's types are unresolved.");
        };
        let has = |kind| types.iter().any(|t| b.nodes()[t.slot()].kind.is_a(kind));
        let all = |kind| types.iter().all(|t| b.nodes()[t.slot()].kind.is_a(kind));
        // Every occurrence usage needs classes. That an item needs structures
        // is only at fault when its types are classes.
        if code == Code::ItemUsageType && !all(Kind::Class) {
            (code, required) = (Code::OccurrenceUsageType, Kind::Class);
        }
        let kinds_match = all(required);
        let wrong = !kinds_match || matches!(count, Count::One) && types.len() != 1;
        // One of these types can still turn out to be redundant.
        if wrong && self.type_count(h)?.is_none() {
            return self.undecided(h, code, "The usage's types are unresolved.");
        }
        if wrong {
            // A provisional library general can be wider than the implicit
            // typing of a variant by its owning definition.
            if !b.body_complete(h)
                && (types.is_empty() || b.variant_general(h, Kind::Definition)?.is_some())
            {
                return self.undecided(h, code, "The default type is unresolved.");
            }
            let mut message = match count {
                Count::One => format!("This usage requires exactly one {}.", required.name()),
                Count::Many => format!(
                    "Each type of this usage must be of kind {}.",
                    required.name()
                ),
            };
            let kind = |t: Handle| b.nodes()[t.slot()].kind;
            if let Some(&other) = types.iter().find(|&&t| !kind(t).is_a(required)) {
                if let Some(name) = known(b.current_names()?.qualified_name(other))?.flatten() {
                    message += &format!(" {name} is of kind {}.", kind(other).name());
                    let mut typings = b.owned_relationships(h, Kind::FeatureTyping);
                    let target = |t: Handle| b.nodes()[t.slot()].target;
                    if kind(other).is_a(Kind::Usage) && typings.any(|t| target(t) == Some(other)) {
                        message += " Write ':>' before a usage, and ':' before a definition.";
                    }
                }
            }
            self.error(h, code, message)?;
        } else if kind == Kind::ConnectionUsage
            && !types.is_empty()
            && !has(Kind::AssociationStructure)
        {
            // Other associations can supply additional constraints. The
            // connection itself needs a structural association.
            self.error(h, code, "A connection requires an association structure.")?;
        }
        Ok(())
    }
}
