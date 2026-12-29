//! The fields a stored element can hold and the values they accept.
use crate::Kind;

macro_rules! fields {
    ($($field:ident = $index:literal => $name:literal,)+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
        #[repr(u8)]
        pub enum Field {
            $($field = $index,)+
        }

        impl Field {
            pub fn from_index(index: u8) -> Option<Self> {
                match index {
                    $($index => Some(Self::$field),)+
                    _ => None,
                }
            }

            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$field => $name,)+
                }
            }
        }
    };
}

// The library and model caches store fields as these numbers. Renumbering would
// change the meaning of cached bytes, so give a new field the next free number.
fields! {
    AnnotatedElement = 0 => "annotatedElement",
    AnnotatingElement = 1 => "annotatingElement",
    Body = 2 => "body",
    ChainingFeature = 3 => "chainingFeature",
    Client = 4 => "client",
    Condition = 5 => "condition",
    ConjugatedPortDefinition = 6 => "conjugatedPortDefinition",
    ConjugatedType = 7 => "conjugatedType",
    CrossedFeature = 8 => "crossedFeature",
    DeclaredName = 9 => "declaredName",
    DeclaredShortName = 10 => "declaredShortName",
    DifferencingType = 11 => "differencingType",
    Direction = 12 => "direction",
    DisjoiningType = 13 => "disjoiningType",
    FeatureInverted = 14 => "featureInverted",
    FeatureOfType = 15 => "featureOfType",
    FeaturingType = 16 => "featuringType",
    General = 17 => "general",
    ImportedMembership = 18 => "importedMembership",
    ImportedNamespace = 19 => "importedNamespace",
    IntersectingType = 20 => "intersectingType",
    InvertingFeature = 21 => "invertingFeature",
    IsAbstract = 22 => "isAbstract",
    IsComposite = 23 => "isComposite",
    IsConstant = 24 => "isConstant",
    IsDefault = 25 => "isDefault",
    IsDerived = 26 => "isDerived",
    IsEnd = 27 => "isEnd",
    IsImportAll = 28 => "isImportAll",
    IsIndividual = 29 => "isIndividual",
    IsInitial = 30 => "isInitial",
    IsNegated = 31 => "isNegated",
    IsOrdered = 32 => "isOrdered",
    IsParallel = 33 => "isParallel",
    IsPortion = 34 => "isPortion",
    IsRecursive = 35 => "isRecursive",
    IsReference = 36 => "isReference",
    IsStandard = 37 => "isStandard",
    IsSufficient = 38 => "isSufficient",
    IsUnique = 39 => "isUnique",
    IsVariable = 40 => "isVariable",
    IsVariation = 41 => "isVariation",
    Kind = 42 => "kind",
    Language = 43 => "language",
    Locale = 44 => "locale",
    MemberElement = 45 => "memberElement",
    MemberName = 46 => "memberName",
    MemberShortName = 47 => "memberShortName",
    Operator = 48 => "operator",
    OriginalPortDefinition = 49 => "originalPortDefinition",
    OriginalType = 50 => "originalType",
    OwnedFeatureMember = 51 => "ownedFeatureMember",
    OwnedMemberFeature = 52 => "ownedMemberFeature",
    OwnedMemberParameter = 53 => "ownedMemberParameter",
    OwnedRelatedElement = 54 => "ownedRelatedElement",
    OwnedRelationship = 55 => "ownedRelationship",
    OwnedVariantUsage = 56 => "ownedVariantUsage",
    PortionKind = 57 => "portionKind",
    RedefinedFeature = 58 => "redefinedFeature",
    RedefiningFeature = 59 => "redefiningFeature",
    ReferencedFeature = 60 => "referencedFeature",
    Specific = 61 => "specific",
    Subclassifier = 62 => "subclassifier",
    SubsettedFeature = 63 => "subsettedFeature",
    SubsettingFeature = 64 => "subsettingFeature",
    SuperClassifier = 65 => "superClassifier",
    Superclassifier = 66 => "superclassifier",
    Supplier = 67 => "supplier",
    Type = 68 => "type",
    TypeDisjoined = 69 => "typeDisjoined",
    TypedFeature = 70 => "typedFeature",
    UnioningType = 71 => "unioningType",
    Value = 72 => "value",
    Visibility = 73 => "visibility",
    AliasIds = 74 => "aliasIds",
    ElementId = 75 => "elementId",
    IsImplied = 76 => "isImplied",
    IsImpliedIncluded = 77 => "isImpliedIncluded",
    ReqId = 78 => "reqId",
    Source = 79 => "source",
    Target = 80 => "target",
}

/// Whether the field is another name for an element that the membership owns.
/// Such an element is stored under [`Field::OwnedRelatedElement`].
pub fn containment_alias(owner: Kind, field: Field) -> bool {
    let membership = match field {
        Field::Condition => Kind::ElementFilterMembership,
        Field::OwnedFeatureMember | Field::OwnedMemberFeature => Kind::FeatureMembership,
        Field::OwnedMemberParameter => Kind::ParameterMembership,
        Field::OwnedVariantUsage => Kind::VariantMembership,
        Field::Value => Kind::FeatureValue,
        _ => return false,
    };
    owner.is_a(membership)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scalar {
    Flag,
    Text,
    TextList,
    Integer,
    Real,
    /// One of the listed literals.
    Enum(&'static [&'static str]),
    /// A flag stored in another field, negated when the second value is true.
    Redirect(Field, bool),
}

/// The type of value the field holds on this kind of element. This is `None`
/// when the field does not apply or holds elements.
pub fn scalar(owner: Kind, field: Field) -> Option<Scalar> {
    let is = |kind| owner.is_a(kind);
    let (applies, scalar) = match field {
        Field::DeclaredName | Field::DeclaredShortName | Field::ElementId => {
            (is(Kind::Element), Scalar::Text)
        }
        Field::AliasIds => (is(Kind::Element), Scalar::TextList),
        Field::IsImpliedIncluded => (is(Kind::Element), Scalar::Flag),
        Field::IsImplied => (is(Kind::Relationship), Scalar::Flag),

        Field::MemberName | Field::MemberShortName => (is(Kind::Membership), Scalar::Text),
        Field::Visibility => (
            is(Kind::Membership) || is(Kind::Import),
            Scalar::Enum(&["private", "protected", "public"]),
        ),
        Field::IsImportAll | Field::IsRecursive => (is(Kind::Import), Scalar::Flag),
        Field::IsStandard => (is(Kind::LibraryPackage), Scalar::Flag),

        Field::Body => (
            is(Kind::Comment) || is(Kind::TextualRepresentation),
            Scalar::Text,
        ),
        Field::Locale => (is(Kind::Comment), Scalar::Text),
        Field::Language => (is(Kind::TextualRepresentation), Scalar::Text),

        Field::IsAbstract | Field::IsSufficient => (is(Kind::Type), Scalar::Flag),
        Field::IsComposite
        | Field::IsConstant
        | Field::IsDerived
        | Field::IsEnd
        | Field::IsOrdered
        | Field::IsPortion
        | Field::IsUnique
        | Field::IsVariable => (is(Kind::Feature), Scalar::Flag),
        Field::Direction => (is(Kind::Feature), Scalar::Enum(&["in", "inout", "out"])),
        // A usage is referential exactly when it is not composite.
        Field::IsReference => (is(Kind::Usage), Scalar::Redirect(Field::IsComposite, true)),
        Field::IsVariation => (is(Kind::Definition) || is(Kind::Usage), Scalar::Flag),

        Field::IsIndividual => (
            is(Kind::OccurrenceDefinition) || is(Kind::OccurrenceUsage),
            Scalar::Flag,
        ),
        Field::PortionKind => (
            is(Kind::OccurrenceUsage),
            Scalar::Enum(&["timeslice", "snapshot"]),
        ),
        Field::IsParallel => (
            is(Kind::StateDefinition) || is(Kind::StateUsage),
            Scalar::Flag,
        ),
        Field::ReqId => (
            is(Kind::RequirementDefinition) || is(Kind::RequirementUsage),
            Scalar::Text,
        ),

        Field::IsDefault | Field::IsInitial => (is(Kind::FeatureValue), Scalar::Flag),
        Field::IsNegated => (is(Kind::Invariant), Scalar::Flag),
        Field::Operator => (is(Kind::OperatorExpression), Scalar::Text),

        Field::Kind => return kind_literals(owner).map(Scalar::Enum),
        Field::Value => return literal_value(owner),
        _ => return None,
    };
    applies.then_some(scalar)
}

/// Several metaclasses have a `kind`, each with its own enumeration.
fn kind_literals(owner: Kind) -> Option<&'static [&'static str]> {
    if owner.is_a(Kind::RequirementConstraintMembership) {
        Some(&["assumption", "requirement"])
    } else if owner.is_a(Kind::StateSubactionMembership) {
        Some(&["entry", "do", "exit"])
    } else if owner.is_a(Kind::TransitionFeatureMembership) {
        Some(&["trigger", "guard", "effect"])
    } else if owner.is_a(Kind::TriggerInvocationExpression) {
        Some(&["when", "at", "after"])
    } else {
        None
    }
}

fn literal_value(owner: Kind) -> Option<Scalar> {
    if owner.is_a(Kind::LiteralBoolean) {
        Some(Scalar::Flag)
    } else if owner.is_a(Kind::LiteralInteger) {
        Some(Scalar::Integer)
    } else if owner.is_a(Kind::LiteralRational) {
        Some(Scalar::Real)
    } else if owner.is_a(Kind::LiteralString) {
        Some(Scalar::Text)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_and_names_round_trip() {
        for index in 0..=80 {
            let field = Field::from_index(index).unwrap();
            assert_eq!(field as u8, index);

            // A name is the variant with a lowercase first letter.
            let variant = format!("{field:?}");
            let (first, rest) = variant.split_at(1);
            assert_eq!(field.name(), first.to_ascii_lowercase() + rest);
        }
        assert_eq!(Field::from_index(81), None);
        assert_eq!(Field::from_index(u8::MAX), None);
    }

    #[test]
    fn cached_numbers_are_stable() {
        assert_eq!(Field::AnnotatedElement as u8, 0);
        assert_eq!(Field::Kind as u8, 42);
        assert_eq!(Field::Visibility as u8, 73);
        assert_eq!(Field::Target as u8, 80);
    }

    #[test]
    fn aliases_depend_on_the_membership() {
        let parameter = Kind::ReturnParameterMembership;
        assert!(containment_alias(parameter, Field::OwnedMemberParameter));
        assert!(containment_alias(parameter, Field::OwnedMemberFeature));
        assert!(!containment_alias(parameter, Field::OwnedVariantUsage));
        assert!(!containment_alias(parameter, Field::OwnedRelatedElement));

        // The value of a FeatureValue is an element, not a literal.
        assert!(containment_alias(Kind::FeatureValue, Field::Value));
        assert_eq!(scalar(Kind::FeatureValue, Field::Value), None);
        assert!(!containment_alias(Kind::LiteralInteger, Field::Value));
        assert_eq!(
            scalar(Kind::LiteralInteger, Field::Value),
            Some(Scalar::Integer)
        );
    }

    #[test]
    fn reference_is_stored_as_not_composite() {
        assert_eq!(
            scalar(Kind::PartUsage, Field::IsReference),
            Some(Scalar::Redirect(Field::IsComposite, true))
        );
        assert_eq!(scalar(Kind::Feature, Field::IsReference), None);
    }

    #[test]
    fn kind_literals_depend_on_the_owner() {
        assert_eq!(
            scalar(Kind::StateSubactionMembership, Field::Kind),
            Some(Scalar::Enum(&["entry", "do", "exit"]))
        );
        assert_eq!(
            scalar(Kind::TriggerInvocationExpression, Field::Kind),
            Some(Scalar::Enum(&["when", "at", "after"]))
        );
        assert_eq!(scalar(Kind::Membership, Field::Kind), None);
    }
}
