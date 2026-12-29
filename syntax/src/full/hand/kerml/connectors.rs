use super::{Parsed, Parser};
impl Parser<'_, '_> {
    pub(super) fn k_connector(&mut self, kind: &str) -> Parsed {
        if kind == "SuccessionFlow" {
            self.expect("flow")?;
        }
        let start = self.mark();
        let (intro, separator, label) = match kind {
            "BindingConnector" => ("of", "=", "BindingConnectorDeclaration"),
            "Succession" => ("first", "then", "SuccessionDeclaration"),
            "Connector" => ("from", "to", "ConnectorDeclaration"),
            _ => ("from", "to", "FlowDeclaration"),
        };
        let flow = label == "FlowDeclaration";
        // An unnamed connection starts directly with an end. A named one
        // can start with the same qualified name and multiplicity.
        self.eat("all");
        if self.k_end(flow).is_some() && self.eat(separator) {
            self.k_end(flow)?;
            if kind == "Connector" {
                self.finish(start, "BinaryConnectorDeclaration")?;
            }
            return self.finish(start, label);
        }
        self.reset(start);
        let bare_all =
            matches!(kind, "BindingConnector" | "Succession") && matches!(self.nth(1), ";" | "{");
        if !flow && self.peek() == "all" && (self.nth(1) == intro || bare_all) {
            self.bump()?;
        } else if !matches!(
            self.peek(),
            "(" | "{" | ";" | "from" | "first" | "of" | "=" | ":=" | "default"
        ) {
            self.k_declaration()?;
        }
        if flow {
            self.k_value()?;
            if self.eat("of") {
                self.k_payload()?;
            }
        }
        if self.eat(intro) {
            self.k_end(flow)?;
            self.expect(separator)?;
            self.k_end(flow)?;
            if kind == "Connector" {
                self.finish(start, "BinaryConnectorDeclaration")?;
            }
        } else if kind == "Connector" {
            if !self.eat("(") {
                return self.k_value();
            }
            self.k_end(false)?;
            self.expect(",")?;
            self.k_end(false)?;
            while self.eat(",") {
                self.k_end(false)?;
            }
            self.expect(")")?;
            self.finish(start, "NaryConnectorDeclaration")?;
        }
        self.finish(start, label)
    }

    fn k_payload(&mut self) -> Parsed {
        let start = self.mark();
        self.identification()?;
        let value = matches!(self.peek(), "=" | ":=" | "default");
        if value || self.k_specializations("PayloadFeatureSpecializationPart")? {
            self.k_value()?;
        } else {
            self.reset(start);
            if self.peek() == "[" {
                self.k_bounds(true)?;
                if self.at_name() || self.peek() == "$" {
                    self.k_general("OwnedFeatureTyping")?;
                }
            } else {
                self.k_general("OwnedFeatureTyping")?;
                if self.peek() == "[" {
                    self.k_bounds(true)?;
                }
            }
        }
        self.finish(start, "PayloadFeature")?;
        self.finish(start, "PayloadFeatureMember")
    }

    fn k_end(&mut self, flow: bool) -> Parsed {
        if flow {
            return self.k_flow_end();
        }
        let start = self.mark();
        if self.peek() == "[" {
            self.k_bounds(true)?;
            self.finish(start, "OwnedCrossMultiplicity")?;
            self.finish(start, "OwnedCrossMultiplicityMember")?;
        }
        if self.at_name() && matches!(self.nth(1), "::>" | "references") {
            self.name()?;
            self.bump()?;
        }
        self.k_general("OwnedReferenceSubsetting")?;
        self.finish(start, "ConnectorEnd")?;
        self.finish(start, "ConnectorEndMember")
    }

    fn k_flow_end(&mut self) -> Parsed {
        let start = self.mark();
        let mut count = 0;
        loop {
            let item = self.mark();
            self.qualified()?;
            if self.peek() != "." {
                self.reset(item);
                break;
            }
            self.finish(item, "OwnedFeatureChaining")?;
            self.bump()?;
            count += 1;
        }
        if count > 0 {
            if count == 1 {
                self.reset(start);
                self.qualified()?;
                self.expect(".")?;
            } else {
                self.finish(start, "FeatureChainPrefix")?;
            }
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
