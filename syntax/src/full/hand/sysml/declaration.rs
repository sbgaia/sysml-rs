use super::{Parsed, Parser};

impl Parser<'_, '_> {
    pub(in super::super) fn definition_declaration(&mut self) -> Parsed {
        let start = self.mark();
        self.identification()?;
        let part = self.mark();
        if self.eat(":>") || self.eat("specializes") {
            loop {
                let name = self.mark();
                self.qualified()?;
                self.finish(name, "OwnedSubclassification")?;
                if !self.eat(",") {
                    break;
                }
            }
            self.finish(part, "SubclassificationPart")?;
        }
        self.finish(start, "DefinitionDeclaration")
    }

    pub(in super::super) fn usage_declaration(&mut self) -> Parsed {
        if !self.at_name() && self.peek() != "<" && !self.starts_specialization() {
            return Some(());
        }
        let start = self.mark();
        self.identification()?;
        self.feature_specialization_part()?;
        self.finish(start, "UsageDeclaration")
    }

    pub(in super::super) fn starts_specialization(&self) -> bool {
        matches!(
            self.peek(),
            ":" | "defined"
                | ":>"
                | "subsets"
                | ":>>"
                | "redefines"
                | "::>"
                | "references"
                | "crosses"
                | "=>"
                | "["
                | "ordered"
                | "nonunique"
        )
    }

    pub(in super::super) fn feature_specialization_part(&mut self) -> Parsed {
        self.feature_specialization_part_with_label("FeatureSpecializationPart")
    }

    pub(in super::super) fn feature_specialization_part_with_label(
        &mut self,
        label: &'static str,
    ) -> Parsed {
        if !self.starts_specialization() {
            return Some(());
        }
        let start = self.mark();
        let mut multiplicity = false;
        while self.starts_specialization() {
            if matches!(self.peek(), "[" | "ordered" | "nonunique") {
                if multiplicity {
                    return None;
                }
                multiplicity = true;
                let part = self.mark();
                if self.peek() == "[" {
                    self.sysml_multiplicity()?;
                }
                if self.eat("ordered") {
                    self.eat("nonunique");
                } else if self.eat("nonunique") {
                    self.eat("ordered");
                }
                self.finish(part, "MultiplicityPart")?;
            } else {
                self.sysml_specialization()?;
            }
        }
        self.finish(start, label)
    }

    pub(in super::super) fn sysml_specialization(&mut self) -> Parsed {
        let start = self.mark();
        match self.peek() {
            ":" | "defined" => {
                if !self.eat(":") {
                    self.expect("defined")?;
                    self.expect("by")?;
                }
                self.finish(start, "DEFINED_BY")?;
                self.sysml_typing()?;
                self.finish(start, "TypedBy")?;
                while self.eat(",") {
                    self.sysml_typing()?;
                }
                self.finish(start, "Typings")?;
            }
            ":>" | "subsets" | ":>>" | "redefines" => {
                let (owned, single, plural) = if matches!(self.peek(), ":>" | "subsets") {
                    ("OwnedSubsetting", "Subsets", "Subsettings")
                } else {
                    ("OwnedRedefinition", "Redefines", "Redefinitions")
                };
                self.bump()?;
                self.specialization_target(owned)?;
                self.finish(start, single)?;
                while self.eat(",") {
                    self.specialization_target(owned)?;
                }
                self.finish(start, plural)?;
            }
            "::>" | "references" => {
                self.bump()?;
                self.owned_reference_subsetting()?;
                self.finish(start, "References")?;
            }
            "crosses" | "=>" => {
                self.bump()?;
                self.specialization_target("OwnedCrossSubsetting")?;
                self.finish(start, "Crosses")?;
            }
            _ => return None,
        }
        self.finish(start, "FeatureSpecialization")
    }

    pub(in super::super) fn owned_reference_subsetting(&mut self) -> Parsed {
        self.specialization_target("OwnedReferenceSubsetting")
    }

    pub(in super::super) fn specialization_target(&mut self, label: &'static str) -> Parsed {
        let start = self.mark();
        self.qualified()?;
        while self.eat(".") {
            self.qualified()?;
        }
        self.finish(start, label)
    }

    fn sysml_typing(&mut self) -> Parsed {
        let start = self.mark();
        if self.eat("~") {
            self.qualified()?;
            self.finish(start, "ConjugatedPortTyping")?;
        } else {
            self.specialization_target("OwnedFeatureTyping")?;
        }
        self.finish(start, "FeatureTyping")
    }

    pub(in super::super) fn sysml_multiplicity(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("[")?;
        self.sysml_bound()?;
        if self.eat("..") {
            self.sysml_bound()?;
        }
        self.expect("]")?;
        self.finish(start, "MultiplicityBounds")?;
        self.finish(start, "OwnedMultiplicityRange")?;
        self.finish(start, "OwnedMultiplicity")
    }

    fn sysml_bound(&mut self) -> Parsed {
        let start = self.mark();
        if self.at_name() || self.peek() == "$" {
            self.feature_reference_expression()?;
        } else {
            self.literal_expression()?;
        }
        self.finish(start, "MultiplicityExpressionMember")
    }

    pub(in super::super) fn value_part(&mut self) -> Parsed {
        let start = self.mark();
        let default = self.eat("default");
        if !self.eat("=") && !self.eat(":=") && !default {
            return Some(());
        }
        self.expression()?;
        self.finish(start, "FeatureValue")?;
        self.finish(start, "ValuePart")
    }
}
