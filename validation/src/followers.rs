//! One mistake can have several findings. A report shows those that follow
//! from another one below it.
use super::{Batch, Code, Diagnostic, Field, Handle, Kind, Result, Severity};
use std::collections::HashMap;

impl Diagnostic {
    /// Whether this answer can be another one with the standard library. These
    /// rules ask for types and features that every element has from there. The
    /// other ones compare what the model declares.
    pub fn rests_on_library(&self) -> bool {
        use Code::*;
        self.severity == Severity::Undecided
            || matches!(
                self.code,
                AnalysisCaseUsageType
                    | AssociationEndTypes
                    | AssociationRelatedTypes
                    | CalculationUsageType
                    | CaseDefinitionSubjectParameterPosition
                    | CaseUsageSubjectParameterPosition
                    | CaseUsageType
                    | ClassifierDefaultSupertype
                    | ConcernUsageType
                    | ConstraintUsageType
                    | FeatureEndMultiplicity
                    | FeatureHasType
                    | InvocationExpressionInstantiatedType
                    | InvocationExpressionParameterRedefinition
                    | PartUsagePartDefinition
                    | RenderingUsageType
                    | RequirementDefinitionSubjectParameterPosition
                    | RequirementUsageSubjectParameterPosition
                    | RequirementUsageType
                    | UseCaseUsageType
                    | VerificationCaseUsageType
                    | ViewUsageOnlyOneViewRendering
                    | ViewUsageType
                    | ViewpointUsageType
            )
    }

    /// Whether this says that a usage has a type of the wrong kind.
    pub fn is_wrong_type(&self) -> bool {
        self.severity == Severity::Error && self.code.rule().ends_with("UsageType")
    }
}

/// For each finding the index of the one it follows from. A type of the
/// wrong kind explains what the usage inherits from it, and a value that
/// is no feature explains why the rest of its feature is undecided.
pub fn causes(batch: &Batch, findings: &[Diagnostic]) -> Result<Vec<Option<usize>>> {
    let mut types = HashMap::new();
    let mut values = HashMap::new();
    for (index, d) in findings.iter().enumerate() {
        if d.is_wrong_type() {
            types.insert(d.element, index);
        } else if d.code == Code::FeatureReferenceExpressionReferentIsFeature
            && d.severity == Severity::Error
        {
            if let Some(feature) = valued_around(batch, d.element)? {
                values.entry(feature).or_insert(index);
            }
        }
    }
    let mut causes = vec![None; findings.len()];
    for (d, cause) in findings.iter().zip(&mut causes) {
        if rests_on_type(batch, d)? {
            *cause = types.get(&d.element).copied();
        }
        if d.severity == Severity::Undecided && !values.is_empty() {
            let mut around = Some(d.element);
            while let Some(h) = around.filter(|_| cause.is_none()) {
                *cause = values.get(&h).copied();
                around = batch.parent(h)?;
            }
        }
    }
    Ok(causes)
}

/// The type whose generals are searched for the redefined feature that
/// this reference names. If its type is wrong, so is the search.
pub fn redefining_type(batch: &Batch, reference: usize) -> Result<Option<Handle>> {
    let site = &batch.references()[reference];
    match batch.parent(site.owner)? {
        Some(feature) if site.field == Field::RedefinedFeature => batch.owning_type(feature),
        _ => Ok(None),
    }
}

fn rests_on_type(batch: &Batch, d: &Diagnostic) -> Result<bool> {
    use Code::*;
    Ok(match d.code {
        PartUsagePartDefinition | AttributeUsageFeatures | MetadataFeatureMetaclassNotAbstract => {
            true
        }
        // Inherited members with one name, unless it is that of the usage
        // among the members of its owner.
        NamespaceDistinguishability => {
            let own = [
                batch.declared_name(d.element)?,
                batch.declared_short_name(d.element)?,
            ];
            let own = own.into_iter().flatten();
            d.message.starts_with("More than one")
                && !own
                    .into_iter()
                    .any(|name| d.message.contains(&format!("{name:?}")))
        }
        _ => false,
    })
}

// The feature whose value has this expression in it.
fn valued_around(batch: &Batch, expression: Handle) -> Result<Option<Handle>> {
    let mut around = Some(expression);
    while let Some(h) = around {
        around = batch.parent(h)?;
        if batch.kind(h)? == Kind::FeatureValue {
            return Ok(around);
        }
    }
    Ok(None)
}
