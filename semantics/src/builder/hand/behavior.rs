//! SysML 8.2.2.17–26. Memberships own their declared elements. The body
//! productions add those memberships to the enclosing definition or usage.
use super::*;

macro_rules! member {
    ($kind:ident, $child:literal) => {
        create(Kind::$kind).steps(items![owned($child)])
    };
}

// All transitions have a source parameter and an owned succession.
macro_rules! transition {
    ($($extra:expr),*) => {
        create(Kind::TransitionUsage).steps(items![
            rel("EmptyParameterMember"), $($extra,)* rel("TransitionSuccessionMember")
        ])
    };
}

pub(super) fn binding(_entry: &str, label: &str) -> Option<Rule> {
    Some(match label {
        "UsageElement"
        | "OccurrenceUsageElement"
        | "BehaviorUsageElement"
        | "ActionBehaviorMember"
        | "ActionNode"
        | "ControlNode"
        | "ActionTargetSuccession"
        | "StateActionUsage"
        | "EffectBehaviorUsage" => delegate(),
        "OccurrenceUsageMember" => member!(FeatureMembership, "OccurrenceUsageElement"),
        "BehaviorUsageMember" => member!(FeatureMembership, "BehaviorUsageElement"),
        "ActionDefinition" => create(Kind::ActionDefinition),
        "ActionUsage" | "ActionBodyParameter" => create(Kind::ActionUsage),
        "ActionBody" | "CalculationBody" | "RequirementBody" => fragment(Kind::Type),
        "ActionBodyItem" => fragment(Kind::Type).steps(items![
            rel("InitialNodeMember"),
            rel("SourceSuccessionMember"),
            rel("ActionBehaviorMember"),
            rel("ActionTargetSuccessionMember"),
            rel("GuardedSuccessionMember"),
        ]),
        "NonBehaviorBodyItem" => unmapped().steps(items![
            rel("Import"),
            rel("AliasMember"),
            rel("DefinitionMember"),
            rel("VariantUsageMember"),
            rel("NonOccurrenceUsageMember"),
            rel("SourceSuccessionMember"),
            rel("StructureUsageMember"),
        ]),
        // The source of "first x;" names an existing feature. A KerML
        // FeatureMembership would instead own a new feature (8.3.3.1.6).
        "InitialNodeMember" => {
            create(Kind::Membership).refs(items![reference(Field::MemberElement, Kind::Element)])
        }
        "ActionNodeMember" => member!(FeatureMembership, "ActionNode"),
        "ActionTargetSuccessionMember" => member!(FeatureMembership, "ActionTargetSuccession"),
        "GuardedSuccessionMember" => member!(FeatureMembership, "GuardedSuccession"),
        "ActionUsageDeclaration" | "ActionNodePrefix" | "ActionNodeUsageDeclaration" => {
            fragment(Kind::ActionUsage)
        }
        "PerformActionUsage" | "StatePerformActionUsage" | "TransitionPerformActionUsage" => {
            create(Kind::PerformActionUsage)
        }
        "PerformActionUsageDeclaration" => {
            fragment(Kind::PerformActionUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "ControlNodePrefix" => fragment(Kind::OccurrenceUsage).steps(items![
            flag("individual", Field::IsIndividual),
            set("PortionKind", Field::PortionKind).keyword()
        ]),
        "PortionKind" => special(Op::Unconstructible),
        "MergeNode" => create(Kind::MergeNode).steps(items![flag("merge", Field::IsComposite)]),
        "DecisionNode" => {
            create(Kind::DecisionNode).steps(items![flag("decide", Field::IsComposite)])
        }
        "JoinNode" => create(Kind::JoinNode).steps(items![flag("join", Field::IsComposite)]),
        "ForkNode" => create(Kind::ForkNode).steps(items![flag("fork", Field::IsComposite)]),
        "SourceEndMember" => member!(EndFeatureMembership, "SourceEnd").empty(),
        "SourceEnd" => create(Kind::ReferenceUsage)
            .steps(items![rel("OwnedMultiplicity")])
            .empty(),
        "TargetSuccession" => create(Kind::SuccessionAsUsage)
            .steps(items![rel("SourceEndMember"), rel("ConnectorEndMember")]),
        "GuardedSuccession" => transition!(rel("FeatureChainMember"), rel("GuardExpressionMember")),
        "GuardedTargetSuccession" => transition!(rel("GuardExpressionMember")),
        "DefaultTargetSuccession" => transition!(),
        _ => {
            return action(label)
                .or_else(|| state(label))
                .or_else(|| requirement(label))
        }
    })
}

fn action(label: &str) -> Option<Rule> {
    Some(match label {
        "AcceptNode"
        | "StateAcceptActionUsage"
        | "TransitionAcceptActionUsage"
        | "TriggerAction" => create(Kind::AcceptActionUsage),
        "AcceptNodeDeclaration" => fragment(Kind::AcceptActionUsage),
        "AcceptParameterPart" => fragment(Kind::AcceptActionUsage).steps(items![
            rel("PayloadParameterMember"),
            rel("NodeParameterMember")
        ]),
        "PayloadParameterMember" => member!(ParameterMembership, "PayloadParameter"),
        "PayloadParameter" => create(Kind::ReferenceUsage),
        "Payload" => fragment(Kind::Feature)
            .steps(items![rel("OwnedFeatureTyping"), rel("OwnedMultiplicity")]),
        "PayloadFeatureSpecializationPart" => fragment(Kind::Feature),
        "TriggerValuePart" => fragment(Kind::Feature).steps(items![rel("TriggerFeatureValue")]),
        "TriggerFeatureValue" => member!(FeatureValue, "TriggerExpression"),
        "TriggerExpression" => create(Kind::TriggerInvocationExpression).steps(items![
            set("at", Field::Kind),
            set("after", Field::Kind),
            set("when", Field::Kind),
            rel("ArgumentMember"),
            rel("ArgumentExpressionMember"),
            rel("EmptyResultMember")
        ]),
        "SendNode" => create(Kind::SendActionUsage).steps(items![
            rel("NodeParameterMember"),
            rel("EmptyParameterMember")
        ]),
        "StateSendActionUsage" | "TransitionSendActionUsage" => create(Kind::SendActionUsage),
        "SendNodeDeclaration" => {
            fragment(Kind::SendActionUsage).steps(items![rel("NodeParameterMember")])
        }
        "SenderReceiverPart" => fragment(Kind::SendActionUsage).steps(items![
            rel("NodeParameterMember"),
            rel("EmptyParameterMember")
        ]),
        "NodeParameterMember" => member!(ParameterMembership, "NodeParameter"),
        "NodeParameter" => create(Kind::ReferenceUsage).steps(items![rel("FeatureBinding")]),
        "FeatureBinding" => member!(FeatureValue, "OwnedExpression"),
        "EmptyParameterMember" => member!(ParameterMembership, "EmptyUsage").empty(),
        "EmptyUsage" | "EmptySourceEnd" => create(Kind::ReferenceUsage).empty(),
        "AssignmentNode" | "StateAssignmentActionUsage" | "TransitionAssignmentActionUsage" => {
            create(Kind::AssignmentActionUsage)
        }
        "AssignmentNodeDeclaration" => fragment(Kind::ActionUsage).steps(items![
            rel("AssignmentTargetMember"),
            rel("FeatureChainMember"),
            rel("NodeParameterMember")
        ]),
        // 8.3.17.5 requires startingAt and its accessedFeature even for a
        // simple assignment with no explicit target expression.
        "AssignmentTargetMember" => {
            member!(ParameterMembership, "AssignmentTargetParameter").empty()
        }
        "AssignmentTargetParameter" => create(Kind::ReferenceUsage)
            .steps(items![
                rel("AssignmentTargetBinding"),
                rel("TargetFeatureMember")
            ])
            .empty(),
        "TargetFeatureMember" => member!(FeatureMembership, "TargetFeature").empty(),
        "TargetFeature" => create(Kind::ReferenceUsage)
            .steps(items![rel("TargetAccessedFeatureMember")])
            .empty(),
        "TargetAccessedFeatureMember" => member!(FeatureMembership, "EmptyUsage").empty(),
        "TerminateNode" => {
            create(Kind::TerminateActionUsage).steps(items![rel("NodeParameterMember")])
        }
        "IfNode" => create(Kind::IfActionUsage).steps(items![
            rel("ExpressionParameterMember"),
            rel("ActionBodyParameterMember"),
            rel("IfNodeParameterMember")
        ]),
        "ExpressionParameterMember" => member!(ParameterMembership, "OwnedExpression"),
        "ActionBodyParameterMember" => member!(ParameterMembership, "ActionBodyParameter"),
        "IfNodeParameterMember" => member!(ParameterMembership, "IfNode"),
        "WhileLoopNode" => create(Kind::WhileLoopActionUsage).steps(items![
            rel("ExpressionParameterMember"),
            rel("EmptyParameterMember"),
            rel("ActionBodyParameterMember")
        ]),
        "ForLoopNode" => create(Kind::ForLoopActionUsage).steps(items![
            rel("ForVariableDeclarationMember"),
            rel("NodeParameterMember"),
            rel("ActionBodyParameterMember")
        ]),
        // Even an unnamed loop variable is the first owned feature (§8.3.17.9).
        "ForVariableDeclarationMember" => {
            member!(FeatureMembership, "ForVariableDeclaration").empty()
        }
        "ForVariableDeclaration" => create(Kind::ReferenceUsage).empty(),
        _ => return None,
    })
}

fn state(label: &str) -> Option<Rule> {
    Some(match label {
        "StateDefinition" => create(Kind::StateDefinition),
        "StateUsage" => create(Kind::StateUsage),
        "StateDefBody" => {
            fragment(Kind::StateDefinition).steps(items![flag("parallel", Field::IsParallel)])
        }
        "StateUsageBody" => {
            fragment(Kind::StateUsage).steps(items![flag("parallel", Field::IsParallel)])
        }
        "StateBodyItem" => fragment(Kind::Type).steps(items![
            rel("SourceSuccessionMember"),
            rel("BehaviorUsageMember"),
            rel("TargetTransitionUsageMember"),
            rel("TransitionUsageMember"),
            rel("EntryActionMember"),
            rel("EntryTransitionMember"),
            rel("DoActionMember"),
            rel("ExitActionMember")
        ]),
        "EntryActionMember" | "DoActionMember" | "ExitActionMember" => {
            create(Kind::StateSubactionMembership).steps(items![
                set("entry", Field::Kind),
                set("do", Field::Kind),
                set("exit", Field::Kind),
                owned("StateActionUsage")
            ])
        }
        "EntryTransitionMember" => create(Kind::FeatureMembership).steps(items![
            owned("GuardedTargetSuccession"),
            owned("TransitionSuccession")
        ]),
        "EmptyActionUsage" => create(Kind::ActionUsage).empty(),
        "TransitionUsageMember" => member!(FeatureMembership, "TransitionUsage"),
        "TargetTransitionUsageMember" => member!(FeatureMembership, "TargetTransitionUsage"),
        "ExhibitStateUsage" => {
            create(Kind::ExhibitStateUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "TransitionUsage" => transition!(
            rel("FeatureChainMember"),
            rel("TriggerActionMember"),
            rel("GuardExpressionMember"),
            rel("EffectBehaviorMember")
        ),
        "TargetTransitionUsage" => transition!(
            rel("TriggerActionMember"),
            rel("GuardExpressionMember"),
            rel("EffectBehaviorMember")
        ),
        "TriggerActionMember" => member!(TransitionFeatureMembership, "TriggerAction")
            .actions(items![on("accept", Field::Kind, "trigger")]),
        "GuardExpressionMember" => member!(TransitionFeatureMembership, "OwnedExpression")
            .actions(items![on("if", Field::Kind, "guard")]),
        "EffectBehaviorMember" => member!(TransitionFeatureMembership, "EffectBehaviorUsage")
            .actions(items![on("do", Field::Kind, "effect")]),
        "TransitionSuccessionMember" => member!(OwningMembership, "TransitionSuccession"),
        "TransitionSuccession" => create(Kind::SuccessionAsUsage)
            .steps(items![rel("EmptyEndMember"), rel("ConnectorEndMember")]),
        "EmptyEndMember" => member!(EndFeatureMembership, "EmptySourceEnd").empty(),
        _ => return None,
    })
}

fn requirement(label: &str) -> Option<Rule> {
    Some(match label {
        "CalculationDefinition" => create(Kind::CalculationDefinition),
        "CalculationUsage" => create(Kind::CalculationUsage),
        "CalculationBodyPart" | "CaseBody" => {
            fragment(Kind::Type).steps(items![rel("ResultExpressionMember")])
        }
        "CalculationBodyItem" => fragment(Kind::Type).steps(items![rel("ReturnParameterMember")]),
        "ReturnParameterMember" => member!(ReturnParameterMembership, "UsageElement"),
        "ResultExpressionMember" => member!(ResultExpressionMembership, "OwnedExpression"),
        "ConstraintDefinition" => create(Kind::ConstraintDefinition),
        "ConstraintUsage" => create(Kind::ConstraintUsage),
        "ConstraintUsageDeclaration" => fragment(Kind::ConstraintUsage),
        "AssertConstraintUsage" => create(Kind::AssertConstraintUsage).steps(items![
            flag("not", Field::IsNegated),
            rel("OwnedReferenceSubsetting")
        ]),
        "RequirementDefinition" => create(Kind::RequirementDefinition),
        "RequirementUsage" | "ObjectiveRequirementUsage" => create(Kind::RequirementUsage),
        "RequirementBodyItem" => fragment(Kind::Type).steps(items![
            rel("SubjectMember"),
            rel("RequirementConstraintMember"),
            rel("FramedConcernMember"),
            rel("RequirementVerificationMember"),
            rel("ActorMember"),
            rel("StakeholderMember")
        ]),
        "SubjectMember" => member!(SubjectMembership, "SubjectUsage"),
        "SubjectUsage" => create(Kind::ReferenceUsage),
        "RequirementConstraintMember" => member!(
            RequirementConstraintMembership,
            "RequirementConstraintUsage"
        ),
        "RequirementKind" => fragment(Kind::RequirementConstraintMembership).actions(items![
            on("assume", Field::Kind, "assumption"),
            on("require", Field::Kind, "requirement")
        ]),
        "RequirementConstraintUsage" => {
            create(Kind::ConstraintUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "FramedConcernMember" => member!(FramedConcernMembership, "FramedConcernUsage"),
        "FramedConcernUsage" => {
            create(Kind::ConcernUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "ActorMember" => member!(ActorMembership, "ActorUsage"),
        "StakeholderMember" => member!(StakeholderMembership, "StakeholderUsage"),
        "ActorUsage" | "StakeholderUsage" => create(Kind::PartUsage),
        "SatisfyRequirementUsage" => create(Kind::SatisfyRequirementUsage).steps(items![
            flag("not", Field::IsNegated),
            rel("OwnedReferenceSubsetting"),
            rel("SatisfactionSubjectMember")
        ]),
        "SatisfactionSubjectMember" => member!(SubjectMembership, "SatisfactionParameter"),
        "SatisfactionParameter" => {
            create(Kind::ReferenceUsage).steps(items![rel("SatisfactionFeatureValue")])
        }
        "SatisfactionFeatureValue" => member!(FeatureValue, "SatisfactionReferenceExpression"),
        "SatisfactionReferenceExpression" => create(Kind::FeatureReferenceExpression)
            .steps(items![rel("FeatureChainMember")])
            .result(),
        "ConcernDefinition" => create(Kind::ConcernDefinition),
        "ConcernUsage" => create(Kind::ConcernUsage),
        "CaseDefinition" => create(Kind::CaseDefinition),
        "CaseUsage" => create(Kind::CaseUsage),
        "CaseBodyItem" => fragment(Kind::Type).steps(items![
            rel("SubjectMember"),
            rel("ActorMember"),
            rel("ObjectiveMember"),
            rel("ReturnParameterMember")
        ]),
        "ObjectiveMember" => member!(ObjectiveMembership, "ObjectiveRequirementUsage"),
        "AnalysisCaseDefinition" => create(Kind::AnalysisCaseDefinition),
        "AnalysisCaseUsage" => create(Kind::AnalysisCaseUsage),
        "VerificationCaseDefinition" => create(Kind::VerificationCaseDefinition),
        "VerificationCaseUsage" => create(Kind::VerificationCaseUsage),
        "RequirementVerificationMember" => member!(
            RequirementVerificationMembership,
            "RequirementVerificationUsage"
        )
        .actions(items![on("verify", Field::Kind, "requirement")]),
        "RequirementVerificationUsage" => {
            create(Kind::RequirementUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "UseCaseDefinition" => create(Kind::UseCaseDefinition),
        "UseCaseUsage" => create(Kind::UseCaseUsage),
        "IncludeUseCaseUsage" => {
            create(Kind::IncludeUseCaseUsage).steps(items![rel("OwnedReferenceSubsetting")])
        }
        "ViewpointDefinition" => create(Kind::ViewpointDefinition),
        "ViewpointUsage" => create(Kind::ViewpointUsage),
        _ => return None,
    })
}
