use super::{Parsed, Parser};
impl Parser<'_, '_> {
    pub(in super::super) fn k_prefix_metadata(&mut self) -> Parsed {
        self.k_prefix("PrefixMetadataMember")
    }

    pub(in super::super) fn k_prefix_annotation(&mut self) -> Parsed {
        self.k_prefix("PrefixMetadataAnnotation")
    }

    fn k_prefix(&mut self, label: &'static str) -> Parsed {
        let start = self.mark();
        self.expect("#")?;
        let feature = self.mark();
        self.k_general("OwnedFeatureTyping")?;
        self.finish(feature, "PrefixMetadataFeature")?;
        self.finish(start, label)
    }

    pub(in super::super) fn k_metadata(&mut self) -> Parsed {
        self.bump()?;
        let declaration = self.mark();
        self.identification()?;
        if self.eat("typed") {
            self.expect("by")?;
        } else if !self.eat(":") {
            self.reset(declaration);
        }
        self.k_general("OwnedFeatureTyping")?;
        self.finish(declaration, "MetadataFeatureDeclaration")?;
        if self.eat("about") {
            loop {
                let target = self.mark();
                self.qualified()?;
                self.finish(target, "Annotation")?;
                if !self.eat(",") {
                    break;
                }
            }
        }
        self.k_metadata_body()
    }

    fn k_metadata_body(&mut self) -> Parsed {
        let body = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                let item = self.mark();
                let offset = usize::from(matches!(self.peek(), "public" | "protected" | "private"));
                match self.nth(offset) {
                    "alias" => self.alias()?,
                    "import" => self.import()?,
                    _ if self.at_name()
                        || matches!(self.peek(), "feature" | ":>>" | "redefines" | "$") =>
                    {
                        self.eat("feature");
                        if !self.eat(":>>") {
                            self.eat("redefines");
                        }
                        self.k_general("OwnedRedefinition")?;
                        self.k_specializations("FeatureSpecializationPart")?;
                        self.k_value()?;
                        self.nested(|p| p.k_metadata_body())?;
                        self.finish(item, "MetadataBodyFeature")?;
                        self.finish(item, "MetadataBodyFeatureMember")?;
                    }
                    _ => {
                        self.member_prefix()?;
                        self.nested(|p| p.k_non_feature()?.then_some(()))?;
                        self.finish(item, "NonFeatureMember")?;
                    }
                }
                self.finish(item, "MetadataBodyElement")?;
            }
        }
        self.finish(body, "MetadataBody")
    }
}
