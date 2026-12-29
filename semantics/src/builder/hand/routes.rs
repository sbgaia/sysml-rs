//! Relationship properties share storage through redefinition. Keep the
//! spelling used by a reference distinct from the narrower end it must fill.
use super::{Field, Kind};
use Field as F;
use Kind as K;

/// The metaclass and storage constraints on a named reference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReferenceRoute {
    pub expected: Kind,
    pub write: Field,
    pub write_kind: Kind,
    pub root: Field,
    /// From the most specific property to the underlying relationship end.
    pub aliases: &'static [Field],
    pub many: bool,
    pub computed: bool,
    pub membership: bool,
}

/// A membership's namespace and the source of a chain or set operation
/// come from containment. FeatureMembership narrows its namespace to Type.
pub(crate) fn source_owner(owner: Kind) -> Option<Kind> {
    match owner {
        K::Unioning | K::Intersecting | K::Differencing => Some(K::Type),
        K::FeatureChaining | K::ReferenceSubsetting | K::CrossSubsetting => Some(K::Feature),
        _ if owner.is_a(K::FeatureMembership) => Some(K::Type),
        _ if owner.is_a(K::Membership) || owner.is_a(K::Import) => Some(K::Namespace),
        _ => None,
    }
}

/// The most specific redefinition of OwningMembership::ownedMemberElement.
pub(crate) fn target_member(owner: Kind) -> Option<Kind> {
    Some(match owner {
        K::ActorMembership | K::StakeholderMembership => K::PartUsage,
        K::SubjectMembership | K::VariantMembership => K::Usage,
        K::ElementFilterMembership | K::ResultExpressionMembership | K::FeatureValue => {
            K::Expression
        }
        K::ObjectiveMembership | K::RequirementVerificationMembership => K::RequirementUsage,
        K::FramedConcernMembership => K::ConcernUsage,
        K::RequirementConstraintMembership => K::ConstraintUsage,
        K::StateSubactionMembership => K::ActionUsage,
        K::TransitionFeatureMembership => K::Step,
        K::ViewRenderingMembership => K::RenderingUsage,
        _ if owner.is_a(K::FeatureMembership) => K::Feature,
        K::OwningMembership => K::Element,
        _ => return None,
    })
}

pub(crate) fn source_end(owner: Kind) -> Option<(Field, Kind)> {
    Some(match owner {
        K::Relationship => (F::Source, K::Element),
        K::Dependency => (F::Client, K::Element),
        K::Conjugation | K::PortConjugation => (F::ConjugatedType, K::Type),
        K::Disjoining => (F::TypeDisjoined, K::Type),
        K::FeatureInverting => (F::FeatureInverted, K::Feature),
        K::TypeFeaturing => (F::FeatureOfType, K::Feature),
        K::Specialization => (F::Specific, K::Type),
        K::Subclassification => (F::Subclassifier, K::Classifier),
        K::FeatureTyping | K::ConjugatedPortTyping => (F::TypedFeature, K::Feature),
        K::Subsetting => (F::SubsettingFeature, K::Feature),
        K::Redefinition => (F::RedefiningFeature, K::Feature),
        _ => return None,
    })
}

pub(crate) fn target_end(owner: Kind) -> Option<(Field, Kind)> {
    Some(match owner {
        K::Relationship | K::Import | K::Expose => (F::Target, K::Element),
        K::Dependency => (F::Supplier, K::Element),
        K::Annotation => (F::AnnotatedElement, K::Element),
        K::Membership => (F::MemberElement, K::Element),
        K::MembershipImport | K::MembershipExpose => (F::ImportedMembership, K::Membership),
        K::NamespaceImport | K::NamespaceExpose => (F::ImportedNamespace, K::Namespace),
        K::Conjugation => (F::OriginalType, K::Type),
        K::PortConjugation => (F::OriginalPortDefinition, K::PortDefinition),
        K::Differencing => (F::DifferencingType, K::Type),
        K::Intersecting => (F::IntersectingType, K::Type),
        K::Unioning => (F::UnioningType, K::Type),
        K::Disjoining => (F::DisjoiningType, K::Type),
        K::FeatureChaining => (F::ChainingFeature, K::Feature),
        K::FeatureInverting => (F::InvertingFeature, K::Feature),
        K::TypeFeaturing => (F::FeaturingType, K::Type),
        K::Specialization => (F::General, K::Type),
        K::Subclassification => (F::Superclassifier, K::Classifier),
        K::FeatureTyping => (F::Type, K::Type),
        K::ConjugatedPortTyping => (F::ConjugatedPortDefinition, K::ConjugatedPortDefinition),
        K::Subsetting => (F::SubsettedFeature, K::Feature),
        K::CrossSubsetting => (F::CrossedFeature, K::Feature),
        K::ReferenceSubsetting => (F::ReferencedFeature, K::Feature),
        K::Redefinition => (F::RedefinedFeature, K::Feature),
        _ => return None,
    })
}

fn aliases(write: Field) -> &'static [Field] {
    use Field::*;
    match write {
        Client => &[Client, Source],
        Supplier => &[Supplier, Target],
        AnnotatedElement => &[AnnotatedElement, Target],
        MemberElement => &[MemberElement, Target],
        ImportedMembership => &[ImportedMembership, Target],
        ImportedNamespace => &[ImportedNamespace, Target],
        ConjugatedType => &[ConjugatedType, Source],
        OriginalType => &[OriginalType, Target],
        OriginalPortDefinition => &[OriginalPortDefinition, OriginalType, Target],
        DifferencingType => &[DifferencingType, Target],
        IntersectingType => &[IntersectingType, Target],
        UnioningType => &[UnioningType, Target],
        TypeDisjoined => &[TypeDisjoined, Source],
        DisjoiningType => &[DisjoiningType, Target],
        ChainingFeature => &[ChainingFeature, Target],
        FeatureInverted => &[FeatureInverted, Source],
        InvertingFeature => &[InvertingFeature, Target],
        FeatureOfType => &[FeatureOfType, Source],
        FeaturingType => &[FeaturingType, Target],
        Specific => &[Specific, Source],
        General => &[General, Target],
        Subclassifier => &[Subclassifier, Specific, Source],
        Superclassifier => &[Superclassifier, General, Target],
        TypedFeature => &[TypedFeature, Specific, Source],
        Type => &[Type, General, Target],
        ConjugatedPortDefinition => &[ConjugatedPortDefinition, Type, General, Target],
        SubsettingFeature => &[SubsettingFeature, Specific, Source],
        SubsettedFeature => &[SubsettedFeature, General, Target],
        RedefiningFeature => &[RedefiningFeature, SubsettingFeature, Specific, Source],
        RedefinedFeature => &[RedefinedFeature, SubsettedFeature, General, Target],
        ReferencedFeature => &[ReferencedFeature, SubsettedFeature, General, Target],
        CrossedFeature => &[CrossedFeature, SubsettedFeature, General, Target],
        _ => &[],
    }
}

/// Resolve a spelling against the relationship's actual ends. A qualified
/// name in an import of a membership denotes the membership itself.
pub fn reference_route(owner: Kind, site: Field) -> Option<ReferenceRoute> {
    // Source and target are storage keys. PortConjugation points back
    // to the containing port, so it has no named originalPortDefinition site.
    if matches!(site, F::Source | F::Target | F::OriginalPortDefinition) {
        return None;
    }
    let source = match owner {
        K::CrossSubsetting | K::ReferenceSubsetting => {
            Some((F::SubsettingFeature, K::Feature, true))
        }
        _ => source_end(owner).map(|(field, kind)| (field, kind, false)),
    };
    // The projected member still has the declared Element slot. Containment
    // checks the narrower member type before projecting it onto that slot.
    let target = target_end(owner)
        .map(|(field, kind)| (field, kind, false))
        .or_else(|| target_member(owner).map(|_| (F::MemberElement, K::Element, true)));
    let (write, write_kind, computed) = source
        .into_iter()
        .chain(target)
        .find(|&(field, _, _)| aliases(field).contains(&site))?;
    let aliases = aliases(write);
    let expected = match site {
        F::Specific | F::General | F::Type | F::OriginalType => K::Type,
        _ => write_kind,
    };
    Some(ReferenceRoute {
        expected,
        write,
        write_kind,
        root: *aliases.last()?,
        aliases,
        many: owner == K::Dependency,
        computed,
        membership: write == F::ImportedMembership,
    })
}
