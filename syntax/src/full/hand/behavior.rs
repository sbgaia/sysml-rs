//! SysML 8.2.2.17–26. Action and state bodies distinguish structural members
//! from behavioral members, even when their declarations have the same form.
use super::{Parsed, Parser};
mod actions;
mod states;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Body {
    Action,
    StateDef,
    State,
    Calculation,
    Requirement,
    Case,
}
use Body::*;

fn behavior(keyword: &str) -> Option<(&'static str, &'static str, Body)> {
    Some(match keyword {
        "action" => ("ActionDefinition", "ActionUsage", Action),
        "state" => ("StateDefinition", "StateUsage", State),
        "calc" => ("CalculationDefinition", "CalculationUsage", Calculation),
        "constraint" => ("ConstraintDefinition", "ConstraintUsage", Calculation),
        "requirement" => ("RequirementDefinition", "RequirementUsage", Requirement),
        "concern" => ("ConcernDefinition", "ConcernUsage", Requirement),
        "viewpoint" => ("ViewpointDefinition", "ViewpointUsage", Requirement),
        "case" => ("CaseDefinition", "CaseUsage", Case),
        "use" => ("UseCaseDefinition", "UseCaseUsage", Case),
        "analysis" => ("AnalysisCaseDefinition", "AnalysisCaseUsage", Case),
        "verification" => ("VerificationCaseDefinition", "VerificationCaseUsage", Case),
        _ => return None,
    })
}

impl Parser<'_, '_> {
    pub(super) fn behavioral_member(&mut self, package: bool) -> Parsed {
        let member = self.mark();
        self.member_prefix()?;
        let element = self.mark();
        let kind = if self.behavior_definition_start() {
            self.behavior_definition()?;
            "DefinitionMember"
        } else {
            self.behavioral_usage_element()?;
            self.finish(element, "OccurrenceUsageElement")?;
            if package {
                self.finish(element, "UsageElement")?;
            }
            "OccurrenceUsageMember"
        };
        if package {
            self.finish(member, "PackageMember")?;
            self.finish(member, "PackageBodyElement")
        } else {
            self.finish(member, kind)?;
            self.finish(member, "DefinitionBodyItem")
        }
    }

    pub(super) fn behavior_definition_start(&self) -> bool {
        let i = self.structural_keyword();
        let kind = self.nth(i);
        behavior(kind).is_some() && self.nth(i + if kind == "use" { 2 } else { 1 }) == "def"
    }

    pub(super) fn behavior_definition(&mut self) -> Parsed {
        let start = self.mark();
        self.occurrence_definition_prefix()?;
        let (label, _, body) = behavior(self.peek())?;
        if self.eat("use") {
            self.expect("case")?;
        } else {
            self.bump()?;
        }
        self.expect("def")?;
        self.definition_declaration()?;
        self.behavior_body(if body == State { StateDef } else { body })?;
        self.finish(start, label)?;
        self.finish(start, "DefinitionElement")
    }

    pub(super) fn behavioral_usage_element(&mut self) -> Parsed {
        let start = self.mark();
        self.occurrence_usage_prefix()?;
        let (label, body) = if let Some((_, label, body)) = behavior(self.peek()) {
            let action = matches!(self.peek(), "action" | "calc" | "state");
            if self.eat("use") {
                self.expect("case")?;
            } else {
                self.bump()?;
            }
            self.behavior_declaration(action)?;
            (label, body)
        } else if self.eat("perform") {
            self.perform_declaration()?;
            ("PerformActionUsage", Action)
        } else if self.eat("include") {
            self.behavior_reference("use")?;
            ("IncludeUseCaseUsage", Case)
        } else if self.eat("exhibit") {
            self.behavior_reference("state")?;
            ("ExhibitStateUsage", State)
        } else {
            let assert = self.eat("assert");
            if assert || self.nth(1) == "satisfy" {
                self.eat("not");
            }
            if self.eat("satisfy") {
                self.behavior_reference("requirement")?;
                if self.eat("by") {
                    let subject = self.mark();
                    self.behavior_chain()?;
                    for label in [
                        "SatisfactionReferenceExpression",
                        "SatisfactionFeatureValue",
                        "SatisfactionParameter",
                        "SatisfactionSubjectMember",
                    ] {
                        self.finish(subject, label)?;
                    }
                }
                ("SatisfyRequirementUsage", Requirement)
            } else if assert {
                if self.eat("constraint") {
                    self.behavior_declaration(false)?;
                } else {
                    self.behavior_subsetting()?;
                }
                ("AssertConstraintUsage", Calculation)
            } else {
                return None;
            }
        };
        self.behavior_body(body)?;
        self.finish(start, label)?;
        self.finish(start, "BehaviorUsageElement")
    }

    fn behavior_chain(&mut self) -> Parsed {
        self.specialization_target("FeatureChainMember")
    }

    fn perform_declaration(&mut self) -> Parsed {
        let start = self.mark();
        self.behavior_reference("action")?;
        self.finish(start, "PerformActionUsageDeclaration")
    }

    fn behavior_subsetting(&mut self) -> Parsed {
        self.owned_reference_subsetting()?;
        self.feature_specialization_part()
    }

    fn behavior_reference(&mut self, keyword: &str) -> Parsed {
        if self.eat(keyword) {
            if keyword == "use" {
                self.expect("case")?;
            }
            self.usage_declaration()?;
        } else {
            self.behavior_subsetting()?;
        }
        self.value_part()
    }

    fn behavior_declaration(&mut self, action: bool) -> Parsed {
        let start = self.mark();
        self.usage_declaration()?;
        self.value_part()?;
        self.finish(
            start,
            if action {
                "ActionUsageDeclaration"
            } else {
                "ConstraintUsageDeclaration"
            },
        )
    }

    fn behavior_body(&mut self, body: Body) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            if matches!(body, StateDef | State) {
                self.eat("parallel");
            }
            self.expect("{")?;
            if body == Calculation {
                self.calculation_body_part()?;
            } else {
                self.behavior_items(body)?;
            }
            self.expect("}")?;
        }
        self.finish(
            start,
            match body {
                Action => "ActionBody",
                StateDef => "StateDefBody",
                State => "StateUsageBody",
                Calculation => "CalculationBody",
                Requirement => "RequirementBody",
                Case => "CaseBody",
            },
        )
    }

    pub(super) fn calculation_body_part(&mut self) -> Parsed {
        self.behavior_items(Calculation)
    }

    fn behavior_items(&mut self, body: Body) -> Parsed {
        let part = self.mark();
        while self.peek() != "}" {
            let item = self.mark();
            if self.nested(|p| p.behavior_item(body)).is_none() {
                if !matches!(body, Case | Calculation) {
                    return None;
                }
                self.reset(item);
                self.member_prefix()?;
                self.nested(|p| p.expression())?;
                self.finish(item, "ResultExpressionMember")?;
                break;
            }
        }
        if body == Calculation {
            self.finish(part, "CalculationBodyPart")?;
        }
        Some(())
    }

    fn behavior_item(&mut self, body: Body) -> Parsed {
        let item = self.mark();
        self.member_prefix()?;
        match (body, self.peek()) {
            (Case | Calculation, "return") => {
                self.bump()?;
                self.usage_element()?;
                self.finish(item, "ReturnParameterMember")?;
            }
            (Case | Requirement, "subject" | "actor") | (Requirement, "stakeholder") => {
                let (usage, member) = match self.peek() {
                    "actor" => ("ActorUsage", "ActorMember"),
                    "subject" => ("SubjectUsage", "SubjectMember"),
                    _ => ("StakeholderUsage", "StakeholderMember"),
                };
                let start = self.mark();
                self.bump()?;
                self.sysml_extensions("UsageExtensionKeyword")?;
                self.usage()?;
                self.finish(start, usage)?;
                self.finish(item, member)?;
            }
            (Case, "objective") => {
                self.bump()?;
                let start = self.mark();
                self.sysml_extensions("UsageExtensionKeyword")?;
                self.behavior_declaration(false)?;
                self.behavior_body(Requirement)?;
                self.finish(start, "ObjectiveRequirementUsage")?;
                self.finish(item, "ObjectiveMember")?;
            }
            (Requirement, "verify" | "frame" | "require" | "assume") => {
                let (keyword, usage, member) = match self.peek() {
                    "verify" => (
                        "requirement",
                        "RequirementVerificationUsage",
                        "RequirementVerificationMember",
                    ),
                    "frame" => ("concern", "FramedConcernUsage", "FramedConcernMember"),
                    _ => (
                        "constraint",
                        "RequirementConstraintUsage",
                        "RequirementConstraintMember",
                    ),
                };
                let kind = self.mark();
                self.bump()?;
                if keyword == "constraint" {
                    self.finish(kind, "RequirementKind")?;
                }
                let start = self.mark();
                self.sysml_extensions("UsageExtensionKeyword")?;
                if self.eat(keyword) || self.pos != start.pos {
                    self.behavior_declaration(false)?;
                    self.behavior_body(if keyword == "constraint" {
                        Calculation
                    } else {
                        Requirement
                    })?;
                } else {
                    self.owned_reference_subsetting()?;
                    // Verification references take individual specializations (§8.2.2.24).
                    if keyword == "requirement" {
                        while self.starts_specialization() {
                            self.sysml_specialization()?;
                        }
                    } else {
                        self.feature_specialization_part()?;
                    }
                    self.behavior_body(Requirement)?;
                }
                self.finish(start, usage)?;
                self.finish(item, member)?;
            }
            _ => {
                self.reset(item);
                match body {
                    Requirement => self.sysml_member(false)?,
                    State | StateDef => {
                        self.action_or_state_item(true)?;
                        return self.finish(item, "StateBodyItem");
                    }
                    _ => {
                        self.action_or_state_item(false)?;
                        self.finish(item, "ActionBodyItem")?;
                        if body == Action {
                            return Some(());
                        }
                    }
                }
            }
        }
        self.finish(
            item,
            match body {
                Calculation => "CalculationBodyItem",
                Requirement => "RequirementBodyItem",
                Case => "CaseBodyItem",
                _ => return None,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{accepts, assert_nodes, assert_rejected, count, parse, texts};

    #[test]
    fn incomplete_behavior_fails_closed() {
        for source in [
            "action def A { perform ; }",
            "action a { accept a[1] after 1; }",
            "action a { accept a : when T via x; }",
            "action a { if ok {} else action c while x {} }",
            "action a { assign a[1] := y; }",
            "action a { assign x := ; }",
            "state def S { do send; }",
            "state def S { transition first a if ok then ; }",
            "constraint c { a + }",
            "requirement r { require constraint { true }",
        ] {
            assert_rejected("sysml", source);
        }
    }

    // Braces after send and terminate hold a value only when the statement
    // goes on after them. Each level has to decide this without parsing ahead.
    #[test]
    fn nested_parameter_or_action_body() {
        for (start, end, label) in [
            ("send {", "} action z;", "SendNode"),
            ("terminate {", "} action z;", "TerminateNode"),
            ("x = {", "};", "BodyExpression"),
            ("x = {", "} send x;", "SendNode"),
        ] {
            let source = format!(
                "action a {{ {} action x; {} }}",
                start.repeat(7),
                end.repeat(7)
            );
            let tree = parse("sysml", &source);
            assert_eq!(count(&tree, label), 7, "{source}");
            let innermost = texts(&tree, "ActionUsage");
            let innermost = innermost.iter().filter(|t| *t == "action x ;");
            assert_eq!(innermost.count(), 1, "{source}");
        }
    }

    #[test]
    fn cases_and_requirements() {
        assert_nodes(
            "sysml",
            "analysis def A; analysis a : A; case c; verification v; use case u;",
            &[
                ("AnalysisCaseDefinition", "analysis def A ;"),
                ("AnalysisCaseUsage", "analysis a : A ;"),
                ("CaseUsage", "case c ;"),
                ("VerificationCaseUsage", "verification v ;"),
                ("UseCaseUsage", "use case u ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "viewpoint def V; viewpoint v : V; concern def C; concern c : C;",
            &[
                ("ViewpointDefinition", "viewpoint def V ;"),
                ("ViewpointUsage", "viewpoint v : V ;"),
                ("ConcernDefinition", "concern def C ;"),
                ("ConcernUsage", "concern c : C ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "calc c { return x; x } constraint k { true }",
            &[
                ("ReturnParameterMember", "return x ;"),
                ("ResultExpressionMember", "x"),
                ("ResultExpressionMember", "true"),
            ],
        );
        assert_nodes(
            "sysml",
            "calc def C { return x: Real; a } constraint def D { x }",
            &[
                (
                    "CalculationDefinition",
                    "calc def C { return x : Real ; a }",
                ),
                ("ConstraintDefinition", "constraint def D { x }"),
            ],
        );
        assert_nodes(
            "sysml",
            "case def C { return ref result[0..1]; }",
            &[("ReturnParameterMember", "return ref result [ 0 .. 1 ] ;")],
        );
        assert_nodes(
            "sysml",
            "requirement R { subject x; require constraint { true } }",
            &[
                ("SubjectMember", "subject x ;"),
                ("RequirementConstraintMember", "require constraint { true }"),
            ],
        );
        assert_nodes(
            "sysml",
            "assert satisfy R by x; exhibit s; include U; assert constraint C;",
            &[
                ("SatisfyRequirementUsage", "assert satisfy R by x ;"),
                ("SatisfactionSubjectMember", "x"),
                ("ExhibitStateUsage", "exhibit s ;"),
                ("IncludeUseCaseUsage", "include U ;"),
                ("AssertConstraintUsage", "assert constraint C ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "use case def U { objective { verify R; } } requirement def R { assume X; require C; frame A; }",
            &[
                ("RequirementVerificationUsage", "R ;"),
                ("RequirementConstraintMember", "assume X ;"),
                ("RequirementConstraintMember", "require C ;"),
                ("FramedConcernMember", "frame A ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "verification def V { objective { verify R :>> parent; } }",
            &[
                ("ObjectiveMember", "objective { verify R :>> parent ; }"),
                ("RequirementVerificationMember", "verify R :>> parent ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "verification def V { objective #Mark { verify #Mark #Blue x; } }",
            &[
                (
                    "ObjectiveRequirementUsage",
                    "# Mark { verify # Mark # Blue x ; }",
                ),
                ("RequirementVerificationUsage", "# Mark # Blue x ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "requirement def R { actor #Mark a; stakeholder #Blue b; require #Mark #Blue c; frame #Mark concern e; }",
            &[
                ("ActorUsage", "actor # Mark a ;"),
                ("StakeholderUsage", "stakeholder # Blue b ;"),
                ("RequirementConstraintUsage", "# Mark # Blue c ;"),
                ("FramedConcernUsage", "# Mark concern e ;"),
            ],
        );
    }

    #[test]
    fn control_flow_between_actions() {
        assert_nodes(
            "sysml",
            "action a { join j; then fork f; if x {} else if y {} else {} }",
            &[
                ("JoinNode", "join j ;"),
                ("ForkNode", "fork f ;"),
                ("IfNode", "if x { } else if y { } else { }"),
                ("IfNode", "if y { } else { }"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { if cond action b {} else action c if x {} else #M if y {} }",
            &[
                ("ActionBodyParameter", "action b { }"),
                ("IfNode", "action c if x { } else # M if y { }"),
                ("IfNode", "# M if y { }"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { if x {} else b; if x {} else if y {} else [1] c; }",
            &[
                ("DefaultTargetSuccession", "else b"),
                ("IfNode", "if x { } else if y { }"),
                ("DefaultTargetSuccession", "else [ 1 ] c"),
            ],
        );
        assert_nodes(
            "sysml",
            "action def X { if a { send b; } else { perform y; } while x { } for i in xs { } }",
            &[
                ("IfNode", "if a { send b ; } else { perform y ; }"),
                ("WhileLoopNode", "while x { }"),
                ("ForLoopNode", "for i in xs { }"),
            ],
        );
        assert_nodes(
            "sysml",
            "action def X { private action init assign n := 0; then private action run while n < 3 { assign n := n + 1; then perform f; } }",
            &[
                ("AssignmentNode", "action init assign n := 0 ;"),
                (
                    "WhileLoopNode",
                    "action run while n < 3 { assign n := n + 1 ; then perform f ; }",
                ),
            ],
        );
        assert_nodes(
            "sysml",
            "action def Work { individual snapshot #Mark merge meet : Turn; }",
            &[(
                "MergeNode",
                "individual snapshot # Mark merge meet : Turn ;",
            )],
        );
        assert_nodes(
            "sysml",
            "action def A { first start; then action b; then done; }",
            &[
                ("InitialNodeMember", "first start ;"),
                ("ActionUsage", "action b ;"),
                ("TargetSuccession", "then done"),
            ],
        );
        assert_nodes(
            "sysml",
            "action A { action x; then [1] y; action z; [1] then y; then [1] action b; }",
            &[
                ("TargetSuccession", "then [ 1 ] y"),
                ("TargetSuccession", "[ 1 ] then y"),
                ("SourceSuccessionMember", "then [ 1 ]"),
            ],
        );
        assert_nodes(
            "sysml",
            "action def X { action x accept a: A via y; send x to y; assign x.y := 1; terminate; decide d; if x then y; else z; }",
            &[
                ("AcceptNode", "action x accept a : A via y ;"),
                ("AssignmentTargetBinding", "x"),
                ("TerminateNode", "terminate ;"),
                ("DecisionNode", "decide d ;"),
                ("GuardedTargetSuccession", "if x then y"),
                ("DefaultTargetSuccession", "else z"),
            ],
        );
    }

    #[test]
    fn action_parameters_and_members() {
        assert_nodes(
            "sysml",
            "action a { x = 1 send y; then z:T send y; then a[1] send x; }",
            &[
                ("SendNode", "x = 1 send y ;"),
                ("SendNode", "z : T send y ;"),
                ("SendNode", "a [ 1 ] send x ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { x send x to y; [1] send y; ordered send z; then y send; }",
            &[
                ("SendNode", "x send x to y ;"),
                ("SendNode", "[ 1 ] send y ;"),
                ("SendNode", "ordered send z ;"),
                ("SendNode", "y send ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { send {x} to y; terminate {x}; send {} then b; }",
            &[
                ("NodeParameter", "{ x }"),
                ("SenderReceiverPart", "to y"),
                ("TerminateNode", "terminate { x } ;"),
                ("SendNode", "send { }"),
                ("TargetSuccession", "then b"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { send { return x; }; terminate { action x; } }",
            &[
                ("NodeParameter", "{ return x ; }"),
                ("ActionBody", "{ action x ; }"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { x = abc {} send y; send {} [1] then b; send {x} + y; }",
            &[
                ("DefaultReferenceUsage", "x = abc { }"),
                ("SendNode", "send y ;"),
                ("TargetSuccession", "[ 1 ] then b"),
                ("NodeParameter", "{ x } + y"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { accept T[1]; accept [1] T; accept v[1] : T after 1; }",
            &[
                ("Payload", "T [ 1 ]"),
                ("Payload", "[ 1 ] T"),
                ("PayloadParameter", "v [ 1 ] : T after 1"),
                ("TriggerExpression", "after 1"),
            ],
        );
        assert_nodes(
            "sysml",
            "action def X { first start; then accept after 3 [s]; then done; }",
            &[("TriggerExpression", "after 3 [ s ]")],
        );
        assert_nodes(
            "sysml",
            "action a { accept sig after 10; action s send via this to x; public succession S first a if ok then b; }",
            &[
                ("PayloadParameter", "sig after 10"),
                ("SenderReceiverPart", "via this to x"),
                (
                    "GuardedSuccessionMember",
                    "public succession S first a if ok then b ;",
                ),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { assign (x).y := z; assign x.y[1].z := r; assign a->b().x := y; assign a.?{x}.z := y; }",
            &[
                ("AssignmentNode", "assign ( x ) . y := z ;"),
                ("AssignmentTargetBinding", "( x )"),
                ("AssignmentTargetBinding", "x . y [ 1 ]"),
                ("AssignmentTargetBinding", "a -> b ( )"),
                ("AssignmentTargetBinding", "a .? { x }"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { assign a#(1).b := b; assign x[1].y := z; }",
            &[
                ("AssignmentTargetBinding", "a # ( 1 )"),
                ("AssignmentTargetBinding", "x [ 1 ]"),
            ],
        );
        assert_nodes(
            "sysml",
            "action a { #refinement dependency x to y; }",
            &[("Dependency", "# refinement dependency x to y ;")],
        );
        assert_nodes(
            "sysml",
            "action def A { action b; in x: X; perform y; } action z;",
            &[
                ("DefaultReferenceUsage", "in x : X ;"),
                ("PerformActionUsage", "perform y ;"),
                ("ActionUsage", "action z ;"),
            ],
        );
    }

    #[test]
    fn states_and_transitions() {
        assert_nodes(
            "sysml",
            "part def X { action def A; action x; } state def S parallel { state Idle; }",
            &[
                ("ActionDefinition", "action def A ;"),
                ("StateDefBody", "parallel { state Idle ; }"),
            ],
        );
        assert_nodes(
            "sysml",
            "state s { entry send {x} to y; do action d send x; exit action x accept T; }",
            &[
                ("EntryActionMember", "entry send { x } to y ;"),
                ("DoActionMember", "do action d send x ;"),
                ("ExitActionMember", "exit action x accept T ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "state s { state A; transition A do action a accept T then B; transition A do send x then B; }",
            &[
                (
                    "TransitionUsage",
                    "transition A do action a accept T then B ;",
                ),
                ("TransitionAcceptActionUsage", "action a accept T"),
                ("TransitionSendActionUsage", "send x"),
            ],
        );
        assert_nodes(
            "sysml",
            "state s { transition A do action a { action x; } then B; transition A do then B; }",
            &[
                ("EffectBehaviorMember", "do action a { action x ; }"),
                ("EffectBehaviorMember", "do"),
                ("EmptyActionUsage", ""),
            ],
        );
        assert_nodes(
            "sysml",
            "state def S { state A; then state B; }",
            &[
                ("SourceSuccessionMember", "then"),
                ("StateUsage", "state B ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "state def S { entry; private then A; }",
            &[
                ("EntryActionMember", "entry ;"),
                ("EntryTransitionMember", "private then A ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "state def S { entry assign x := 0; then state A; accept X then B; state B; then A; }",
            &[
                ("StateAssignmentActionUsage", "assign x := 0 ;"),
                ("TargetTransitionUsage", "accept X then B ;"),
                ("TargetTransitionUsage", "then A ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "state def S { entry; then A; state A; accept X then B; state B { do y; exit action x; } transition first B if ok then A; }",
            &[
                ("EntryTransitionMember", "then A ;"),
                ("DoActionMember", "do y ;"),
                ("TransitionUsage", "transition first B if ok then A ;"),
                ("GuardExpressionMember", "if ok"),
            ],
        );
        assert_nodes(
            "sysml",
            "state def S { state A; transition T first A accept when x do assign y := z then B; }",
            &[
                ("TriggerExpression", "when x"),
                ("TransitionAssignmentActionUsage", "assign y := z"),
            ],
        );
    }

    // Small mistakes reach backtracking that complete models never take.
    #[test]
    fn mutated_behavior_is_parsed_or_rejected_cleanly() {
        const WORDS: &str = "ref action private x if else then entry send assign accept when ; { }
            ordered nonunique return state constraint not ( ) first : = to via by perform assert";
        for seed in [
            "action a { send x to y ; }",
            "action a { action x ; then y ; }",
            "action a { action x ; if ok then y ; else z ; }",
            "action a { accept a : T via x ; }",
            "action a { action x assign a . b := y ; }",
            "action a { if a { send b ; } }",
            "action a { then action x ; }",
            "state def S { entry ; then A ; state A ; accept X then B ; }",
            "state def S { state A ; transition first a if y do x then b ; }",
            "state def S { do action x ; }",
            "state def S { do send x ; }",
            "calc def C { return x : Real ; x }",
            "constraint c { x + y }",
            "requirement def R { require constraint c ; subject x ; }",
            "verification def V { objective { verify R ; } }",
            "assert satisfy R by x ;",
            "perform action a ;",
        ] {
            assert!(accepts("sysml", seed), "{seed}");
            let tokens: Vec<_> = seed.split_whitespace().collect();
            for i in 0..tokens.len() {
                let mut shorter = tokens.clone();
                shorter.remove(i);
                let shorter = shorter.join(" ");
                if !accepts("sysml", &shorter) {
                    assert_rejected("sysml", &shorter);
                }
                for word in WORDS.split_whitespace().chain(["[ 1 ]"]) {
                    let mut changed = tokens.clone();
                    changed[i] = word;
                    accepts("sysml", &changed.join(" "));
                    changed.insert(i + 1, tokens[i]);
                    accepts("sysml", &changed.join(" "));
                }
            }
        }
    }
}
