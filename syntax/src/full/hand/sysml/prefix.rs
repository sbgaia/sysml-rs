use super::{Parsed, Parser};

impl Parser<'_, '_> {
    pub(in super::super) fn structural_keyword(&self) -> usize {
        let mut i = 0;
        while matches!(
            self.nth(i),
            "private"
                | "protected"
                | "public"
                | "end"
                | "in"
                | "out"
                | "inout"
                | "derived"
                | "abstract"
                | "variation"
                | "constant"
                | "ref"
                | "individual"
                | "snapshot"
                | "timeslice"
        ) {
            i += 1;
        }
        if i > 0 && self.nth(i - 1) == "end" {
            let mut after = i;
            if self
                .tokens
                .get(self.pos + i)
                .is_some_and(|t| crate::words::is_name(self.sysml, t))
            {
                after += 1;
            }
            if self.nth(after) == "[" {
                while !matches!(self.nth(after), "" | "]" | ";" | "}") {
                    after += 1;
                }
                if self.nth(after) == "]" {
                    after += 1;
                }
            }
            while matches!(self.nth(after), "ordered" | "nonunique") {
                after += 1;
            }
            if self.nth(after) == "#" || super::usage_kind(self.nth(after)) {
                i = after;
            }
        }
        while self.nth(i) == "#" {
            i += 2;
            while matches!(self.nth(i), "::" | ".") {
                i += 2;
            }
        }
        i
    }

    pub(in super::super) fn sysml_extensions(&mut self, label: &'static str) -> Parsed {
        while self.peek() == "#" {
            let start = self.mark();
            self.bump()?;
            let name = self.mark();
            self.specialization_target("OwnedFeatureTyping")?;
            self.finish(name, "PrefixMetadataUsage")?;
            self.finish(start, "PrefixMetadataMember")?;
            self.finish(start, label)?;
        }
        Some(())
    }

    pub(super) fn basic_definition_prefix(&mut self) -> Parsed {
        let start = self.mark();
        if self.eat("abstract") || self.eat("variation") {
            self.finish(start, "BasicDefinitionPrefix")?;
        }
        Some(())
    }

    pub(in super::super) fn definition_prefix(&mut self) -> Parsed {
        let start = self.mark();
        self.basic_definition_prefix()?;
        self.sysml_extensions("DefinitionExtensionKeyword")?;
        self.finish(start, "DefinitionPrefix")
    }

    pub(in super::super) fn occurrence_definition_prefix(&mut self) -> Parsed {
        let start = self.mark();
        self.basic_definition_prefix()?;
        if self.eat("individual") {
            let empty = self.mark();
            self.finish(empty, "EmptyMultiplicity")?;
            self.finish(empty, "EmptyMultiplicityMember")?;
        }
        self.sysml_extensions("DefinitionExtensionKeyword")?;
        self.finish(start, "OccurrenceDefinitionPrefix")
    }

    pub(in super::super) fn ref_prefix(&mut self) -> Parsed {
        let start = self.mark();
        if self.eat("in") || self.eat("out") || self.eat("inout") {
            self.finish(start, "FeatureDirection")?;
        }
        self.eat("derived");
        if !self.eat("abstract") {
            self.eat("variation");
        }
        self.eat("constant");
        self.finish(start, "RefPrefix")
    }

    pub(in super::super) fn basic_usage_prefix(&mut self) -> Parsed {
        let start = self.mark();
        self.ref_prefix()?;
        self.eat("ref");
        self.finish(start, "BasicUsagePrefix")
    }

    pub(in super::super) fn occurrence_usage_prefix(&mut self) -> Parsed {
        let start = self.mark();
        if self.peek() == "end"
            && matches!(
                self.nth(1),
                "in" | "out"
                    | "inout"
                    | "abstract"
                    | "variation"
                    | "derived"
                    | "constant"
                    | "ref"
                    | "ordered"
                    | "nonunique"
            )
        {
            self.end_usage_prefix()?;
        } else if self.eat("end") {
            if self.at_name() || self.peek() == "[" {
                let cross = self.mark();
                if self.at_name() {
                    self.name()?;
                }
                if self.peek() == "[" {
                    self.sysml_multiplicity()?;
                }
                // The short cross-feature form supports nonunique. Ordering
                // belongs to the full UsageDeclaration below.
                self.eat("nonunique");
                self.finish(cross, "EndCrossFeature")?;
                self.finish(cross, "EndCrossFeatureMember")?;
            }
            if self.peek() == "<" || self.starts_specialization() {
                self.reset(start);
                self.end_usage_prefix()?;
            } else {
                self.finish(start, "EndOccurrencePrefix")?;
            }
        } else {
            self.basic_usage_prefix()?;
            self.eat("individual");
            let portion = self.mark();
            if self.eat("snapshot") || self.eat("timeslice") {
                self.finish(portion, "PortionKind")?;
            }
        }
        self.sysml_extensions("UsageExtensionKeyword")?;
        self.finish(start, "OccurrenceUsagePrefix")
    }

    pub(super) fn end_usage_prefix(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("end")?;
        let cross = self.mark();
        self.basic_usage_prefix()?;
        self.usage_declaration()?;
        self.finish(cross, "OwnedCrossFeature")?;
        self.finish(cross, "OwnedCrossFeatureMember")?;
        self.finish(start, "EndUsagePrefix")
    }

    pub(super) fn unextended_usage_prefix(&mut self) -> Parsed {
        let start = self.mark();
        if self.peek() == "end" {
            self.end_usage_prefix()?;
        } else {
            self.basic_usage_prefix()?;
        }
        self.finish(start, "UnextendedUsagePrefix")
    }

    pub(in super::super) fn usage_prefix(&mut self) -> Parsed {
        let start = self.mark();
        self.unextended_usage_prefix()?;
        self.sysml_extensions("UsageExtensionKeyword")?;
        self.finish(start, "UsagePrefix")
    }
}
