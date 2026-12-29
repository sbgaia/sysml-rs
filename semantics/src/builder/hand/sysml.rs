//! SysML §§8.2.2.6–16, 8.2.2.26–27 and shared KerML feature notation.
use super::*;

pub(super) fn binding(entry: &str, label: &str) -> Option<Rule> {
    use Field as F;
    use Kind as K;
    let sysml = entry == "sysml";
    Some(match label {
        // Declarations contribute to the enclosing element. A member, in
        // contrast, creates a relationship and owns the selected alternative.
        "Definition" | "DefinitionDeclaration" | "DefinitionPrefix" => fragment(K::Definition),
        "DefinitionBody" | "InterfaceBody" => fragment(K::Type),
        "Usage"
        | "UsagePrefix"
        | "UsageBody"
        | "UsageCompletion"
        | "UsageDeclaration"
        | "UnextendedUsagePrefix" => fragment(K::Usage),
        "BasicDefinitionPrefix" => fragment(K::Definition).steps(items![
            flag("abstract", F::IsAbstract),
            flag("variation", F::IsVariation),
        ]),
        "DefinitionExtensionKeyword" => {
            fragment(K::Definition).steps(items![rel("PrefixMetadataMember")])
        }
        "RefPrefix" => fragment(K::Usage).steps(items![
            set("FeatureDirection", F::Direction).keyword(),
            flag("derived", F::IsDerived),
            flag("abstract", F::IsAbstract),
            flag("variation", F::IsVariation),
            flag("constant", F::IsConstant),
        ]),
        "BasicUsagePrefix" => fragment(K::Usage).steps(items![flag("ref", F::IsReference)]),
        "EndUsagePrefix" => fragment(K::Usage).steps(items![
            flag("end", F::IsEnd),
            rel("OwnedCrossFeatureMember"),
        ]),
        "EndOccurrencePrefix" => {
            fragment(K::Usage).steps(items![flag("end", F::IsEnd), rel("EndCrossFeatureMember"),])
        }
        "OwnedCrossFeatureMember" => {
            create(K::OwningMembership).steps(items![owned("OwnedCrossFeature")])
        }
        "OwnedCrossFeature" => create(if sysml { K::ReferenceUsage } else { K::Feature }),
        "EndCrossFeatureMember" => {
            create(K::OwningMembership).steps(items![owned("EndCrossFeature")])
        }
        "EndCrossFeature" => create(K::ReferenceUsage)
            .steps(items![
                set("NAME", F::DeclaredName).name(),
                rel("OwnedMultiplicity")
            ])
            .actions(items![on("nonunique", F::IsUnique, "false")]),
        "OccurrenceDefinitionPrefix" => fragment(K::OccurrenceDefinition).steps(items![
            flag("individual", F::IsIndividual),
            rel("EmptyMultiplicityMember"),
        ]),
        "OccurrenceUsagePrefix" => fragment(K::OccurrenceUsage).steps(items![
            flag("individual", F::IsIndividual),
            set("PortionKind", F::PortionKind).keyword(),
        ]),
        "IndividualDefinition" => create(K::OccurrenceDefinition).steps(items![
            flag("individual", F::IsIndividual),
            rel("EmptyMultiplicityMember"),
        ]),
        "EmptyMultiplicityMember" => create(K::OwningMembership)
            .steps(items![owned("EmptyMultiplicity")])
            .empty(),
        "EmptyMultiplicity" => create(K::Multiplicity).empty(),
        "IndividualUsage" => {
            create(K::OccurrenceUsage).steps(items![flag("individual", F::IsIndividual)])
        }
        "PortionUsage" => create(K::OccurrenceUsage)
            .steps(items![
                flag("individual", F::IsIndividual),
                set("PortionKind", F::PortionKind).keyword(),
            ])
            .actions(items![always(F::IsPortion, "true")]),
        "EventOccurrenceUsage" => {
            create(K::EventOccurrenceUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "ReferenceUsage" => create(K::ReferenceUsage),
        "DefaultReferenceUsage" => create(K::ReferenceUsage).steps(items![flag("end", F::IsEnd)]),
        "VariantReference" => {
            create(K::ReferenceUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "VariantUsageMember" => create(K::VariantMembership)
            .steps(items![set("VariantUsageElement", F::OwnedVariantUsage)]),
        "VariantUsageElement"
        | "NonOccurrenceUsageElement"
        | "StructureUsageElement"
        | "InterfaceNonOccurrenceUsageElement"
        | "InterfaceOccurrenceUsageElement" => delegate(),
        "NonOccurrenceUsageMember" => {
            create(K::FeatureMembership).steps(items![owned("NonOccurrenceUsageElement")])
        }
        "StructureUsageMember" => {
            create(K::FeatureMembership).steps(items![owned("StructureUsageElement")])
        }
        "ExtendedDefinition" => create(K::Definition),
        "ExtendedUsage" => create(K::Usage),
        "MetadataDefinition" => {
            create(K::MetadataDefinition).steps(items![flag("abstract", F::IsAbstract)])
        }
        "AttributeDefinition" => create(K::AttributeDefinition),
        "AttributeUsage" => create(K::AttributeUsage),
        "EnumerationDefinition" => create(K::EnumerationDefinition),
        "EnumerationBody" => fragment(K::EnumerationDefinition).steps(items![
            rel("AnnotatingMember"),
            rel("EnumerationUsageMember"),
        ]),
        "AnnotatingMember" => create(K::OwningMembership).steps(items![owned("AnnotatingElement")]),
        "EnumerationUsageMember" => {
            create(K::VariantMembership).steps(items![owned("EnumeratedValue")])
        }
        "EnumeratedValue" | "EnumerationUsage" => create(K::EnumerationUsage),
        "OccurrenceDefinition" => create(K::OccurrenceDefinition),
        "OccurrenceUsage" => create(K::OccurrenceUsage),
        "ItemDefinition" => create(K::ItemDefinition),
        "ItemUsage" => create(K::ItemUsage),
        "PartDefinition" => create(K::PartDefinition),
        "PartUsage" => create(K::PartUsage),
        "PortDefinition" => {
            create(K::PortDefinition).steps(items![rel("ConjugatedPortDefinitionMember")])
        }
        "PortUsage" => create(K::PortUsage),
        "DefaultInterfaceEnd" => create(K::PortUsage).steps(items![flag("end", F::IsEnd)]),
        "ConjugatedPortDefinitionMember" => create(K::OwningMembership)
            .steps(items![owned("ConjugatedPortDefinition")])
            .empty(),
        "ConjugatedPortDefinition" => create(K::ConjugatedPortDefinition)
            .steps(items![rel("PortConjugation")])
            .empty(),
        "PortConjugation" => create(K::PortConjugation).empty(),
        // The text names the original port. The linker resolves it to
        // the nested conjugate (§8.2.2.12, note 2).
        "ConjugatedPortTyping" => create(K::ConjugatedPortTyping).refs(items![reference(
            F::ConjugatedPortDefinition,
            K::ConjugatedPortDefinition
        )]),
        "SourceSuccessionMember" => {
            create(K::FeatureMembership).steps(items![owned("SourceSuccession")])
        }
        "SourceSuccession" => create(K::SuccessionAsUsage)
            .steps(items![rel("SourceEndMember"), rel("EmptyTargetEndMember")])
            .empty(),
        "EmptyTargetEndMember" => create(K::EndFeatureMembership)
            .steps(items![owned("EmptyTargetEnd")])
            .empty(),
        "EmptyTargetEnd" => create(K::ReferenceUsage).empty(),
        "ViewDefinition" => create(K::ViewDefinition),
        "ViewUsage" => create(K::ViewUsage),
        "ViewDefinitionBody" => fragment(K::ViewDefinition),
        "ViewBody" => fragment(K::ViewUsage),
        "ViewDefinitionBodyItem" => fragment(K::ViewDefinition).steps(items![
            rel("ElementFilterMember"),
            rel("ViewRenderingMember")
        ]),
        "ViewBodyItem" => fragment(K::ViewUsage).steps(items![
            rel("ElementFilterMember"),
            rel("ViewRenderingMember"),
            rel("Expose")
        ]),
        "ViewRenderingMember" => {
            create(K::ViewRenderingMembership).steps(items![owned("ViewRenderingUsage")])
        }
        "ViewRenderingUsage" => {
            create(K::RenderingUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "RenderingDefinition" => create(K::RenderingDefinition),
        "RenderingUsage" => create(K::RenderingUsage),
        _ => return features(sysml, label).or_else(|| connections(sysml, label)),
    })
}

fn features(sysml: bool, label: &str) -> Option<Rule> {
    use Field as F;
    use Kind as K;
    Some(match label {
        "FeatureDirection" => caller(),
        "DEFINED_BY" => unmapped(),
        "SubclassificationPart" => {
            fragment(K::Classifier).steps(items![rel("OwnedSubclassification")])
        }
        "OwnedSubclassification" => {
            create(K::Subclassification).refs(items![reference(F::Superclassifier, K::Classifier)])
        }
        "FeatureSpecialization" | "FeatureSpecializationPart" => fragment(K::Feature),
        "TypedBy" | "Typings" if sysml => fragment(K::Feature).steps(items![rel("FeatureTyping")]),
        "TypedBy" | "Typings" => fragment(K::Feature).steps(items![rel("OwnedFeatureTyping")]),
        "FeatureTyping" if sysml => delegate(),
        "FeatureTyping" => create(K::FeatureTyping)
            .refs(items![
                reference(F::TypedFeature, K::Feature),
                reference(F::Type, K::Type)
            ])
            .endpoints(&["QualifiedName", "GeneralType"]),
        "Subsets" | "Subsettings" => fragment(K::Feature).steps(items![rel("OwnedSubsetting")]),
        "Redefines" | "Redefinitions" => {
            fragment(K::Feature).steps(items![rel("OwnedRedefinition")])
        }
        "References" => fragment(K::Feature).steps(items![rel("OwnedReferenceSubsetting")]),
        "Crosses" => fragment(K::Feature).steps(items![rel("OwnedCrossSubsetting")]),
        "OwnedSubsetting" | "OwnedReferenceSubsetting" | "OwnedCrossSubsetting" => {
            let (rule, writers): (_, &'static [Field]) = match label {
                "OwnedSubsetting" => (
                    create(K::Subsetting).refs(items![reference(F::SubsettedFeature, K::Feature)]),
                    &[F::SubsettedFeature],
                ),
                "OwnedReferenceSubsetting" => (
                    create(K::ReferenceSubsetting)
                        .refs(items![reference(F::ReferencedFeature, K::Feature)]),
                    &[F::ReferencedFeature],
                ),
                _ => (
                    create(K::CrossSubsetting)
                        .refs(items![reference(F::CrossedFeature, K::Feature)]),
                    &[F::CrossedFeature],
                ),
            };
            // In KerML the GeneralType child owns any feature chain.
            if sysml {
                rule.chain(ChainEnd::Target, writers, &[])
                    .endpoints(&["QualifiedName"])
            } else {
                rule.endpoints(&["GeneralType"])
            }
        }
        "OwnedFeatureChaining" => {
            create(K::FeatureChaining).refs(items![reference(F::ChainingFeature, K::Feature)])
        }
        "MultiplicityPart" => fragment(K::Feature)
            .steps(items![
                rel("OwnedMultiplicity"),
                flag("ordered", F::IsOrdered)
            ])
            .actions(items![on("nonunique", F::IsUnique, "false")]),
        "OwnedMultiplicity" => {
            create(K::OwningMembership).steps(items![owned("OwnedMultiplicityRange")])
        }
        "OwnedMultiplicityRange" => create(K::MultiplicityRange),
        "MultiplicityBounds" => {
            fragment(K::MultiplicityRange).steps(items![rel("MultiplicityExpressionMember")])
        }
        "MultiplicityExpressionMember" => create(K::OwningMembership).steps(items![
            owned("LiteralExpression"),
            owned("FeatureReferenceExpression")
        ]),
        "ValuePart" => fragment(K::Feature).steps(items![rel("FeatureValue")]),
        "FeatureValue" => create(K::FeatureValue).steps(items![
            flag(":=", F::IsInitial),
            flag("default", F::IsDefault),
            owned("OwnedExpression"),
        ]),
        _ => return None,
    })
}

fn connections(sysml: bool, label: &str) -> Option<Rule> {
    use Field as F;
    use Kind as K;
    Some(match label {
        "ConnectionDefinition" => create(K::ConnectionDefinition),
        "ConnectionUsage" => create(K::ConnectionUsage),
        "AllocationDefinition" => create(K::AllocationDefinition),
        "AllocationUsage" => create(K::AllocationUsage),
        "AllocationUsageDeclaration" => fragment(K::AllocationUsage),
        "ConnectorPart" => fragment(K::ConnectionUsage),
        "BinaryConnectorPart" | "NaryConnectorPart" => {
            fragment(K::ConnectionUsage).steps(items![rel("ConnectorEndMember")])
        }
        "BindingConnectorAsUsage" => {
            create(K::BindingConnectorAsUsage).steps(items![rel("ConnectorEndMember")])
        }
        "SuccessionAsUsage" => {
            create(K::SuccessionAsUsage).steps(items![rel("ConnectorEndMember")])
        }
        "ConnectorEndMember" => {
            create(K::EndFeatureMembership).steps(items![owned("ConnectorEnd")])
        }
        "InterfaceDefinition" => create(K::InterfaceDefinition),
        "InterfaceUsage" => create(K::InterfaceUsage),
        "InterfaceUsageDeclaration" | "InterfacePart" => fragment(K::InterfaceUsage),
        "BinaryInterfacePart" | "NaryInterfacePart" => {
            fragment(K::InterfaceUsage).steps(items![rel("InterfaceEndMember")])
        }
        "InterfaceEndMember" => {
            create(K::EndFeatureMembership).steps(items![owned("InterfaceEnd")])
        }
        "ConnectorEnd" | "InterfaceEnd" => {
            let kind = if label == "InterfaceEnd" {
                K::PortUsage
            } else if sysml {
                K::ReferenceUsage
            } else {
                K::Feature
            };
            create(kind).steps(items![
                rel("OwnedCrossMultiplicityMember"),
                set("NAME", F::DeclaredName).name(),
                rel("OwnedReferenceSubsetting")
            ])
        }
        "OwnedCrossMultiplicityMember" => {
            create(K::OwningMembership).steps(items![owned("OwnedCrossMultiplicity")])
        }
        "OwnedCrossMultiplicity" => create(K::Feature).steps(items![rel("OwnedMultiplicity")]),
        "InterfaceBodyItem" => fragment(K::Type).steps(items![
            rel("DefinitionMember"),
            rel("VariantUsageMember"),
            rel("InterfaceNonOccurrenceUsageMember"),
            rel("SourceSuccessionMember"),
            rel("InterfaceOccurrenceUsageMember"),
            rel("AliasMember"),
            rel("Import"),
        ]),
        "InterfaceNonOccurrenceUsageMember" => {
            create(K::FeatureMembership).steps(items![owned("InterfaceNonOccurrenceUsageElement")])
        }
        "InterfaceOccurrenceUsageMember" => {
            create(K::FeatureMembership).steps(items![owned("InterfaceOccurrenceUsageElement")])
        }
        "FlowDefinition" => create(K::FlowDefinition),
        "FlowUsage" => create(K::FlowUsage),
        "SuccessionFlowUsage" => create(K::SuccessionFlowUsage),
        "Message" => create(K::FlowUsage).actions(items![on("message", F::IsAbstract, "true")]),
        "MessageDeclaration" => fragment(K::FlowUsage).steps(items![
            rel("FlowPayloadFeatureMember"),
            rel("MessageEventMember")
        ]),
        "MessageEventMember" => create(K::ParameterMembership).steps(items![owned("MessageEvent")]),
        "MessageEvent" => {
            create(K::EventOccurrenceUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "FlowDeclaration" if sysml => fragment(K::FlowUsage).steps(items![
            rel("FlowPayloadFeatureMember"),
            rel("FlowEndMember")
        ]),
        "FlowDeclaration" => fragment(K::Flow).steps(items![
            rel("PayloadFeatureMember"),
            rel("FlowEndMember"),
            flag("all", F::IsSufficient)
        ]),
        "FlowPayloadFeatureMember" => {
            create(K::FeatureMembership).steps(items![owned("PayloadFeature")])
        }
        "PayloadFeature" if sysml => create(K::PayloadFeature),
        "PayloadFeature" => create(K::PayloadFeature)
            .steps(items![rel("OwnedFeatureTyping"), rel("OwnedMultiplicity")]),
        "FlowEndMember" => create(K::EndFeatureMembership).steps(items![owned("FlowEnd")]),
        "FlowEnd" => {
            create(K::FlowEnd).steps(items![rel("FlowEndSubsetting"), rel("FlowFeatureMember")])
        }
        "FlowEndSubsetting" => create(K::ReferenceSubsetting)
            .steps(items![
                set("FeatureChainPrefix", F::ReferencedFeature).owns()
            ])
            .refs(items![reference(F::ReferencedFeature, K::Feature)])
            .direct(),
        "FeatureChainPrefix" => create(K::Feature).steps(items![rel("OwnedFeatureChaining")]),
        "FlowFeatureMember" => create(K::FeatureMembership).steps(items![owned("FlowFeature")]),
        "FlowFeature" => create(if sysml { K::ReferenceUsage } else { K::Feature })
            .steps(items![rel("FlowFeatureRedefinition")]),
        "FlowFeatureRedefinition" => {
            create(K::Redefinition).refs(items![reference(F::RedefinedFeature, K::Feature)])
        }
        _ => return None,
    })
}
