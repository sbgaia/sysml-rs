//! KerML 8.2.4 and 8.2.5. Declarations and body parts extend the enclosing
//! type. Memberships and relationships create records of their own.
use super::*;
use Field as F;
use Kind as K;

pub(super) fn binding(entry: &str, label: &str) -> Option<Rule> {
    if entry != "kerml" {
        return None;
    }
    Some(match label {
        "FeatureElement"
        | "FeatureMember"
        | "Multiplicity"
        | "OwnedRelatedElement"
        | "MetadataBodyElement" => delegate(),
        "TYPED_BY" => unmapped(),
        "RelationshipOwnedElement" => fragment(K::Relationship)
            .steps(items![owned("OwnedRelatedElement"), rel("OwnedAnnotation")]),
        "NamespaceFeatureMember" | "TypeFeatureMember" => {
            create(K::OwningMembership).steps(items![owned("FeatureElement")])
        }
        "OwnedFeatureMember" => create(K::FeatureMembership).steps(items![owned("FeatureElement")]),
        "ReturnFeatureMember" => {
            create(K::ReturnParameterMembership).steps(items![owned("FeatureElement")])
        }
        "Type" => create(K::Type),
        "Classifier" => create(K::Classifier),
        "DataType" => create(K::DataType),
        "Class" => create(K::Class),
        "Structure" => create(K::Structure),
        "Association" => create(K::Association),
        "AssociationStructure" => create(K::AssociationStructure),
        "Metaclass" => create(K::Metaclass),
        "Behavior" => create(K::Behavior),
        "Interaction" => create(K::Interaction),
        "Function" => create(K::Function),
        "Predicate" => create(K::Predicate),
        "TypePrefix" => fragment(K::Type).steps(items![
            flag("abstract", F::IsAbstract),
            rel("PrefixMetadataMember"),
        ]),
        "TypeDeclaration" => type_declaration(K::Type),
        "ClassifierDeclaration" => type_declaration(K::Classifier),
        "TypeRelationshipPart" | "TypeBody" | "FunctionBody" => fragment(K::Type),
        "TypeBodyElement" => fragment(K::Type).steps(items![
            rel("NonFeatureMember"),
            rel("FeatureMember"),
            rel("AliasMember"),
            rel("Import"),
        ]),
        "FunctionBodyPart" => fragment(K::Type).steps(items![
            rel("ReturnFeatureMember"),
            rel("ResultExpressionMember"),
        ]),
        "Feature" => create(K::Feature).steps(items![rel("PrefixMetadataMember")]),
        "Step" => create(K::Step),
        "Expression" => create(K::Expression),
        "BooleanExpression" => create(K::BooleanExpression),
        "Invariant" => create(K::Invariant).steps(items![flag("false", F::IsNegated)]),
        "EndFeaturePrefix" => {
            fragment(K::Feature).steps(items![flag("const", F::IsConstant), flag("end", F::IsEnd)])
        }
        "BasicFeaturePrefix" => fragment(K::Feature).steps(items![
            set("FeatureDirection", F::Direction).keyword(),
            flag("derived", F::IsDerived),
            flag("abstract", F::IsAbstract),
            flag("composite", F::IsComposite),
            flag("portion", F::IsPortion),
            flag("var", F::IsVariable),
            flag("const", F::IsConstant),
        ]),
        "FeaturePrefix" => fragment(K::Feature).steps(items![
            rel("OwnedCrossFeatureMember"),
            rel("PrefixMetadataMember"),
        ]),
        "FeatureIdentification" => fragment(K::Feature).steps(IDENTIFICATION),
        "FeatureDeclaration" => fragment(K::Feature).steps(items![flag("all", F::IsSufficient)]),
        "FeatureRelationshipPart" => fragment(K::Feature),
        "Connector" => create(K::Connector),
        "BindingConnector" => create(K::BindingConnector),
        "Succession" => create(K::Succession),
        "Flow" => create(K::Flow),
        "SuccessionFlow" => create(K::SuccessionFlow),
        "ConnectorDeclaration" => fragment(K::Connector),
        "BindingConnectorDeclaration" => binary_connector(K::BindingConnector),
        "SuccessionDeclaration" => binary_connector(K::Succession),
        "BinaryConnectorDeclaration" => binary_connector(K::Connector),
        "NaryConnectorDeclaration" => {
            fragment(K::Connector).steps(items![rel("ConnectorEndMember")])
        }
        "PayloadFeatureMember" => create(K::FeatureMembership)
            .steps(items![set("PayloadFeature", F::OwnedRelatedElement)]),
        "MultiplicitySubset" => create(K::Multiplicity),
        "MultiplicityRange" => create(K::MultiplicityRange),
        "PrefixMetadataFeature" => {
            create(K::MetadataFeature).steps(items![rel("OwnedFeatureTyping")])
        }
        "MetadataFeature" => {
            create(K::MetadataFeature).steps(items![rel("PrefixMetadataMember"), rel("Annotation")])
        }
        "MetadataFeatureDeclaration" => {
            fragment(K::MetadataFeature).steps(items![rel("OwnedFeatureTyping")])
        }
        "MetadataBodyFeatureMember" => create(K::FeatureMembership)
            .steps(items![set("MetadataBodyFeature", F::OwnedMemberFeature)]),
        "MetadataBodyFeature" => create(K::Feature).steps(items![rel("OwnedRedefinition")]),
        _ => return relationship(label),
    })
}

fn type_declaration(kind: Kind) -> Rule {
    fragment(kind).steps(items![
        flag("all", F::IsSufficient),
        rel("OwnedMultiplicity")
    ])
}

fn binary_connector(kind: Kind) -> Rule {
    fragment(kind).steps(items![
        flag("all", F::IsSufficient),
        rel("ConnectorEndMember")
    ])
}

// A simple endpoint is a reference. A dotted endpoint owns a feature
// chain and points the same typed field at that feature.
macro_rules! path_relationship {
    ($kind:ident, $expected:ident, $target:ident) => {
        create(K::$kind)
            .refs(items![reference(F::$target, K::$expected)])
            .endpoints(&["QualifiedName"])
            .chain(ChainEnd::Target, &[F::$target], &[])
    };
    ($kind:ident, $expected:ident, $source:ident, $target:ident) => {
        create(K::$kind)
            .refs(items![
                reference(F::$source, K::$expected),
                reference(F::$target, K::$expected)
            ])
            .endpoints(&["QualifiedName"])
            .chain(ChainEnd::Owned, &[F::$source, F::$target], &[])
    };
}

fn relationship(label: &str) -> Option<Rule> {
    Some(match label {
        "SpecializationPart" => fragment(K::Type).steps(items![rel("OwnedSpecialization")]),
        "SuperclassingPart" => fragment(K::Classifier).steps(items![rel("OwnedSubclassification")]),
        "ConjugationPart" => fragment(K::Type).steps(items![rel("OwnedConjugation")]),
        "DisjoiningPart" => fragment(K::Type).steps(items![rel("OwnedDisjoining")]),
        "UnioningPart" => fragment(K::Type).steps(items![rel("Unioning")]),
        "IntersectingPart" => fragment(K::Type).steps(items![rel("Intersecting")]),
        "DifferencingPart" => fragment(K::Type).steps(items![rel("Differencing")]),
        "InvertingPart" => fragment(K::Feature).steps(items![rel("OwnedFeatureInverting")]),
        "TypeFeaturingPart" => fragment(K::Feature).steps(items![rel("OwnedTypeFeaturing")]),
        "ChainingPart" => fragment(K::Feature).chain(ChainEnd::Element, &[], &[]),
        "GeneralType" => fragment(K::Specialization).chain(ChainEnd::Owned, &[F::General], &[]),
        "SpecificType" => fragment(K::Specialization).chain(ChainEnd::Owned, &[F::Specific], &[]),
        "Specialization" => create(K::Specialization)
            .refs(items![
                reference(F::Specific, K::Type),
                reference(F::General, K::Type)
            ])
            .endpoints(&["SpecificType", "GeneralType"]),
        "OwnedSpecialization" => create(K::Specialization)
            .refs(items![reference(F::General, K::Type)])
            .endpoints(&["GeneralType"]),
        "Subclassification" => create(K::Subclassification)
            .refs(items![
                reference(F::Subclassifier, K::Classifier),
                reference(F::Superclassifier, K::Classifier)
            ])
            .direct(),
        "Subsetting" => create(K::Subsetting)
            .refs(items![
                reference(F::SubsettingFeature, K::Feature),
                reference(F::SubsettedFeature, K::Feature)
            ])
            .endpoints(&["SpecificType", "GeneralType"]),
        "Redefinition" => create(K::Redefinition)
            .refs(items![
                reference(F::RedefiningFeature, K::Feature),
                reference(F::RedefinedFeature, K::Feature)
            ])
            .endpoints(&["SpecificType", "GeneralType"]),
        "Conjugation" => path_relationship!(Conjugation, Type, ConjugatedType, OriginalType),
        "OwnedConjugation" => path_relationship!(Conjugation, Type, OriginalType),
        "Disjoining" => path_relationship!(Disjoining, Type, TypeDisjoined, DisjoiningType),
        "OwnedDisjoining" => path_relationship!(Disjoining, Type, DisjoiningType),
        "Unioning" => path_relationship!(Unioning, Type, UnioningType),
        "Intersecting" => path_relationship!(Intersecting, Type, IntersectingType),
        "Differencing" => path_relationship!(Differencing, Type, DifferencingType),
        "FeatureInverting" => {
            path_relationship!(FeatureInverting, Feature, FeatureInverted, InvertingFeature)
        }
        "OwnedFeatureInverting" => path_relationship!(FeatureInverting, Feature, InvertingFeature),
        "TypeFeaturing" => create(K::TypeFeaturing)
            .refs(items![
                reference(F::FeatureOfType, K::Feature),
                reference(F::FeaturingType, K::Type)
            ])
            .direct(),
        "OwnedTypeFeaturing" => {
            create(K::TypeFeaturing).refs(items![reference(F::FeaturingType, K::Type)])
        }
        _ => return None,
    })
}
