//! Read-only checks on a bound batch. Code::ALL lists the implemented
//! checks. Silence about other constraints carries no verdict.
#![forbid(unsafe_code)]

// The errors of a query whose answer is not known, as a pattern. A check that
// meets one reports Undecided and never ends the validation.
macro_rules! open {
    () => {
        Error::Pending | Error::Cycle | Error::Limit | Error::Unsupported
    };
}

mod actions;
mod chains;
mod composition;
mod control;
mod crossing;
mod defaults;
mod domains;
mod elements;
mod expressions;
mod features;
mod featuring;
mod followers;
mod formulas;
#[cfg(test)]
mod imported;
mod links;
mod memberships;
mod metadata;
mod multiplicity;
mod namespace;
mod occurrences;
mod operators;
mod parents;
mod passed;
mod quantities;
mod references;
mod requirements;
mod results;
mod setup;
mod subjects;
mod subsetting;
mod transitions;
mod types;
mod usages;
mod values;
mod variations;

pub use followers::{causes, redefining_type};
use setup::{Census, Profile};
use std::collections::HashMap;
use sysml_semantics::{
    batch::{Batch, Names},
    builder::{Field, SourceSpan},
    sources::SourceRole,
    Visibility,
};
use sysml_semantics::{sources, Error, Handle, Kind, Result};

/// The answer of a query, or None while it is open.
fn known<T>(answer: Result<T>) -> Result<Option<T>> {
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(open!()) => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    Error,
    Warning,
    Undecided,
}

impl Severity {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
            Self::Undecided => "UNDECIDED",
        }
    }
}

// A finding carries the name of its constraint in the specification. Several
// checks beyond the specification are reported with a final underscore.
macro_rules! checks {
    ($($id:ident $(= $rule:literal)? $(=> $diagnostic:literal)?,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Code { $($id,)* }

        impl Code {
            pub const ALL: &'static [Self] = &[$(Self::$id,)*];

            /// Constraint identity, including supplemental library and control checks.
            pub const fn rule(self) -> &'static str {
                match self {
                    $(Self::$id => checks!(@rule $id $($rule)?),)*
                }
            }

            /// The reported name. It can differ only for checks beyond the specification.
            pub const fn name(self) -> &'static str {
                match self {
                    $($(Self::$id => $diagnostic,)?)*
                    _ => self.rule(),
                }
            }
        }
    };
    (@rule $id:ident) => { concat!("validate", stringify!($id)) };
    (@rule $id:ident $rule:literal) => { $rule };
}

checks! {
    AnnotationAnnotatedElementOwnership,
    AnnotationAnnotatingElement,
    ElementIsImpliedIncluded,
    RelationshipOwner => "validateRelationshipOwner_",
    RelationshipContent => "validateRelationshipContent_",
    RelationshipEnds => "validateRelationshipEnds_",
    ElementKind => "validateElementKind_",
    ReferencePassesUnresolvedName => "validateReferencePassesUnresolvedName_",
    NamespaceDistinguishability = "validateNamespaceDistinguishibility",
    ImportTopLevelVisibility,
    LibraryPackageNotStandard => "validateLibraryPackageNotStandard_",
    ExposeIsImportAll,
    ExposeVisibility,
    ExposeOwningNamespace,
    CaseDefinitionOnlyOneObjective,
    CaseDefinitionOnlyOneSubject,
    CaseDefinitionSubjectParameterPosition,
    CaseUsageOnlyOneObjective,
    CaseUsageOnlyOneSubject,
    CaseUsageSubjectParameterPosition,
    RequirementDefinitionOnlyOneSubject,
    RequirementDefinitionSubjectParameterPosition,
    RequirementUsageOnlyOneSubject,
    RequirementUsageSubjectParameterPosition,
    CrossSubsettingCrossingFeature,
    CrossSubsettingCrossedFeature,
    FeatureCrossingSpecialization = "checkFeatureCrossingSpecialization",
    FeatureOwnedCrossFeatureRedefinitionSpecialization = "checkFeatureOwnedCrossFeatureRedefinitionSpecialization",
    FeatureOwnedCrossFeatureSpecialization = "checkFeatureOwnedCrossFeatureSpecialization",
    FeatureOwnedCrossFeatureTypeFeaturing = "checkFeatureOwnedCrossFeatureTypeFeaturing",
    FeatureCrossFeatureSpecialization,
    FeatureCrossFeatureType,
    ElementFilterMembershipConditionIsModelLevelEvaluable,
    ElementFilterMembershipConditionIsBoolean,
    MetadataFeatureMetaclass,
    MetadataFeatureMetaclassNotAbstract,
    ClassifierDefaultSupertype => "validateClassifierDefaultSupertype_",
    ClassifierMultiplicityDomain,
    FeatureMultiplicityDomain,
    MetadataFeatureAnnotatedElement,
    MetadataFeatureBody,
    MetadataFeatureBaseType => "validateMetadataFeatureBaseType_",
    MultiplicityRangeBounds,
    MultiplicityRangeBoundResultTypes,
    QuantityDimension = "checkQuantityDimension",
    QuantityKind = "checkQuantityKind",
    QuantityRole = "checkQuantityRole",
    OperatorExpressionBracketOperator => "validateOperatorExpressionBracketOperator_",
    OperatorExpressionCastConformance,
    OperatorExpressionQuantity,
    TriggerInvocationExpressionAfterArgument,
    TriggerInvocationExpressionAtArgument,
    TriggerInvocationExpressionWhenArgument,
    AssociationBinarySpecialization,
    AssociationEndTypes,
    AssociationRelatedTypes,
    BindingConnectorIsBinary,
    BindingConnectorTypeConformance,
    ConnectorBinarySpecialization,
    ConnectorRelatedFeatures,
    ConnectorTypeFeaturing = "checkConnectorTypeFeaturing",
    ConnectorEndType => "validateConnectorEndType_",
    ConnectionDefinitionEndsAreUsages => "validateConnectionDefinitionEndsAreUsages_",
    FlowDefinitionEndsAreUsages => "validateFlowDefinitionEndsAreUsages_",
    InterfaceDefinitionEnd => "validateInterfaceDefinitionEnd_",
    InterfaceUsageEnd => "validateInterfaceUsageEnd_",
    FlowDefinitionFlowEnds,
    PartUsagePartDefinition,
    FlowPayloadFeature,
    FlowEndIsEnd,
    FlowEndNestedFeature,
    FlowEndOwningType,
    FlowEndSubsetting,
    FlowEndImplicitSubsetting,
    ConnectionDefinitionIsSufficient,
    UsageType => "validateUsageType_",
    AttributeUsageType => "validateAttributeUsageType_",
    EnumerationUsageType => "validateEnumerationUsageType_",
    ItemUsageType => "validateItemUsageType_",
    OccurrenceUsageType => "validateOccurrenceUsageType_",
    PortUsageType => "validatePortUsageType_",
    ConnectionUsageType => "validateConnectionUsageType_",
    FlowUsageType => "validateFlowUsageType_",
    InterfaceUsageType => "validateInterfaceUsageType_",
    AllocationUsageType => "validateAllocationUsageType_",
    ActionUsageType => "validateActionUsageType_",
    StateUsageType => "validateStateUsageType_",
    CalculationUsageType => "validateCalculationUsageType_",
    ConstraintUsageType,
    RequirementUsageType => "validateRequirementUsageType_",
    ConcernUsageType => "validateConcernUsageType_",
    CaseUsageType => "validateCaseUsageType_",
    AnalysisCaseUsageType => "validateAnalysisCaseUsageType_",
    VerificationCaseUsageType => "validateVerificationCaseUsageType_",
    UseCaseUsageType => "validateUseCaseUsageType_",
    ViewUsageType => "validateViewUsageType_",
    ViewpointUsageType => "validateViewpointUsageType_",
    RenderingUsageType => "validateRenderingUsageType_",
    MetadataUsageType => "validateMetadataUsageType_",
    UsageIsReferential,
    EventOccurrenceUsageIsReference,
    ReferenceUsageIsReference,
    OccurrenceDefinitionMultiplicitySpecialization = "checkOccurrenceDefinitionMultiplicitySpecialization",
    OccurrenceUsageIndividualDefinition,
    OccurrenceUsageIndividualUsage,
    OccurrenceUsageIsPortion,
    OccurrenceUsagePortionKind,
    AttributeDefinitionFeatures,
    AttributeUsageFeatures,
    AttributeUsageIsReference,
    ConjugatedPortDefinitionConjugatedPortDefinitionIsEmpty,
    ConjugatedPortDefinitionOriginalPortDefinition,
    PortDefinitionConjugatedPortDefinition,
    PortDefinitionOwnedUsagesNotComposite,
    PortUsageIsReference,
    PortUsageNestedUsagesNotComposite,
    DefinitionVariationIsAbstract,
    DefinitionVariationOwnedFeatureMembership,
    DefinitionVariationSpecialization,
    EnumerationDefinitionIsVariation,
    UsageVariationIsAbstract,
    UsageVariationOwnedFeatureMembership,
    UsageVariationSpecialization,
    VariantMembershipOwningNamespace,
    EndFeatureMembershipIsEnd,
    FeatureChainingFeatureConformance,
    FeatureChainingFeatureNotOne,
    FeatureChainingFeaturesNotSelf,
    FeatureConstantIsVariable,
    FeatureEndIsConstant,
    FeatureEndMultiplicity,
    FeatureHasType => "validateFeatureHasType_",
    FeatureIsVariable,
    FeatureEndNoDirection,
    FeatureEndNotDerivedAbstractCompositeOrPortion,
    FeatureOwnedCrossSubsetting,
    FeatureOwnedReferenceSubsetting,
    FeaturePortionNotVariable,
    FeatureValueIsInitial,
    FeatureValueOverriding,
    ParameterRedefinitionPosition => "validateParameterRedefinitionPosition_",
    SubsettingInheritsMultiplicity => "validateSubsettingInheritsMultiplicity_",
    RedefinitionDirectionConformance,
    RedefinitionEndConformance,
    RedefinitionFeaturingTypes,
    RedefinitionMultiplicityConformance,
    SubsettingConstantConformance,
    SubsettingFeaturingTypes,
    SubsettingMultiplicityConformance,
    SubsettingUniquenessConformance,
    ClassSpecialization,
    DataTypeSpecialization,
    BehaviorSpecialization,
    StructureSpecialization,
    SpecializationNotSelf => "validateSpecializationNotSelf_",
    SpecializationSpecificNotConjugated = "validateSpecificationSpecificNotConjugated",
    TypeAtMostOneConjugator,
    TypeOwnedMultiplicity,
    TypeOwnedDifferencingNotOne,
    TypeDifferencingTypesNotSelf,
    TypeOwnedIntersectingNotOne,
    TypeIntersectingTypesNotSelf,
    TypeOwnedUnioningNotOne,
    TypeUnioningTypesNotSelf,
    ControlNodeIsComposite,
    ControlNodeOwningType,
    ControlNodeIncomingSuccessions,
    ControlNodeOutgoingSuccessions,
    DecisionNodeIncomingSuccessions,
    DecisionNodeOutgoingSuccessions,
    ForkNodeIncomingSuccessions,
    ForkNodeOutgoingSuccessions,
    JoinNodeIncomingSuccessions,
    JoinNodeOutgoingSuccessions,
    MergeNodeIncomingSuccessions,
    MergeNodeOutgoingSuccessions,
    AcceptActionUsageParameters,
    AssignmentActionUsageReferent,
    AssignmentActionUsageReferentIsTimeVarying,
    SendActionParameters,
    SendActionUsagePayloadArgument,
    SendActionUsageReceiver => "validateSendActionUsageReceiver_",
    ForLoopActionUsageLoopVariable,
    ForLoopActionUsageParameters,
    IfActionUsageParameters,
    WhileLoopActionUsage,
    StateDefinitionParallelSubactions,
    StateUsageParallelSubactions,
    StateDefinitionStateSubactionKind,
    StateUsageStateSubactionKind,
    StateSubactionMembershipOwningType,
    TransitionFeatureMembershipOwningType,
    TransitionFeatureMembershipTriggerAction,
    TransitionFeatureMembershipGuardExpression,
    TransitionFeatureMembershipEffectAction,
    TransitionUsageSource = "deriveTransitionUsageSource",
    TransitionUsageParameters,
    TransitionUsageSuccession,
    TransitionUsageTriggerActions,
    AssertConstraintUsageReference,
    EventOccurrenceUsageReference,
    ExhibitStateUsageReference,
    IncludeUseCaseUsageReference,
    PerformActionUsageReference,
    SatisfyRequirementUsageReference,
    ActorMembershipOwningType,
    FramedConcernMembershipConstraintKind,
    ObjectiveMembershipIsComposite,
    ObjectiveMembershipOwningType,
    RequirementConstraintMembershipIsComposite,
    RequirementConstraintMembershipOwningType,
    RequirementVerificationMembershipKind,
    RequirementVerificationMembershipOwningType,
    StakeholderMembershipOwningType,
    SubjectMembershipOwningType,
    ViewRenderingMembershipOwningType,
    ParameterMembershipOwningType,
    ParameterMembershipParameterDirection,
    ResultExpressionMembershipOwningType,
    ReturnParameterMembershipOwningType,
    CollectExpressionOperator,
    ConstructorExpressionNoDuplicateFeatureRedefinition,
    ConstructorExpressionResultFeatureRedefinition = "checkConstructorExpressionResultFeatureRedefinition",
    ConstructorExpressionOwnedFeatures,
    FeatureChainExpressionConformance,
    FeatureChainExpressionOperator,
    FeatureReferenceExpressionReferentIsFeature,
    FeatureReferenceExpressionResult,
    IndexExpressionOperator,
    InstantiationExpressionInstantiatedType,
    InstantiationExpressionResult,
    InvocationExpressionBehaviorBindingConnector = "checkInvocationExpressionBehaviorBindingConnector",
    InvocationExpressionInstantiatedType,
    InvocationExpressionNoDuplicateParameterRedefinition,
    InvocationExpressionOwnedFeatures,
    InvocationExpressionParameterRedefinition,
    MetadataAccessExpressionReferencedElement,
    SelectExpressionOperator,
    ExpressionResultExpressionMembership,
    ExpressionResultParameterMembership,
    FunctionResultExpressionMembership,
    FunctionResultParameterMembership,
    ViewDefinitionOnlyOneViewRendering,
    ViewUsageOnlyOneViewRendering,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: Code,
    pub severity: Severity,
    pub element: Handle,
    /// Index into Batch::documents(), including for generated elements.
    pub source: usize,
    /// Half-open byte range in this source. An element moved from another
    /// document retains its original span separately in Batch::span.
    pub span: Option<SourceSpan>,
    pub message: String,
}

/// Report every warning as an error. What is undecided stays so.
pub fn warnings_as_errors(findings: &mut [Diagnostic]) {
    for finding in findings {
        if finding.severity == Severity::Warning {
            finding.severity = Severity::Error;
        }
    }
}

/// Below this number of written elements more threads cost more than they give.
const SERIAL: usize = 1024;
/// Elements that one thread checks before it asks for more.
const PART: usize = 128;

/// An element with its document, an index into Batch::documents().
#[derive(Clone, Copy)]
struct Place {
    element: Handle,
    source: u32,
    /// Whether the element belongs to an implied relationship. An implied
    /// binding connector owns supporting relationships that need not be
    /// flagged themselves. They are outside the source tree.
    in_implied: bool,
}

/// What all checks read about the whole model.
struct Shared {
    /// The references without a target, by owner.
    unresolved: HashMap<Handle, usize>,
    anything: sysml_semantics::batch::queries::Anchor,
    implementations: values::Implementations,
    census: Census,
    successions: control::Successions,
    unit_factors: Option<Handle>,
}

/// One thread checks many elements in a row with the same state. What it keeps
/// is a fact of the model and never depends on what it has checked before.
struct Checks<'a> {
    batch: &'a Batch,
    names: &'a Names<'a>,
    unresolved: &'a HashMap<Handle, usize>,
    passed_names: &'a HashMap<Handle, usize>,
    parents: parents::Parents,
    implementations: &'a values::Implementations,
    /// The slots of all functions, ascending.
    functions: &'a [usize],
    values: values::Values,
    quantities: quantities::Quantities<'a>,
    anything: sysml_semantics::batch::queries::Anchor,
    source: usize,
    in_implied: bool,
    findings: Vec<Diagnostic>,
}

/// Check every source, libraries included. Walk documents in catalog
/// order, then containment preorder. A check that still needs a semantic
/// answer reports Undecided independently of any definite errors or
/// warnings on the same element.
pub fn validate(batch: &Batch) -> Result<Vec<Diagnostic>> {
    validate_documents(batch, |_| true)
}

/// Like [validate], but walk only the selected documents. The index
/// is that of [Batch::documents]. Their findings are the same.
pub fn validate_documents(
    batch: &Batch,
    selected: impl Fn(usize) -> bool,
) -> Result<Vec<Diagnostic>> {
    if !batch.is_bound() || batch.is_partially_expanded() {
        return Err(Error::Pending);
    }
    check_documents(batch, selected, Profile::from_env())
}

/// Check the model sources alone, after completing them and what they
/// depend on. The findings are those of validate() in these sources.
pub fn validate_model_sources(batch: &mut Batch) -> Result<Vec<Diagnostic>> {
    if !batch.is_bound() {
        return Err(Error::Pending);
    }
    let profile = Profile::from_env();
    let started = profile.start();
    batch.complete_model_sources()?;
    profile.report("validation_completion", started);
    let batch = &*batch;
    let selected = |index: usize| batch.documents()[index].source.role == SourceRole::Model;
    check_documents(batch, selected, profile)
}

fn check_documents(
    batch: &Batch,
    selected: impl Fn(usize) -> bool,
    profile: Profile,
) -> Result<Vec<Diagnostic>> {
    let started = profile.start();
    let _index = batch.index_names();
    let names = batch.names()?;
    let open = batch.references().iter().enumerate();
    let census = Census::new(batch);
    let shared = Shared {
        unresolved: open
            .filter(|(_, s)| s.target.is_none())
            .map(|(index, s)| (s.owner, index))
            .collect(),
        anything: defaults::classifier_anchor(batch, &["Base", "Anything"], Kind::Classifier)?,
        implementations: Default::default(),
        successions: control::successions(batch, &census)?,
        unit_factors: batch.unit_factors_role()?,
        census,
    };
    profile.report("validation_setup", started);
    let started = profile.start();
    let state = || Checks {
        batch,
        names: &names,
        unresolved: &shared.unresolved,
        passed_names: batch.passed_names(),
        parents: parents::Parents::default(),
        implementations: &shared.implementations,
        functions: &shared.census.functions,
        values: Default::default(),
        quantities: quantities::Quantities::new(batch),
        anything: shared.anything,
        source: 0,
        in_implied: false,
        findings: Vec::new(),
    };
    let written = batch.documents().iter().enumerate();
    let written = written.filter(|(index, _)| selected(*index));
    let threads = match written.map(|(_, doc)| doc.element_count()).sum() {
        0..SERIAL => 1,
        _ => sources::available(batch.thread_limit()),
    };
    let mut findings = Vec::new();
    if threads == 1 {
        let mut checks = state();
        walk(batch, &selected, |place| {
            check(batch, &mut checks, &shared, place)
        })?;
        findings = checks.findings;
    } else {
        let mut places = Vec::new();
        let listed = walk(batch, &selected, |place| {
            places.push(place);
            Ok(())
        });
        let parts = places.chunks(PART).collect();
        let check = |checks: &mut Checks, part: &[Place]| {
            let done = part
                .iter()
                .try_for_each(|&p| check(batch, checks, &shared, p));
            (std::mem::take(&mut checks.findings), done)
        };
        for (found, done) in sources::collect(parts, threads, state, check) {
            findings.extend(found);
            done?;
        }
        listed?;
    }
    passed::weaken_passed(batch, &mut findings)?;
    namespace::name_what_is_missing(batch, &mut findings)?;
    profile.report("validation_checks", started);
    Ok(findings)
}

/// Visit the elements in the order of the checks.
fn walk(
    batch: &Batch,
    selected: impl Fn(usize) -> bool,
    mut visit: impl FnMut(Place) -> Result<()>,
) -> Result<()> {
    let mut next = Vec::new();
    for (source, doc) in batch.documents().iter().enumerate() {
        if !selected(source) {
            continue;
        }
        next.push((doc.root, false));
        while let Some((element, in_implied)) = next.pop() {
            visit(Place {
                element,
                source: source as u32,
                in_implied,
            })?;
            let inside = in_implied || batch.is_required(element)?;
            next.extend(batch.children(element)?.iter().rev().map(|&c| (c, inside)));
        }
    }
    Ok(())
}

fn check(batch: &Batch, checks: &mut Checks, shared: &Shared, place: Place) -> Result<()> {
    let h = place.element;
    checks.source = place.source as usize;
    checks.in_implied = place.in_implied;
    let kind = batch.kind(h)?;
    checks.element(h, kind)?;
    if kind.is_a(Kind::Namespace) {
        checks.check_members(h, kind)?;
    }
    if kind.is_a(Kind::Type) {
        checks.type_relationships(h)?;
    }
    if kind.is_a(Kind::Expression) {
        checks.expression(h, kind)?;
    }
    if kind.is_a(Kind::Flow) || kind.is_a(Kind::FlowEnd) {
        checks.flow(h, kind)?;
    }
    if kind.is_a(Kind::OccurrenceDefinition) && batch.flag(h, Field::IsIndividual) {
        checks.individual_multiplicity(h)?;
    }
    if kind.is_a(Kind::Usage) {
        checks.usage(h, kind)?;
    }
    match kind {
        Kind::MultiplicityRange => checks.range(h)?,
        Kind::Redefinition
            if shared.unit_factors.is_some() && batch.node(h)?.target == shared.unit_factors =>
        {
            checks.unit_factors(h)?
        }
        Kind::ElementFilterMembership => checks.filter_type(h)?,
        Kind::OperatorExpression => {
            checks.operator_types(h)?;
            checks.quantity(h)?;
        }
        Kind::InvocationExpression => checks.quantity(h)?,
        Kind::TriggerInvocationExpression => checks.trigger_argument(h)?,
        _ => (),
    }
    checks.action(h, kind)?;
    checks.reference_target(h, kind)?;
    checks.passed_name(h)?;
    if kind.is_a(Kind::FeatureMembership) {
        checks.membership(h, kind)?;
    }
    if kind.is_a(Kind::ControlNode) {
        checks.control(h, kind, shared.successions.at(batch, h)?)?;
    }
    if kind.is_a(Kind::Specialization) {
        checks.specialization(h, &shared.census.conjugated)?;
    }
    if kind.is_a(Kind::Feature) {
        checks.feature(h)?;
    }
    if kind.is_a(Kind::Subsetting) {
        checks.subsetting(h)?;
        checks.subsetting_context(h)?;
        if kind == Kind::CrossSubsetting {
            checks.crossing(h)?;
        }
    }
    if kind.is_a(Kind::EndFeatureMembership) {
        checks.end_feature_member(h)?;
    }
    if kind.is_a(Kind::Import) {
        checks.import(h)?;
    }
    if kind.is_a(Kind::Definition) || kind.is_a(Kind::Usage) {
        checks.variation(h, kind)?;
    }
    if kind.is_a(Kind::VariantMembership) {
        checks.variant(h)?;
    }
    if kind.is_a(Kind::LibraryPackage)
        && batch.documents()[checks.source].source.role == SourceRole::Model
        && batch.flag(h, Field::IsStandard)
    {
        checks.report(
            h,
            Code::LibraryPackageNotStandard,
            Severity::Warning,
            "This model source declares a standard library package.",
        )?;
    }
    Ok(())
}

impl Checks<'_> {
    fn error(&mut self, element: Handle, code: Code, message: impl Into<String>) -> Result<()> {
        self.report(element, code, Severity::Error, message)
    }

    fn undecided(&mut self, element: Handle, code: Code, message: impl Into<String>) -> Result<()> {
        self.report(element, code, Severity::Undecided, message)
    }

    /// Report a rule that is violated, or one whose answer is open.
    fn decide(
        &mut self,
        element: Handle,
        code: Code,
        holds: Result<bool>,
        violated: impl Into<String>,
        open: &str,
    ) -> Result<()> {
        match known(holds)? {
            Some(true) => Ok(()),
            Some(false) => self.error(element, code, violated),
            None => self.undecided(element, code, open),
        }
    }

    fn report(
        &mut self,
        element: Handle,
        code: Code,
        severity: Severity,
        message: impl Into<String>,
    ) -> Result<()> {
        let doc = &self.batch.documents()[self.source];

        self.findings.push(Diagnostic {
            element,
            source: self.source,
            span: self
                .batch
                .span(element)?
                .filter(|_| doc.contains_slot(element)),
            code,
            severity,
            message: message.into(),
        });
        Ok(())
    }

    fn import(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        let node = b.node(h)?;
        let owner = node.parent.ok_or(Error::Missing)?;
        if b.parent(owner)?.is_none() && node.visibility != Visibility::Private {
            self.error(
                h,
                Code::ImportTopLevelVisibility,
                "An import at the document root must be private.",
            )?;
        }
        if node.kind.is_a(Kind::Expose) {
            if !b.flag(h, Field::IsImportAll) {
                self.error(
                    h,
                    Code::ExposeIsImportAll,
                    "An expose includes members of every visibility.",
                )?;
            }
            if node.visibility != Visibility::Protected {
                self.error(
                    h,
                    Code::ExposeVisibility,
                    "An expose requires protected visibility.",
                )?;
            }
            if b.kind(owner)? != Kind::ViewUsage {
                self.error(
                    h,
                    Code::ExposeOwningNamespace,
                    "Only a view usage can own an expose.",
                )?;
            }
        }
        Ok(())
    }
}
