use super::super::Mark;
use super::{Action, Parsed, Parser};
impl Parser<'_, '_> {
    pub(super) fn state_member(&mut self, member: Mark) -> Parsed {
        let start = self.mark();
        if self.eat("transition") {
            let declaration = self.mark();
            self.usage_declaration()?;
            if !self.eat("first") {
                self.reset(declaration);
            }
            self.behavior_chain()?;
            self.empty_parameter()?;
            self.transition_tail()?;
            self.finish(start, "TransitionUsage")?;
            return self.finish(member, "TransitionUsageMember");
        }
        let label = match self.peek() {
            "entry" => "EntryActionMember",
            "do" => "DoActionMember",
            "exit" => "ExitActionMember",
            _ => return None,
        };
        self.bump()?;
        self.state_action(false)?;
        self.finish(member, label)?;
        if label == "EntryActionMember" {
            loop {
                let entry = self.mark();
                self.member_prefix()?;
                if self.eat("then") {
                    if self.transition_end().is_none() {
                        self.reset(entry);
                        break;
                    }
                } else if self.peek() == "if" {
                    let guard = self.mark();
                    self.guarded_target()?;
                    self.finish(guard, "GuardedTargetSuccession")?;
                } else {
                    self.reset(entry);
                    break;
                }
                self.expect(";")?;
                self.finish(entry, "EntryTransitionMember")?;
            }
        }
        Some(())
    }

    fn state_action(&mut self, effect: bool) -> Parsed {
        let start = self.mark();
        if (!effect && self.peek() == ";") || (effect && self.peek() == "then") {
            self.finish(start, "EmptyActionUsage")?;
            if !effect {
                self.bump()?;
            }
        } else {
            self.action_node_name()?;
            let (state_label, effect_label) = match self.peek() {
                "accept" => {
                    self.accept_declaration(start)?;
                    ("StateAcceptActionUsage", "TransitionAcceptActionUsage")
                }
                "assign" => {
                    self.assignment_declaration(start)?;
                    (
                        "StateAssignmentActionUsage",
                        "TransitionAssignmentActionUsage",
                    )
                }
                "send" => {
                    self.send_action(true)?;
                    self.finish(start, "SendNodeDeclaration")?;
                    ("StateSendActionUsage", "TransitionSendActionUsage")
                }
                _ => {
                    self.reset(start);
                    self.perform_declaration()?;
                    ("StatePerformActionUsage", "TransitionPerformActionUsage")
                }
            };
            if effect {
                if self.eat("{") {
                    self.behavior_items(Action)?;
                    self.expect("}")?;
                }
                self.finish(start, effect_label)?;
            } else {
                self.behavior_body(Action)?;
                self.finish(start, state_label)?;
            }
        }
        self.finish(
            start,
            if effect {
                "EffectBehaviorUsage"
            } else {
                "StateActionUsage"
            },
        )
    }

    pub(super) fn state_targets(&mut self) -> Parsed {
        loop {
            let member = self.mark();
            self.member_prefix()?;
            let start = self.mark();
            if !matches!(self.peek(), "if" | "then" | "accept")
                && !(self.peek() == "transition"
                    && matches!(self.nth(1), "if" | "then" | "accept" | "do"))
            {
                self.reset(member);
                break;
            }
            if self.eat("then") {
                let target = self.connector_end_member().is_some();
                self.reset(start);
                if !target {
                    self.reset(member);
                    break;
                }
            }
            self.empty_parameter()?;
            self.eat("transition");
            self.transition_tail()?;
            self.finish(start, "TargetTransitionUsage")?;
            self.finish(member, "TargetTransitionUsageMember")?;
        }
        Some(())
    }

    fn transition_tail(&mut self) -> Parsed {
        if self.peek() == "accept" {
            self.empty_parameter()?;
            let trigger = self.mark();
            self.bump()?;
            let action = self.mark();
            self.accept_parameter()?;
            self.finish(action, "TriggerAction")?;
            self.finish(trigger, "TriggerActionMember")?;
        }
        if self.peek() == "if" {
            self.guard_expression()?;
        }
        let effect = self.mark();
        if self.eat("do") {
            self.state_action(true)?;
            self.finish(effect, "EffectBehaviorMember")?;
        }
        self.expect("then")?;
        self.transition_succession()?;
        self.behavior_body(Action)
    }

    fn guard_expression(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("if")?;
        self.expression()?;
        self.finish(start, "GuardExpressionMember")
    }

    pub(super) fn guarded_target(&mut self) -> Parsed {
        self.empty_parameter()?;
        self.guard_expression()?;
        self.expect("then")?;
        self.transition_succession()
    }

    fn transition_end(&mut self) -> Parsed {
        let start = self.mark();
        self.finish(start, "EmptySourceEnd")?;
        self.finish(start, "EmptyEndMember")?;
        self.connector_end_member()?;
        self.finish(start, "TransitionSuccession")
    }

    pub(super) fn transition_succession(&mut self) -> Parsed {
        let start = self.mark();
        self.transition_end()?;
        self.finish(start, "TransitionSuccessionMember")
    }

    pub(super) fn accept_declaration(&mut self, decl: Mark) -> Parsed {
        self.expect("accept")?;
        self.accept_parameter()?;
        self.finish(decl, "AcceptNodeDeclaration")
    }

    fn accept_parameter(&mut self) -> Parsed {
        let start = self.mark();
        self.payload_or_trigger(true)?;
        self.finish(start, "PayloadParameter")?;
        self.finish(start, "PayloadParameterMember")?;
        if self.eat("via") {
            self.node_parameter()?;
        }
        self.finish(start, "AcceptParameterPart")
    }

    pub(in super::super) fn payload(&mut self) -> Parsed {
        self.payload_or_trigger(false)
    }

    fn payload_or_trigger(&mut self, allow_trigger: bool) -> Parsed {
        let start = self.mark();
        self.identification()?;
        let specialized = self.payload_specialization()?;
        if allow_trigger && matches!(self.peek(), "after" | "at" | "when") {
            return self.trigger_value();
        }
        if specialized {
            self.value_part()?;
        } else {
            self.reset(start);
            let before = self.peek() == "[";
            if before {
                self.sysml_multiplicity()?;
            }
            self.specialization_target("OwnedFeatureTyping")?;
            if !before && self.peek() == "[" {
                self.sysml_multiplicity()?;
            }
        }
        self.finish(start, "Payload")
    }

    fn trigger_value(&mut self) -> Parsed {
        let trigger = self.mark();
        let when = self.peek() == "when";
        self.bump()?;
        let argument = self.mark();
        self.expression()?;
        if when {
            for label in [
                "OwnedExpressionMember",
                "OwnedExpressionReference",
                "ArgumentExpressionValue",
                "ArgumentExpression",
                "ArgumentExpressionMember",
            ] {
                self.finish(argument, label)?;
            }
        } else {
            for label in ["ArgumentValue", "Argument", "ArgumentMember"] {
                self.finish(argument, label)?;
            }
        }
        let result = self.mark();
        self.finish(result, "EmptyFeature")?;
        self.finish(result, "EmptyResultMember")?;
        for label in [
            "TriggerExpression",
            "TriggerFeatureValue",
            "TriggerValuePart",
        ] {
            self.finish(trigger, label)?;
        }
        Some(())
    }

    // §8.2.2.16 requires at least one specialization, even when a
    // multiplicity comes first. A bare T[1] is a type and multiplicity.
    fn payload_specialization(&mut self) -> Option<bool> {
        let spec = self.mark();
        if self.peek() == "[" {
            self.sysml_multiplicity()?;
        }
        if self.eat("ordered") {
            self.eat("nonunique");
        } else if self.eat("nonunique") {
            self.eat("ordered");
        }

        let specialized = self.starts_specialization();
        self.reset(spec);
        if specialized {
            self.feature_specialization_part_with_label("PayloadFeatureSpecializationPart")?;
        }
        Some(specialized)
    }
}
