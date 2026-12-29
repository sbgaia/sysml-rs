use super::{Parsed, Parser};

impl Parser<'_, '_> {
    pub(in super::super) fn connector_end_member(&mut self) -> Parsed {
        self.sysml_end(false)
    }

    fn sysml_end(&mut self, interface: bool) -> Parsed {
        let start = self.mark();
        if self.peek() == "[" {
            self.sysml_multiplicity()?;
            self.finish(start, "OwnedCrossMultiplicity")?;
            self.finish(start, "OwnedCrossMultiplicityMember")?;
        }
        if self.at_name() && matches!(self.nth(1), "::>" | "references") {
            self.bump()?;
            self.bump()?;
        }
        self.owned_reference_subsetting()?;
        if interface {
            self.finish(start, "InterfaceEnd")?;
            self.finish(start, "InterfaceEndMember")
        } else {
            self.finish(start, "ConnectorEnd")?;
            self.finish(start, "ConnectorEndMember")
        }
    }

    fn sysml_connector_part(&mut self, interface: bool) -> Parsed {
        let start = self.mark();
        if self.eat("(") {
            self.sysml_end(interface)?;
            self.expect(",")?;
            loop {
                self.sysml_end(interface)?;
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(")")?;
            self.finish(
                start,
                if interface {
                    "NaryInterfacePart"
                } else {
                    "NaryConnectorPart"
                },
            )?;
        } else {
            self.sysml_end(interface)?;
            self.expect("to")?;
            self.sysml_end(interface)?;
            self.finish(
                start,
                if interface {
                    "BinaryInterfacePart"
                } else {
                    "BinaryConnectorPart"
                },
            )?;
        }
        self.finish(
            start,
            if interface {
                "InterfacePart"
            } else {
                "ConnectorPart"
            },
        )
    }

    pub(super) fn connection_usage(&mut self) -> Parsed {
        let start = self.mark();
        self.occurrence_usage_prefix()?;
        let declaration = self.mark();
        let allocation = matches!(self.peek(), "allocate" | "allocation");
        if self.eat("interface") {
            let decl = self.mark();
            // Named, qualified and multiplicity-prefixed ends overlap
            // usage declarations until the first 'to'.
            if self.sysml_connector_part(true).is_none() {
                self.reset(decl);
                self.usage_declaration()?;
                self.value_part()?;
                if self.eat("connect") {
                    self.sysml_connector_part(true)?;
                }
            }
            self.finish(decl, "InterfaceUsageDeclaration")?;
            self.interface_body()?;
            return self.finish(start, "InterfaceUsage");
        }
        let named = self.eat(if allocation {
            "allocation"
        } else {
            "connection"
        });
        if named {
            self.usage_declaration()?;
            if !allocation {
                self.value_part()?;
            }
        }
        if self.eat(if allocation { "allocate" } else { "connect" }) {
            self.sysml_connector_part(false)?;
        } else if !named {
            return None;
        }
        if allocation {
            self.finish(declaration, "AllocationUsageDeclaration")?;
        }
        self.usage_body()?;
        self.finish(
            start,
            if allocation {
                "AllocationUsage"
            } else {
                "ConnectionUsage"
            },
        )
    }

    pub(super) fn binding_or_succession(&mut self) -> Parsed {
        let start = self.mark();
        self.usage_prefix()?;
        let binding = matches!(self.peek(), "bind" | "binding");
        if self.eat(if binding { "binding" } else { "succession" }) {
            self.usage_declaration()?;
        }
        self.expect(if binding { "bind" } else { "first" })?;
        self.connector_end_member()?;
        self.expect(if binding { "=" } else { "then" })?;
        self.connector_end_member()?;
        self.usage_body()?;
        self.finish(
            start,
            if binding {
                "BindingConnectorAsUsage"
            } else {
                "SuccessionAsUsage"
            },
        )
    }
}

impl Parser<'_, '_> {
    pub(super) fn flow_usage(&mut self) -> Parsed {
        let start = self.mark();
        self.occurrence_usage_prefix()?;
        let succession = self.eat("succession");
        let message = !succession && self.eat("message");
        if !message {
            self.expect("flow")?;
        }
        let decl = self.mark();
        let direct =
            self.peek() == "$" || (self.at_name() && matches!(self.nth(1), "." | "::" | "to"));
        if !direct {
            self.usage_declaration()?;
            self.value_part()?;
            if self.eat("of") {
                let payload = self.mark();
                self.payload()?;
                self.finish(payload, "PayloadFeature")?;
                self.finish(payload, "FlowPayloadFeatureMember")?;
            }
        }
        if direct || self.eat("from") {
            self.flow_endpoint(message)?;
            self.expect("to")?;
            self.flow_endpoint(message)?;
        }
        self.finish(
            decl,
            if message {
                "MessageDeclaration"
            } else {
                "FlowDeclaration"
            },
        )?;
        self.definition_body()?;
        self.finish(
            start,
            if message {
                "Message"
            } else if succession {
                "SuccessionFlowUsage"
            } else {
                "FlowUsage"
            },
        )
    }

    fn flow_endpoint(&mut self, message: bool) -> Parsed {
        let start = self.mark();
        if message {
            self.owned_reference_subsetting()?;
            self.finish(start, "MessageEvent")?;
            return self.finish(start, "MessageEventMember");
        }
        // Only a prefix of two or more features forms a FeatureChainPrefix.
        let mut dots = 0;
        let mut offset = 1;
        loop {
            match self.nth(offset) {
                "::" => offset += 2,
                "." => {
                    dots += 1;
                    offset += 2;
                }
                _ => break,
            }
        }
        for _ in 0..dots {
            let name = self.mark();
            self.qualified()?;
            if dots > 1 {
                self.finish(name, "OwnedFeatureChaining")?;
            }
            self.expect(".")?;
        }
        if dots > 1 {
            self.finish(start, "FeatureChainPrefix")?;
        }
        if dots > 0 {
            self.finish(start, "FlowEndSubsetting")?;
        }
        let feature = self.mark();
        self.qualified()?;
        self.finish(feature, "FlowFeatureRedefinition")?;
        self.finish(feature, "FlowFeature")?;
        self.finish(feature, "FlowFeatureMember")?;
        self.finish(start, "FlowEnd")?;
        self.finish(start, "FlowEndMember")
    }
}
