//! KerML 8.2.3 and 8.2.5.13, SysML 8.2.2.2–5.
use super::{Mark, Parsed, Parser};

fn visibility(text: &str) -> bool {
    matches!(text, "public" | "private" | "protected")
}

impl Parser<'_, '_> {
    pub(super) fn name(&mut self) -> Parsed {
        self.at_name().then_some(())?;
        self.bump()
    }

    pub(super) fn qualified(&mut self) -> Parsed {
        let start = self.mark();
        if self.eat("$") {
            self.expect("::")?;
        }
        self.name()?;
        while self.peek() == "::" && !matches!(self.nth(1), "*" | "**") {
            self.bump()?;
            self.name()?;
        }
        self.finish(start, "QualifiedName")
    }

    fn names(&mut self) -> Parsed {
        if self.eat("<") {
            self.name()?;
            self.expect(">")?;
        }
        if self.at_name() {
            self.bump()?;
        }
        Some(())
    }

    pub(super) fn identification(&mut self) -> Parsed {
        let start = self.mark();
        self.names()?;
        if self.pos > start.pos {
            self.finish(start, "Identification")?;
        }
        Some(())
    }

    pub(super) fn visibility(&mut self) -> Parsed {
        let start = self.mark();
        visibility(self.peek()).then_some(())?;
        self.bump()?;
        self.finish(start, "VisibilityIndicator")
    }

    pub(super) fn member_prefix(&mut self) -> Parsed {
        let start = self.mark();
        if visibility(self.peek()) {
            self.visibility()?;
        }
        self.finish(start, "MemberPrefix")
    }

    pub(super) fn annotation(&mut self) -> Parsed {
        let start = self.mark();
        if self.sysml && matches!(self.peek(), "@" | "metadata" | "#") {
            self.metadata_usage()?;
            return self.finish(start, "AnnotatingElement");
        }
        let kind = match self.peek() {
            "doc" => {
                self.bump()?;
                self.identification()?;
                "Documentation"
            }
            "rep" | "language" => {
                if self.eat("rep") {
                    self.identification()?;
                }
                self.expect("language")?;
                self.string()?;
                "TextualRepresentation"
            }
            _ => {
                if self.eat("comment") {
                    self.identification()?;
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
                }
                "Comment"
            }
        };
        if kind != "TextualRepresentation" && self.eat("locale") {
            self.string()?;
        }
        if self.kind() != "REGULAR_COMMENT" {
            return None;
        }
        self.bump()?;
        self.finish(start, kind)?;
        self.finish(start, "AnnotatingElement")
    }

    fn string(&mut self) -> Parsed {
        (self.kind() == "STRING_VALUE").then_some(())?;
        self.bump()
    }

    pub(super) fn relationship_body(&mut self) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                let item = self.mark();
                if self.sysml {
                    self.nested(|p| p.annotation())?;
                    self.finish(item, "OwnedAnnotation")?;
                } else {
                    self.nested(|p| p.k_relationship_owned_element())?;
                }
            }
        }
        self.finish(start, "RelationshipBody")
    }

    pub(super) fn alias(&mut self) -> Parsed {
        let start = self.mark();
        self.member_prefix()?;
        self.expect("alias")?;
        self.names()?;
        self.expect("for")?;
        self.qualified()?;
        self.relationship_body()?;
        self.finish(start, "AliasMember")
    }

    pub(super) fn import(&mut self) -> Parsed {
        let start = self.mark();
        self.visibility()?;
        self.expect("import")?;
        self.eat("all");
        let target = self.mark();
        self.import_target(None)?;
        self.finish(target, "ImportDeclaration")?;
        self.relationship_body()?;
        self.finish(start, "Import")
    }

    pub(super) fn expose(&mut self, start: Mark) -> Parsed {
        self.import_target(Some(start))?;
        self.relationship_body()?;
        self.finish(start, "Expose")
    }

    fn import_target(&mut self, expose: Option<Mark>) -> Parsed {
        let target = self.mark();
        self.qualified()?;
        let namespace = self.peek() == "::" && self.nth(1) == "*";
        if namespace {
            self.bump()?;
            self.bump()?;
        }
        if self.eat("::") {
            self.expect("**")?;
        }
        let filtered = self.peek() == "[";
        if !namespace && (filtered || expose.is_none()) {
            self.finish(target, "MembershipImport")?;
        }
        if filtered {
            if namespace {
                self.finish(target, "NamespaceImportDirect")?;
            }
            self.finish(target, "FilterPackageImport")?;
            while self.peek() == "[" {
                let item = self.mark();
                self.bump()?;
                self.expression()?;
                self.expect("]")?;
                self.finish(item, "FilterPackageMember")?;
            }
            self.finish(target, "FilterPackage")?;
        }
        if let Some(start) = expose {
            self.finish(
                start,
                if namespace || filtered {
                    "NamespaceExpose"
                } else {
                    "MembershipExpose"
                },
            )?;
        } else if namespace || filtered {
            self.finish(target, "NamespaceImport")?;
        }
        Some(())
    }

    fn annotation_prefix(&mut self, label: &'static str) -> Parsed {
        while self.peek() == "#" {
            if self.sysml {
                let start = self.mark();
                self.bump()?;
                let target = self.mark();
                self.specialization_target("OwnedFeatureTyping")?;
                self.finish(target, "PrefixMetadataUsage")?;
                self.finish(start, label)?;
            } else if label == "PrefixMetadataAnnotation" {
                self.k_prefix_annotation()?;
            } else {
                self.k_prefix_metadata()?;
            }
        }
        Some(())
    }

    // SysML 8.2.2.27. The optional name is distinguishable from the type
    // only after the separator. Keep the unlabelled case allocation-free.
    fn metadata_usage(&mut self) -> Parsed {
        let start = self.mark();
        self.sysml_extensions("UsageExtensionKeyword")?;
        if !self.eat("@") {
            self.expect("metadata")?;
        }
        let declaration = self.mark();
        if self.peek() == "<"
            || (self.at_name() && matches!(self.nth(1), ":" | "typed" | "defined"))
        {
            self.identification()?;
        }
        if self.eat("typed") || self.eat("defined") {
            self.expect("by")?;
        } else if !self.eat(":") && self.pos != declaration.pos {
            return None;
        }
        self.specialization_target("OwnedFeatureTyping")?;
        self.finish(declaration, "MetadataUsageDeclaration")?;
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
        self.nested(|p| p.metadata_body())?;
        self.finish(start, "MetadataUsage")
    }

    fn metadata_body(&mut self) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                let item = self.mark();
                match self.member_keyword() {
                    "alias" => self.alias()?,
                    "import" => self.import()?,
                    _ if self.at_name()
                        || matches!(self.peek(), "ref" | ":>>" | "redefines" | "$") =>
                    {
                        self.eat("ref");
                        if !self.eat(":>>") {
                            self.eat("redefines");
                        }
                        self.specialization_target("OwnedRedefinition")?;
                        self.feature_specialization_part()?;
                        self.value_part()?;
                        self.nested(|p| p.metadata_body())?;
                        self.finish(item, "MetadataBodyUsage")?;
                        self.finish(item, "MetadataBodyUsageMember")?;
                    }
                    _ => {
                        // Only the DefinitionMember alternative is legal here.
                        self.nested(|p| p.sysml_member(false))?;
                        let wrapper = self.nodes.pop()?;
                        if wrapper.rule != *self.rules.by_name.get("DefinitionBodyItem")?
                            || self.nodes.last()?.rule
                                != *self.rules.by_name.get("DefinitionMember")?
                        {
                            return None;
                        }
                    }
                }
            }
        }
        self.finish(start, "MetadataBody")
    }

    pub(super) fn dependency(&mut self) -> Parsed {
        let start = self.mark();
        self.annotation_prefix("PrefixMetadataAnnotation")?;
        self.expect("dependency")?;
        let declaration = self.mark();
        self.identification()?;
        if !self.eat("from") {
            self.reset(declaration);
        }
        self.qualified()?;
        while self.eat(",") {
            self.qualified()?;
        }
        self.expect("to")?;
        self.qualified()?;
        while self.eat(",") {
            self.qualified()?;
        }
        if self.sysml {
            self.finish(declaration, "DependencyDeclaration")?;
        }
        self.relationship_body()?;
        self.finish(start, "Dependency")
    }

    pub(super) fn package(&mut self) -> Parsed {
        let start = self.mark();
        let library = matches!(self.peek(), "standard" | "library");
        if library {
            self.eat("standard");
            self.expect("library")?;
        }
        self.annotation_prefix("PrefixMetadataMember")?;
        let namespace = !self.sysml && !library && self.peek() == "namespace";
        let declaration = self.mark();
        self.expect(if namespace { "namespace" } else { "package" })?;
        self.identification()?;
        self.finish(
            declaration,
            if namespace {
                "NamespaceDeclaration"
            } else {
                "PackageDeclaration"
            },
        )?;
        let body = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                let previous = self.pos;
                if !namespace && !self.sysml && self.member_keyword() == "filter" {
                    self.filter_member()?;
                } else {
                    self.nested(|p| p.namespace_member())?;
                }
                if self.pos == previous {
                    return None;
                }
            }
        }
        self.finish(
            body,
            if namespace {
                "NamespaceBody"
            } else {
                "PackageBody"
            },
        )?;
        self.finish(
            start,
            if namespace {
                "Namespace"
            } else if library {
                "LibraryPackage"
            } else {
                "Package"
            },
        )
    }

    pub(super) fn filter_member(&mut self) -> Parsed {
        let start = self.mark();
        self.member_prefix()?;
        self.expect("filter")?;
        self.expression()?;
        self.expect(";")?;
        self.finish(start, "ElementFilterMember")
    }

    fn member_keyword(&self) -> &str {
        self.nth(usize::from(visibility(self.peek())))
    }

    fn prefixed_keyword(&self) -> &str {
        if self.sysml && self.member_keyword() == "#" {
            self.nth(self.structural_keyword())
        } else {
            self.member_keyword()
        }
    }

    pub(super) fn namespace_member(&mut self) -> Parsed {
        match self.prefixed_keyword() {
            "alias" | "import" | "library" | "standard" | "package" | "dependency" | "comment"
            | "locale" | "doc" | "rep" | "language" => self.common_member(true),
            "filter" if self.sysml => self.common_member(true),
            "namespace" if !self.sysml => self.common_member(true),
            text if text.starts_with("/*") => self.common_member(true),
            _ if self.sysml => self.sysml_member(true),
            _ => self.kerml_member(),
        }
    }

    pub(super) fn sysml_other_member(&mut self, package: bool) -> Parsed {
        self.common_member(package)
    }

    fn common_member(&mut self, package: bool) -> Parsed {
        let start = self.mark();
        match self.member_keyword() {
            "alias" => self.alias()?,
            "import" => self.import()?,
            "filter" if package && self.sysml => self.filter_member()?,
            _ => {
                self.member_prefix()?;
                let item = self.mark();
                let annotation = match self.prefixed_keyword() {
                    "library" | "package" | "standard" | "namespace" => {
                        self.package()?;
                        false
                    }
                    "dependency" => {
                        self.dependency()?;
                        false
                    }
                    _ => {
                        self.annotation()?;
                        true
                    }
                };
                if self.sysml {
                    self.finish(item, "DefinitionElement")?;
                    self.finish(
                        start,
                        if package {
                            "PackageMember"
                        } else {
                            "DefinitionMember"
                        },
                    )?;
                } else {
                    if !annotation {
                        self.finish(item, "NonFeatureElement")?;
                    }
                    self.finish(item, "MemberElement")?;
                    self.finish(start, "NonFeatureMember")?;
                    self.finish(start, "NamespaceMember")?;
                }
            }
        }
        self.finish(
            start,
            if !self.sysml {
                "NamespaceBodyElement"
            } else if package {
                "PackageBodyElement"
            } else {
                "DefinitionBodyItem"
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::assert_nodes;

    #[test]
    fn shared_namespace_alternatives() {
        for entry in ["sysml", "kerml"] {
            assert_nodes(
                entry,
                "standard library #M package Lib { public import all $::A::*::**[true][false]; }",
                &[
                    ("PrefixMetadataMember", "# M"),
                    ("NamespaceImportDirect", "$ :: A :: * :: **"),
                    ("FilterPackageMember", "[ true ]"),
                    ("FilterPackageMember", "[ false ]"),
                    ("NamespaceImport", "$ :: A :: * :: ** [ true ] [ false ]"),
                ],
            );
            assert_nodes(
                entry,
                "private import A::**[true]; alias <s> x for $::A::B { @M about C; }",
                &[
                    ("MembershipImport", "A :: **"),
                    ("FilterPackage", "A :: ** [ true ]"),
                    ("QualifiedName", "$ :: A :: B"),
                    ("Annotation", "C"),
                ],
            );
            assert_nodes(
                entry,
                "dependency <d> from X, Y to Z { doc locale \"en\" /* note */ }",
                &[
                    ("Identification", "< d >"),
                    ("Documentation", "doc locale \"en\" /* note */"),
                ],
            );
            assert_nodes(
                entry,
                "rep T language \"text\" /* content */ locale \"en\" /* comment */",
                &[
                    (
                        "TextualRepresentation",
                        "rep T language \"text\" /* content */",
                    ),
                    ("Comment", "locale \"en\" /* comment */"),
                ],
            );
        }
    }

    #[test]
    fn sysml_prefixes_metadata_bodies_and_exposes() {
        assert_nodes(
            "sysml",
            "#P.q #A::B package S; #P.q #A::B dependency d from a to b;",
            &[
                ("PrefixMetadataMember", "# P . q"),
                ("Package", "# P . q # A :: B package S ;"),
                ("PrefixMetadataAnnotation", "# A :: B"),
            ],
        );
        assert_nodes(
            "sysml",
            "@M { metadata def B; part def C; ref :>> x { :>> z = 2; } }",
            &[
                ("MetadataDefinition", "metadata def B ;"),
                ("PartDefinition", "part def C ;"),
                ("MetadataBodyUsage", "ref :>> x { :>> z = 2 ; }"),
                ("MetadataBodyUsage", ":>> z = 2 ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "view v { expose X::*::**[true] { doc /* filtered */ } expose X::Y; }",
            &[
                ("NamespaceExpose", "expose X :: * :: ** [ true ]"),
                ("MembershipExpose", "expose X :: Y"),
                ("Expose", "expose X :: Y ;"),
            ],
        );
    }
}
