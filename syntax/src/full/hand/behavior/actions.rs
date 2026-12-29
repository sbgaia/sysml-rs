use super::super::{expression::precedence, Mark};
use super::{behavior, Action, Parsed, Parser};

impl Parser<'_, '_> {
    pub(super) fn action_or_state_item(&mut self, state: bool) -> Parsed {
        let item = self.mark();
        let then = self.peek() == "then";
        if then {
            self.source_succession_member()?;
        }
        let member = self.mark();
        self.member_prefix()?;
        let keyword = self.nth(self.structural_keyword());
        if !then && self.behavior_definition_start() {
            self.behavior_definition()?;
            self.finish(member, "DefinitionMember")?;
            return self.finish(item, "NonBehaviorBodyItem");
        }
        if state && !then && matches!(self.peek(), "entry" | "do" | "exit" | "transition") {
            return self.state_member(member);
        }
        if !state && !then && matches!(self.peek(), "first" | "succession") {
            let start = self.mark();
            let named = self.eat("succession");
            if named {
                self.usage_declaration()?;
            }
            if self.eat("first") {
                let source = self.mark();
                if self.behavior_chain().is_some() && self.peek() == "if" {
                    self.guarded_target()?;
                    self.usage_body()?;
                    self.finish(start, "GuardedSuccession")?;
                    return self.finish(member, "GuardedSuccessionMember");
                }
                self.reset(source);
                if !named && self.qualified().is_some() && self.relationship_body().is_some() {
                    self.finish(member, "InitialNodeMember")?;
                    return self.action_targets();
                }
            }
            self.reset(item);
            return self.non_behavior_body_item();
        }
        let start = self.mark();
        let declaration = if state {
            None
        } else {
            self.action_node_head(keyword)
        };
        if let Some(decl) = declaration {
            self.action_node(start, decl)?;
            self.finish(member, "ActionNodeMember")?;
        } else if behavior(keyword).is_some()
            || matches!(
                keyword,
                "perform" | "not" | "assert" | "satisfy" | "exhibit" | "include"
            )
        {
            self.reset(start);
            self.behavioral_usage_element()?;
            self.finish(member, "BehaviorUsageMember")?;
        } else {
            self.reset(item);
            return self.non_behavior_body_item();
        }
        if state {
            self.state_targets()
        } else {
            self.finish(member, "ActionBehaviorMember")?;
            self.action_targets()
        }
    }

    // Keep a successful prefix so a nested value expression is parsed once.
    // The caller rolls back to the member or prefix on a miss.
    fn action_node_head(&mut self, keyword: &str) -> Option<Mark> {
        if matches!(keyword, "merge" | "decide" | "join" | "fork") {
            return Some(self.mark());
        }
        self.occurrence_usage_prefix()?;
        let decl = self.mark();
        if self.peek() == "action" {
            self.action_node_name()?;
            return node_keyword(self.peek()).then_some(decl);
        }
        if self.peek() != "send" && node_keyword(self.peek()) {
            return Some(decl);
        }
        // §8.2.2.17.4 allows ActionUsageDeclaration before send. The
        // named examples in §7.17.7 also use the explicit action keyword.
        self.usage_declaration()?;
        if self.send_after_value() {
            self.value_part()?;
        }
        if self.peek() != "send" {
            return None;
        }
        self.finish(decl, "ActionUsageDeclaration")?;
        Some(decl)
    }

    // A name and value may instead be an ordinary reference usage. Parsing the
    // value speculatively would reparse nested calculation bodies at each level.
    fn send_after_value(&self) -> bool {
        if !matches!(self.peek(), "=" | ":=" | "default") {
            return false;
        }
        let mut depth = 0;
        for token in &self.tokens[self.pos..] {
            match token.text {
                "{" => depth += 1,
                "}" if depth > 0 => depth -= 1,
                ";" | "}" if depth == 0 => break,
                "send" if depth == 0 => return true,
                _ => {}
            }
        }
        false
    }

    fn action_node(&mut self, start: Mark, decl: Mark) -> Parsed {
        let keyword = self.nth(self.structural_keyword());
        if matches!(keyword, "merge" | "decide" | "join" | "fork") {
            self.ref_prefix()?;
            self.eat("individual");
            let portion = self.mark();
            if self.eat("snapshot") || self.eat("timeslice") {
                self.finish(portion, "PortionKind")?;
            }
            self.sysml_extensions("UsageExtensionKeyword")?;
            self.finish(start, "ControlNodePrefix")?;
            self.expect(keyword)?;
            self.usage_declaration()?;
            self.behavior_body(Action)?;
            self.finish(
                start,
                match keyword {
                    "merge" => "MergeNode",
                    "decide" => "DecisionNode",
                    "join" => "JoinNode",
                    _ => "ForkNode",
                },
            )?;
            self.finish(start, "ControlNode")?;
        } else {
            let label = match self.peek() {
                "assign" => {
                    self.assignment_declaration(decl)?;
                    "AssignmentNode"
                }
                "send" => {
                    self.send_action(false)?;
                    "SendNode"
                }
                "accept" => {
                    self.accept_declaration(decl)?;
                    "AcceptNode"
                }
                "terminate" => {
                    self.bump()?;
                    self.optional_node_parameter(false)?;
                    "TerminateNode"
                }
                "if" | "loop" | "while" | "for" => {
                    self.finish(start, "ActionNodePrefix")?;
                    self.structured_action(start)?;
                    return self.finish(start, "ActionNode");
                }
                _ => return None,
            };
            self.behavior_body(Action)?;
            self.finish(start, label)?;
        }
        self.finish(start, "ActionNode")
    }

    pub(super) fn action_node_name(&mut self) -> Parsed {
        let start = self.mark();
        if self.eat("action") {
            self.usage_declaration()?;
            self.finish(start, "ActionNodeUsageDeclaration")?;
        }
        Some(())
    }

    fn structured_action(&mut self, start: Mark) -> Parsed {
        if self.eat("if") {
            self.expression_parameter()?;
            self.action_parameter()?;
            let alternative = self.mark();
            if self.eat("else") {
                let inner = self.mark();
                self.occurrence_usage_prefix()?;
                self.action_node_name()?;
                if self.peek() == "if" {
                    self.finish(inner, "ActionNodePrefix")?;
                    self.nested(|p| p.structured_action(inner))?;
                    self.finish(inner, "IfNodeParameterMember")?;
                } else if self.peek() == "{" {
                    self.reset(inner);
                    self.action_parameter()?;
                } else {
                    // "else target;" is a default succession on the entire if.
                    self.reset(alternative);
                }
            }
            self.finish(start, "IfNode")
        } else if self.eat("for") {
            let variable = self.mark();
            self.usage_declaration()?;
            self.finish(variable, "ForVariableDeclaration")?;
            self.finish(variable, "ForVariableDeclarationMember")?;
            self.expect("in")?;
            self.node_parameter()?;
            self.action_parameter()?;
            self.finish(start, "ForLoopNode")
        } else {
            if self.eat("while") {
                self.expression_parameter()?;
            } else {
                self.expect("loop")?;
                self.empty_parameter()?;
            }
            self.action_parameter()?;
            if self.eat("until") {
                self.expression_parameter()?;
                self.expect(";")?;
            }
            self.finish(start, "WhileLoopNode")
        }
    }

    fn action_parameter(&mut self) -> Parsed {
        let start = self.mark();
        if self.eat("action") {
            self.usage_declaration()?;
        }
        self.expect("{")?;
        self.behavior_items(Action)?;
        self.expect("}")?;
        self.finish(start, "ActionBodyParameter")?;
        self.finish(start, "ActionBodyParameterMember")
    }

    fn expression_parameter(&mut self) -> Parsed {
        let start = self.mark();
        self.expression()?;
        self.finish(start, "ExpressionParameterMember")
    }

    pub(super) fn empty_parameter(&mut self) -> Parsed {
        let start = self.mark();
        self.finish(start, "EmptyUsage")?;
        self.finish(start, "EmptyParameterMember")
    }

    pub(super) fn node_parameter(&mut self) -> Parsed {
        let start = self.mark();
        self.expression()?;
        self.finish(start, "FeatureBinding")?;
        self.finish(start, "NodeParameter")?;
        self.finish(start, "NodeParameterMember")
    }

    // Send and terminate may have either a body expression as a parameter
    // or an action body. A parameter must still leave a body (or a receiver).
    fn optional_node_parameter(&mut self, send: bool) -> Parsed {
        if self.peek() == ";" {
            return Some(());
        }
        if self.peek() != "{" {
            return self.node_parameter();
        }
        // A probe that recurses into every nested action body would retry
        // the same work at every level. Look beyond the closing brace first.
        let after = self.after_action_block()?;
        let next = self.nth(after);
        if matches!(next, ";" | "{") || (send && matches!(next, "via" | "to")) {
            return self.node_parameter();
        }
        if precedence(next).is_some()
            || matches!(next, "." | ".?" | "[" | "->")
            || (next == "#" && self.nth(after + 1) == "(")
        {
            let start = self.mark();
            if self.node_parameter().is_none()
                || !(matches!(self.peek(), "{" | ";")
                    || (send && matches!(self.peek(), "via" | "to")))
            {
                self.reset(start);
            }
        }
        Some(())
    }

    fn after_action_block(&self) -> Option<usize> {
        let mut depth = 0;
        for (i, t) in self.tokens[self.pos..].iter().enumerate() {
            match t.text {
                "{" => depth += 1,
                "}" if depth == 1 => return Some(i + 1),
                "}" => depth -= 1,
                _ => {}
            }
        }
        None
    }

    pub(super) fn send_action(&mut self, required: bool) -> Parsed {
        self.expect("send")?;
        if required {
            self.node_parameter()?;
        } else if matches!(self.peek(), "via" | "to") {
            self.empty_parameter()?;
        } else {
            self.optional_node_parameter(true)?;
        }
        let sender = self.mark();
        if self.eat("via") {
            self.node_parameter()?;
            if self.eat("to") {
                self.node_parameter()?;
            }
        } else if self.peek() == "to" {
            self.empty_parameter()?;
            self.bump()?;
            self.node_parameter()?;
        } else {
            return Some(());
        }
        self.finish(sender, "SenderReceiverPart")
    }

    pub(super) fn assignment_declaration(&mut self, decl: Mark) -> Parsed {
        self.expect("assign")?;
        let target = self.mark();
        self.assignment_target_binding()?;
        let feature = self.mark();
        for label in [
            "EmptyUsage",
            "TargetAccessedFeatureMember",
            "TargetFeature",
            "TargetFeatureMember",
        ] {
            self.finish(feature, label)?;
        }
        self.finish(target, "AssignmentTargetParameter")?;
        self.finish(target, "AssignmentTargetMember")?;
        self.behavior_chain()?;
        self.expect(":=")?;
        self.node_parameter()?;
        self.finish(decl, "AssignmentNodeDeclaration")
    }

    fn action_targets(&mut self) -> Parsed {
        loop {
            let member = self.mark();
            self.member_prefix()?;
            let start = self.mark();
            match self.peek() {
                "then" | "[" => {
                    if self.peek() == "[" {
                        self.sysml_multiplicity()?;
                    }
                    self.finish(start, "SourceEnd")?;
                    self.finish(start, "SourceEndMember")?;
                    if !self.eat("then") {
                        self.reset(member);
                        break;
                    }
                    if self.connector_end_member().is_none() || !matches!(self.peek(), ";" | "{") {
                        self.reset(member);
                        break;
                    }
                    self.finish(start, "TargetSuccession")?;
                }
                "if" => {
                    if self.guarded_target().is_none() {
                        self.reset(member);
                        break;
                    }
                    self.finish(start, "GuardedTargetSuccession")?;
                }
                "else" => {
                    self.empty_parameter()?;
                    self.bump()?;
                    self.transition_succession()?;
                    self.finish(start, "DefaultTargetSuccession")?;
                }
                _ => {
                    self.reset(member);
                    break;
                }
            }
            self.usage_body()?;
            self.finish(start, "ActionTargetSuccession")?;
            self.finish(member, "ActionTargetSuccessionMember")?;
        }
        Some(())
    }
}

fn node_keyword(keyword: &str) -> bool {
    matches!(
        keyword,
        "accept" | "assign" | "terminate" | "send" | "if" | "while" | "loop" | "for"
    )
}
