//! KerML 8.2.3 and 8.2.5.12–13, SysML 8.2.2.2–6 and 8.2.2.27.
//! A membership owns its member. An alias instead records a reference.
//! Imports delegate to their target form before entering the relationship body.
use super::*;
use Field as F;
use Kind as K;

const EXPOSE: &[Action] = items![on("expose", F::Visibility, "protected")];
const PARTICIPANTS: &[Xref] = items![
    reference(F::Client, K::Element),
    reference(F::Client, K::Element),
    reference(F::Supplier, K::Element),
    reference(F::Supplier, K::Element),
];

pub(super) fn binding(entry: &str, label: &str) -> Option<Rule> {
    let sysml = entry == "sysml";
    Some(match label {
        "Identification" => fragment(K::Element).steps(IDENTIFICATION),
        "QualifiedName" => unmapped(),
        "VisibilityIndicator" => caller(),
        "MemberPrefix" => {
            fragment(K::Membership)
                .empty()
                .steps(items![set("VisibilityIndicator", F::Visibility).keyword()])
        }
        "RelationshipBody" if sysml => {
            fragment(K::Relationship).steps(items![rel("OwnedAnnotation")])
        }
        "RelationshipBody" => fragment(K::Relationship),
        "Dependency" => create(K::Dependency)
            .steps(items![rel("PrefixMetadataAnnotation")])
            .refs(PARTICIPANTS),
        "DependencyDeclaration" => unmapped(),
        "Annotation" => {
            create(K::Annotation).refs(items![reference(F::AnnotatedElement, K::Element)])
        }
        "OwnedAnnotation" => create(K::Annotation).steps(items![owned("AnnotatingElement")]),
        "Comment" | "Documentation" => {
            let kind = if label == "Comment" {
                K::Comment
            } else {
                K::Documentation
            };
            create(kind).steps(items![
                rel("Annotation"),
                set("STRING_VALUE", F::Locale),
                set("REGULAR_COMMENT", F::Body)
            ])
        }
        "TextualRepresentation" => create(K::TextualRepresentation).steps(items![
            set("STRING_VALUE", F::Language),
            set("REGULAR_COMMENT", F::Body)
        ]),
        "AnnotatingElement" | "DefinitionElement" | "MemberElement" | "NonFeatureElement"
        | "NamespaceMember" => delegate(),
        "RootNamespace" | "KermlRootNamespace" => create(K::Namespace).empty(),
        "Package" => create(K::Package).steps(items![rel("PrefixMetadataMember")]),
        "LibraryPackage" => create(K::LibraryPackage).steps(items![
            flag("standard", F::IsStandard),
            rel("PrefixMetadataMember")
        ]),
        "PackageDeclaration" => fragment(K::Package),
        "PackageBody" => fragment(K::Package).steps(items![rel("ElementFilterMember")]),
        "Namespace" => create(K::Namespace).steps(items![rel("PrefixMetadataMember")]),
        "NamespaceDeclaration" | "NamespaceBody" => fragment(K::Namespace),
        "NamespaceBodyElement" => fragment(K::Namespace).steps(items![
            rel("NamespaceMember"),
            rel("AliasMember"),
            rel("Import")
        ]),
        "PackageBodyElement" => fragment(K::Package).steps(items![
            rel("PackageMember"),
            rel("ElementFilterMember"),
            rel("AliasMember"),
            rel("Import")
        ]),
        "NonFeatureMember" => create(K::OwningMembership).steps(items![owned("MemberElement")]),
        "PackageMember" => create(K::OwningMembership).steps(items![
            owned("DefinitionElement"),
            set("UsageElement", F::OwnedRelatedElement)
        ]),
        "DefinitionMember" => create(K::OwningMembership).steps(items![owned("DefinitionElement")]),
        "DefinitionBodyItem" => fragment(K::Type).steps(items![
            rel("DefinitionMember"),
            rel("VariantUsageMember"),
            rel("NonOccurrenceUsageMember"),
            rel("SourceSuccessionMember"),
            rel("OccurrenceUsageMember"),
            rel("AliasMember"),
            rel("Import")
        ]),
        "AliasMember" => create(K::Membership)
            .steps(items![
                set("NAME", F::MemberShortName).name().when(&["<", ">"]),
                set("NAME", F::MemberName).name()
            ])
            .refs(items![reference(F::MemberElement, K::Element)]),
        "Import" => delegate().steps(items![
            set("VisibilityIndicator", F::Visibility).keyword(),
            flag("all", F::IsImportAll)
        ]),
        "ImportDeclaration" | "Expose" => delegate(),
        "FilterPackageImport" => delegate().actions(items![always(F::Visibility, "public")]),
        "MembershipExpose" | "MembershipImport" => {
            let kind = if label == "MembershipExpose" {
                K::MembershipExpose
            } else {
                K::MembershipImport
            };
            let member = create(kind)
                .steps(items![flag("**", F::IsRecursive)])
                .refs(items![reference(F::ImportedMembership, K::Membership)]);
            if label == "MembershipExpose" {
                member.actions(EXPOSE)
            } else {
                member
            }
        }
        "NamespaceExpose" | "NamespaceImport" | "NamespaceImportDirect" => {
            let kind = if label == "NamespaceExpose" {
                K::NamespaceExpose
            } else {
                K::NamespaceImport
            };
            let namespace = create(kind)
                .direct()
                .steps(items![
                    flag("**", F::IsRecursive),
                    set("FilterPackage", F::ImportedNamespace).owns()
                ])
                .refs(items![reference(F::ImportedNamespace, K::Namespace)]);
            if label == "NamespaceExpose" {
                namespace.actions(EXPOSE)
            } else {
                namespace
            }
        }
        "FilterPackage" => create(K::Package).steps(items![
            rel("FilterPackageImport"),
            rel("FilterPackageMember")
        ]),
        "ElementFilterMember" if !sysml => {
            create(K::ElementFilterMembership).steps(items![set("OwnedExpression", F::Condition)])
        }
        "FilterPackageMember" | "ElementFilterMember" => {
            create(K::ElementFilterMembership).steps(items![owned("OwnedExpression")])
        }
        "PrefixMetadataMember" => create(K::OwningMembership).steps(items![
            set("PrefixMetadataUsage", F::OwnedRelatedElement),
            owned("PrefixMetadataFeature")
        ]),
        "PrefixMetadataAnnotation" if sysml => {
            create(K::Annotation).steps(items![
                set("PrefixMetadataUsage", F::AnnotatingElement).owns()
            ])
        }
        "PrefixMetadataAnnotation" => {
            create(K::Annotation).steps(items![owned("PrefixMetadataFeature")])
        }
        "PrefixMetadataUsage" => create(K::MetadataUsage).steps(items![rel("OwnedFeatureTyping")]),
        "UsageExtensionKeyword" => fragment(K::Usage).steps(items![rel("PrefixMetadataMember")]),
        "MetadataUsage" => create(K::MetadataUsage).steps(items![rel("Annotation")]),
        "MetadataUsageDeclaration" => {
            fragment(K::MetadataUsage).steps(items![rel("OwnedFeatureTyping")])
        }
        "MetadataBody" if sysml => fragment(K::Type).steps(items![
            rel("DefinitionMember"),
            rel("MetadataBodyUsageMember"),
            rel("AliasMember"),
            rel("Import")
        ]),
        "MetadataBody" => fragment(K::Feature).steps(items![rel("MetadataBodyElement")]),
        "MetadataBodyUsageMember" => create(K::FeatureMembership)
            .steps(items![set("MetadataBodyUsage", F::OwnedMemberFeature)]),
        "MetadataBodyUsage" => create(K::ReferenceUsage).steps(items![rel("OwnedRedefinition")]),
        "OwnedRedefinition" | "OwnedFeatureTyping" => {
            let typing = label == "OwnedFeatureTyping";
            let declaration = if typing {
                create(K::FeatureTyping)
                    .refs(items![reference(F::Type, K::Type)])
                    .chain(ChainEnd::Target, &[F::Type], &[])
            } else {
                create(K::Redefinition)
                    .refs(items![reference(F::RedefinedFeature, K::Feature)])
                    .chain(ChainEnd::Target, &[F::RedefinedFeature], &[])
            };
            declaration.endpoints(if sysml {
                &["QualifiedName"]
            } else {
                &["GeneralType"]
            })
        }
        _ => return None,
    })
}
