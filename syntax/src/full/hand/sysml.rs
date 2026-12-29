//! SysML 8.2.2.6–16 and 8.2.2.26–27. A member's context determines which membership
//! owns it and which intermediate usage elements the builder sees.
use super::{Parsed, Parser};

mod connectors;
mod declaration;
mod prefix;

#[derive(Clone, Copy, PartialEq)]
enum Body {
    Package,
    Definition,
    NonBehavior,
    Interface,
    Variant,
}

fn usage_kind(word: &str) -> bool {
    behavioral(word)
        || matches!(
            word,
            "ref"
                | "attribute"
                | "binding"
                | "bind"
                | "succession"
                | "first"
                | "enum"
                | "part"
                | "port"
                | "item"
                | "occurrence"
                | "event"
                | "interface"
                | "allocation"
                | "connection"
                | "connect"
                | "allocate"
                | "message"
                | "flow"
                | "view"
                | "rendering"
        )
}

fn behavioral(keyword: &str) -> bool {
    matches!(
        keyword,
        "action"
            | "perform"
            | "state"
            | "exhibit"
            | "calc"
            | "constraint"
            | "assert"
            | "satisfy"
            | "not"
            | "requirement"
            | "concern"
            | "viewpoint"
            | "analysis"
            | "verification"
            | "case"
            | "use"
            | "include"
    )
}

impl Parser<'_, '_> {
    pub(super) fn sysml_member(&mut self, package: bool) -> Parsed {
        let offset = self.structural_keyword();
        let keyword = self.nth(offset);
        if behavioral(keyword) {
            return self.behavioral_member(package);
        }
        if (!package && self.common_sysml_start() && self.nth(offset + 1) != "def")
            || matches!(keyword, "dependency" | "package" | "library" | "standard")
        {
            return self.sysml_other_member(package);
        }
        self.structural_member(if package {
            Body::Package
        } else {
            Body::Definition
        })
    }

    fn common_sysml_start(&self) -> bool {
        let i = usize::from(matches!(self.peek(), "public" | "private" | "protected"));
        matches!(
            self.nth(i),
            "doc"
                | "dependency"
                | "locale"
                | "comment"
                | "rep"
                | "language"
                | "import"
                | "alias"
                | "metadata"
                | "@"
        ) || self.nth(i).starts_with("/*")
    }

    pub(super) fn non_behavior_body_item(&mut self) -> Parsed {
        self.structural_member(Body::NonBehavior)
    }

    fn structural_member(&mut self, body: Body) -> Parsed {
        let item = self.mark();
        let then = body != Body::Package && self.peek() == "then";
        if then {
            self.source_succession_member()?;
        }
        let member = self.mark();
        let offset = self.structural_keyword();
        let keyword = self.nth(offset);
        if !then && matches!(keyword, "import" | "alias") {
            if keyword == "import" {
                self.import()?;
            } else {
                self.alias()?;
            }
            return self.finish(
                item,
                if body == Body::Interface {
                    "InterfaceBodyItem"
                } else {
                    "NonBehaviorBodyItem"
                },
            );
        }
        let definition = keyword == "def" || self.nth(offset + 1) == "def";
        self.member_prefix()?;
        let element = self.mark();
        let kind = if !then && body != Body::Package && self.eat("variant") {
            let usage = self.mark();
            if self.at_name() || self.peek() == "$" {
                self.owned_reference_subsetting()?;
                self.feature_specialization_part()?;
                self.usage_body()?;
                self.finish(usage, "VariantReference")?;
            } else {
                self.structural_usage(Body::Variant)?;
            }
            self.finish(usage, "VariantUsageElement")?;
            "VariantUsageMember"
        } else if behavioral(keyword) && self.behavior_definition_start() {
            self.behavior_definition()?;
            "DefinitionMember"
        } else if definition {
            self.structural_definition(keyword)?;
            self.finish(element, "DefinitionElement")?;
            "DefinitionMember"
        } else if matches!(
            keyword,
            "dependency" | "package" | "library" | "standard" | "metadata" | "@"
        ) || self.common_sysml_start()
        {
            match keyword {
                "dependency" => self.dependency()?,
                "package" | "library" | "standard" => self.package()?,
                _ => self.annotation()?,
            }
            self.finish(element, "DefinitionElement")?;
            "DefinitionMember"
        } else {
            let kind = self.structural_usage(body)?;
            if body == Body::Package {
                self.finish(element, "UsageElement")?;
            }
            kind
        };
        if then
            && !matches!(
                kind,
                "OccurrenceUsageMember" | "InterfaceOccurrenceUsageMember" | "StructureUsageMember"
            )
        {
            return None;
        }
        if body == Body::Package {
            self.finish(member, "PackageMember")?;
            self.finish(item, "PackageBodyElement")
        } else {
            self.finish(member, kind)?;
            self.finish(
                item,
                if body == Body::Interface {
                    "InterfaceBodyItem"
                } else if body == Body::Definition {
                    "DefinitionBodyItem"
                } else {
                    "NonBehaviorBodyItem"
                },
            )
        }
    }

    pub(super) fn source_succession_member(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("then")?;
        let source = self.mark();
        if self.peek() == "[" {
            self.sysml_multiplicity()?;
        }
        self.finish(source, "SourceEnd")?;
        self.finish(source, "SourceEndMember")?;
        let target = self.mark();
        self.finish(target, "EmptyTargetEnd")?;
        self.finish(target, "EmptyTargetEndMember")?;
        self.finish(source, "SourceSuccession")?;
        self.finish(start, "SourceSuccessionMember")
    }

    fn structural_definition(&mut self, keyword: &str) -> Parsed {
        let start = self.mark();
        if keyword == "def" && (0..self.structural_keyword()).any(|i| self.nth(i) == "individual") {
            self.basic_definition_prefix()?;
            self.expect("individual")?;
            self.sysml_extensions("DefinitionExtensionKeyword")?;
            self.expect("def")?;
            self.definition()?;
            let empty = self.mark();
            self.finish(empty, "EmptyMultiplicity")?;
            self.finish(empty, "EmptyMultiplicityMember")?;
            return self.finish(start, "IndividualDefinition");
        }
        let label = match keyword {
            "part" => "PartDefinition",
            "interface" => "InterfaceDefinition",
            "allocation" => "AllocationDefinition",
            "flow" => "FlowDefinition",
            "view" => "ViewDefinition",
            "rendering" => "RenderingDefinition",
            "metadata" => "MetadataDefinition",
            "def" => "ExtendedDefinition",
            "item" => "ItemDefinition",
            "occurrence" => "OccurrenceDefinition",
            "connection" => "ConnectionDefinition",
            "attribute" => "AttributeDefinition",
            "port" => "PortDefinition",
            "enum" => "EnumerationDefinition",
            _ => return None,
        };
        match keyword {
            "attribute" | "port" => self.definition_prefix()?,
            "metadata" => {
                self.eat("abstract");
                self.sysml_extensions("DefinitionExtensionKeyword")?;
            }
            "def" => {
                self.basic_definition_prefix()?;
                if self.peek() != "#" {
                    return None;
                }
                self.sysml_extensions("DefinitionExtensionKeyword")?;
            }
            "enum" => self.sysml_extensions("DefinitionExtensionKeyword")?,
            _ => self.occurrence_definition_prefix()?,
        }
        if keyword != "def" {
            self.expect(keyword)?;
        }
        self.expect("def")?;
        if keyword == "interface" {
            self.definition_declaration()?;
            self.interface_body()?;
        } else if keyword == "view" {
            self.definition_declaration()?;
            self.view_body(true)?;
        } else if keyword == "enum" {
            self.definition_declaration()?;
            self.enumeration_body()?;
        } else {
            self.definition()?;
            if keyword == "port" {
                let empty = self.mark();
                self.finish(empty, "PortConjugation")?;
                self.finish(empty, "ConjugatedPortDefinition")?;
                self.finish(empty, "ConjugatedPortDefinitionMember")?;
            }
        }
        self.finish(start, label)
    }

    fn enumeration_body(&mut self) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                let member = self.mark();
                self.member_prefix()?;
                if self.common_sysml_start()
                    || matches!(self.nth(self.structural_keyword()), "metadata" | "@")
                {
                    self.annotation()?;
                    self.finish(member, "AnnotatingMember")?;
                } else {
                    let value = self.mark();
                    self.sysml_extensions("UsageExtensionKeyword")?;
                    self.eat("enum");
                    self.nested(|p| p.usage())?;
                    self.finish(value, "EnumeratedValue")?;
                    self.finish(member, "EnumerationUsageMember")?;
                }
            }
        }
        self.finish(start, "EnumerationBody")
    }

    pub(super) fn definition(&mut self) -> Parsed {
        let start = self.mark();
        self.definition_declaration()?;
        self.definition_body()?;
        self.finish(start, "Definition")
    }

    pub(super) fn definition_body(&mut self) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                self.nested(|p| p.sysml_member(false))?;
            }
        }
        self.finish(start, "DefinitionBody")
    }

    pub(super) fn usage_element(&mut self) -> Parsed {
        let start = self.mark();
        self.structural_usage(Body::Package)?;
        self.finish(start, "UsageElement")
    }

    // A cross feature may itself have a full declaration (§7.13.2).
    // Only keep the longer prefix when a usage keyword or metadata follows.
    fn usage_keyword(&mut self) -> usize {
        let offset = self.structural_keyword();
        if self.peek() != "end" || usage_kind(self.nth(offset)) {
            return offset;
        }
        let start = self.mark();
        let parsed = self.end_usage_prefix().is_some();
        let extended = self.peek() == "#";
        let keyword = self.pos - start.pos
            + if extended {
                self.structural_keyword()
            } else {
                0
            };
        self.reset(start);
        if parsed && (extended || usage_kind(self.nth(keyword))) {
            keyword
        } else {
            offset
        }
    }

    fn structural_usage(&mut self, body: Body) -> Option<&'static str> {
        let start = self.mark();
        let offset = self.usage_keyword();
        let keyword = self.nth(offset);
        let behavior = behavioral(keyword);
        let mut default_interface_end = false;
        if behavior {
            if body == Body::NonBehavior {
                return None;
            }
            self.behavioral_usage_element()?;
        } else if matches!(
            keyword,
            "connect" | "connection" | "interface" | "allocate" | "allocation"
        ) {
            self.connection_usage()?;
        } else if matches!(keyword, "flow" | "message")
            || (keyword == "succession" && self.nth(offset + 1) == "flow")
        {
            self.flow_usage()?;
        } else if matches!(
            keyword,
            "part" | "item" | "port" | "occurrence" | "event" | "rendering" | "view"
        ) {
            self.occurrence_usage_prefix()?;
            self.expect(keyword)?;
            let label = match keyword {
                "event" => {
                    if self.eat("occurrence") {
                        self.usage_declaration()?;
                    } else {
                        self.owned_reference_subsetting()?;
                        self.feature_specialization_part()?;
                    }
                    self.usage_completion()?;
                    "EventOccurrenceUsage"
                }
                "view" => {
                    self.usage_declaration()?;
                    self.value_part()?;
                    self.view_body(false)?;
                    "ViewUsage"
                }
                _ => {
                    self.usage()?;
                    match keyword {
                        "part" => "PartUsage",
                        "item" => "ItemUsage",
                        "port" => "PortUsage",
                        "rendering" => "RenderingUsage",
                        _ => "OccurrenceUsage",
                    }
                }
            };
            self.finish(start, label)?;
        } else if (0..offset)
            .any(|i| matches!(self.nth(i), "individual" | "snapshot" | "timeslice"))
        {
            self.basic_usage_prefix()?;
            let individual = self.eat("individual");
            let portion = self.mark();
            let label = if self.eat("snapshot") || self.eat("timeslice") {
                self.finish(portion, "PortionKind")?;
                "PortionUsage"
            } else if individual {
                "IndividualUsage"
            } else {
                return None;
            };
            self.sysml_extensions("UsageExtensionKeyword")?;
            self.usage()?;
            self.finish(start, label)?;
        } else if body == Body::Interface
            && self.peek() == "end"
            && self.nth(1) != "ref"
            && !usage_kind(keyword)
        {
            self.bump()?;
            self.usage()?;
            self.finish(start, "DefaultInterfaceEnd")?;
            default_interface_end = true;
        } else {
            self.non_occurrence_usage(offset, body)?;
            if body == Body::Variant {
                return Some("VariantUsageMember");
            }
            if body == Body::Interface {
                self.finish(start, "InterfaceNonOccurrenceUsageElement")?;
                return Some("InterfaceNonOccurrenceUsageMember");
            }
            self.finish(start, "NonOccurrenceUsageElement")?;
            return Some("NonOccurrenceUsageMember");
        }
        if body == Body::Variant {
            return Some("VariantUsageMember");
        }
        if !behavior && !default_interface_end {
            self.finish(start, "StructureUsageElement")?;
        }
        if body == Body::NonBehavior {
            return Some("StructureUsageMember");
        }
        if body == Body::Interface {
            self.finish(start, "InterfaceOccurrenceUsageElement")?;
            return Some("InterfaceOccurrenceUsageMember");
        }
        self.finish(start, "OccurrenceUsageElement")?;
        Some("OccurrenceUsageMember")
    }

    fn non_occurrence_usage(&mut self, offset: usize, body: Body) -> Parsed {
        let keyword = self.nth(offset);
        if matches!(keyword, "bind" | "binding" | "first" | "succession") {
            self.binding_or_succession()?;
            return Some(());
        }
        let start = self.mark();
        let label = if matches!(keyword, "attribute" | "enum") {
            if body == Body::Variant && keyword == "enum" {
                return None;
            }
            self.usage_prefix()?;
            self.expect(keyword)?;
            if keyword == "attribute" {
                "AttributeUsage"
            } else {
                "EnumerationUsage"
            }
        } else if (0..offset).any(|i| self.nth(i) == "#") {
            if matches!(body, Body::Variant | Body::Interface) {
                return None;
            }
            self.unextended_usage_prefix()?;
            self.sysml_extensions("UsageExtensionKeyword")?;
            "ExtendedUsage"
        } else {
            if self.peek() == "end" && keyword == "ref" {
                self.end_usage_prefix()?;
            } else {
                let end = self.eat("end");
                let cross = self.mark();
                self.ref_prefix()?;
                if end && self.peek() == "ref" {
                    // In "end ref x", ref introduces the outer usage.
                    self.finish(cross, "BasicUsagePrefix")?;
                    self.finish(cross, "OwnedCrossFeature")?;
                    self.finish(cross, "OwnedCrossFeatureMember")?;
                    self.finish(start, "EndUsagePrefix")?;
                }
            }
            if self.eat("ref") {
                "ReferenceUsage"
            } else if matches!(body, Body::Interface | Body::Variant) {
                return None;
            } else {
                "DefaultReferenceUsage"
            }
        };
        self.usage()?;
        self.finish(start, label)
    }

    fn interface_body(&mut self) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                self.nested(|p| p.structural_member(Body::Interface))?;
            }
        }
        self.finish(start, "InterfaceBody")
    }

    fn view_body(&mut self, def: bool) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            while !self.eat("}") {
                let item = self.mark();
                let keyword = self.nth(self.structural_keyword());
                if !def && self.eat("expose") {
                    self.expose(item)?;
                } else if keyword == "filter" {
                    self.filter_member()?;
                } else if keyword == "render" {
                    self.member_prefix()?;
                    self.expect("render")?;
                    let usage = self.mark();
                    let extended = self.peek() == "#";
                    self.sysml_extensions("UsageExtensionKeyword")?;
                    if self.eat("rendering") || extended {
                        self.nested(|p| p.usage())?;
                    } else {
                        self.owned_reference_subsetting()?;
                        self.feature_specialization_part()?;
                        self.nested(|p| p.usage_body())?;
                    }
                    self.finish(usage, "ViewRenderingUsage")?;
                    self.finish(item, "ViewRenderingMember")?;
                } else {
                    self.nested(|p| p.sysml_member(false))?;
                }

                self.finish(
                    item,
                    if def {
                        "ViewDefinitionBodyItem"
                    } else {
                        "ViewBodyItem"
                    },
                )?;
            }
        }
        self.finish(
            start,
            if def {
                "ViewDefinitionBody"
            } else {
                "ViewBody"
            },
        )
    }

    pub(super) fn usage(&mut self) -> Parsed {
        let start = self.mark();
        self.usage_declaration()?;
        self.usage_completion()?;
        self.finish(start, "Usage")
    }

    pub(super) fn usage_completion(&mut self) -> Parsed {
        let start = self.mark();
        self.value_part()?;
        self.usage_body()?;
        self.finish(start, "UsageCompletion")
    }

    pub(super) fn usage_body(&mut self) -> Parsed {
        let start = self.mark();
        self.definition_body()?;
        self.finish(start, "UsageBody")
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_nodes, assert_rejected};

    #[test]
    fn definitions_and_usages() {
        assert_nodes(
            "sysml",
            "abstract part def A :> P, Q { private attribute x : B[0..*] ordered = 4; part :>> front; }",
            &[
                ("BasicDefinitionPrefix", "abstract"),
                ("SubclassificationPart", ":> P , Q"),
                ("AttributeUsage", "attribute x : B [ 0 .. * ] ordered = 4 ;"),
                ("MultiplicityPart", "[ 0 .. * ] ordered"),
                ("Redefinitions", ":>> front"),
            ],
        );
        assert_nodes(
            "sysml",
            "port def Feed { out item sample : Reading; } part pier { port receiver : ~Feed; }",
            &[
                ("FeatureDirection", "out"),
                ("ItemUsage", "out item sample : Reading ;"),
                ("ConjugatedPortTyping", "~ Feed"),
                ("ConjugatedPortDefinition", ""),
            ],
        );
        assert_nodes(
            "sysml",
            "enum def Color { doc /* hues */ red; enum blue; }",
            &[
                ("AnnotatingMember", "doc /* hues */"),
                ("EnumeratedValue", "red ;"),
                ("EnumeratedValue", "enum blue ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "metadata def A; #Foo x : T; #Foo def A;",
            &[
                ("MetadataDefinition", "metadata def A ;"),
                ("ExtendedUsage", "# Foo x : T ;"),
                ("ExtendedDefinition", "# Foo def A ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "view def A { part x; } view x : A { expose A::*; expose A::**; render X; filter true; }",
            &[
                ("ViewDefinitionBodyItem", "part x ;"),
                ("NamespaceExpose", "expose A :: *"),
                ("MembershipExpose", "expose A :: **"),
                ("ViewRenderingUsage", "X ;"),
                ("ElementFilterMember", "filter true ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "timeslice x; individual snapshot y; individual a; individual def I; snapshot part b;",
            &[
                ("PortionUsage", "timeslice x ;"),
                ("PortionUsage", "individual snapshot y ;"),
                ("IndividualUsage", "individual a ;"),
                ("IndividualDefinition", "individual def I ;"),
                ("PartUsage", "snapshot part b ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "private part def X { variant part p : P; variant a.b; variant action run; variant ref q; }",
            &[
                ("VariantUsageElement", "part p : P ;"),
                ("VariantReference", "a . b ;"),
                ("ActionUsage", "action run ;"),
                ("ReferenceUsage", "ref q ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "part def A {variant x[2];} enum def X { #Foo enum x; } view def A { render #Mark table; }",
            &[
                ("VariantReference", "x [ 2 ] ;"),
                ("EnumeratedValue", "# Foo enum x ;"),
                ("ViewRenderingUsage", "# Mark table ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "action def X { then occurrence x; } interface def I { then action a; }",
            &[
                ("SourceSuccessionMember", "then"),
                ("StructureUsageMember", "occurrence x ;"),
                ("InterfaceOccurrenceUsageMember", "action a ;"),
            ],
        );
    }

    #[test]
    fn connections_and_flows() {
        assert_nodes(
            "sysml",
            "connect a.b to c; bind x = y; first a then b; connection x : C;",
            &[
                ("BinaryConnectorPart", "a . b to c"),
                ("BindingConnectorAsUsage", "bind x = y ;"),
                ("SuccessionAsUsage", "first a then b ;"),
                ("ConnectionUsage", "connection x : C ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "interface def I {end a : P; end port b : ~P;} interface f : I;",
            &[
                ("DefaultInterfaceEnd", "end a : P ;"),
                ("PortUsage", "end port b : ~ P ;"),
                ("InterfaceUsage", "interface f : I ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "interface [1] src references $::A::x to [1] dst ::> B::y;",
            &[
                ("InterfaceEnd", "[ 1 ] src references $ :: A :: x"),
                ("InterfaceEnd", "[ 1 ] dst ::> B :: y"),
            ],
        );
        assert_nodes(
            "sysml",
            "interface A::x to B::y; interface x : T connect p to q;",
            &[
                ("BinaryInterfacePart", "A :: x to B :: y"),
                ("BinaryInterfacePart", "p to q"),
            ],
        );
        assert_nodes(
            "sysml",
            "interface (p, q, r); connect (a, b, c);",
            &[
                ("NaryInterfacePart", "( p , q , r )"),
                ("NaryConnectorPart", "( a , b , c )"),
            ],
        );
        assert_nodes(
            "sysml",
            "flow of Fuel from a.b.c to d.e; flow x to y; message a to b;",
            &[
                ("PayloadFeature", "Fuel"),
                ("FeatureChainPrefix", "a . b ."),
                ("FlowEndSubsetting", "d ."),
                ("FlowEnd", "d . e"),
                ("FlowUsage", "flow x to y ;"),
                ("MessageEvent", "b"),
            ],
        );
        assert_nodes(
            "sysml",
            "flow $::A::x.y.z to $::B::c; message $::A::x.y to $::B::z;",
            &[
                ("FeatureChainPrefix", "$ :: A :: x . y ."),
                ("FlowEnd", "$ :: B :: c"),
                ("MessageEvent", "$ :: A :: x . y"),
            ],
        );
    }

    #[test]
    fn malformed_structural_members() {
        for source in [
            "part def X { variant ; }",
            "part def X { variant enum x; }",
            "interface def X { #a b; }",
            "part def X { then alias X for Y; }",
            "part x : P [1] [2];",
            "part x : P [1] :>> a [2];",
            "part x : ;",
            "connect a to ;",
            "part def X { private private x; }",
        ] {
            assert_rejected("sysml", source);
        }
    }

    #[test]
    fn nested_member_alternatives() {
        assert_nodes(
            "sysml",
            "interface def I { use case def C; private action def A; end x[1] ref b; }",
            &[
                ("UseCaseDefinition", "use case def C ;"),
                ("ActionDefinition", "action def A ;"),
                ("InterfaceNonOccurrenceUsageMember", "end x [ 1 ] ref b ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "action def A { package P; library package Q; }",
            &[
                ("Package", "package P ;"),
                ("LibraryPackage", "library package Q ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "enum def A { #M @T; #M metadata x : X; }",
            &[
                ("MetadataUsage", "# M @ T ;"),
                ("MetadataUsage", "# M metadata x : X ;"),
                ("MetadataUsageDeclaration", "x : X"),
            ],
        );
        assert_nodes(
            "sysml",
            "part def A :> $::X, $::Y { part x : $::T[$::n]; variant $::C::v; }",
            &[
                ("SubclassificationPart", ":> $ :: X , $ :: Y"),
                ("MultiplicityBounds", "[ $ :: n ]"),
                ("VariantReference", "$ :: C :: v ;"),
            ],
        );
    }

    // A short cross feature has its own label. SysML 7.13.2 also permits a
    // full declaration there, which only the following keyword reveals.
    #[test]
    fn owned_cross_features() {
        assert_nodes(
            "sysml",
            "item def A { end touches [*] item b :>> x, y; }",
            &[
                ("EndCrossFeature", "touches [ * ]"),
                ("ItemUsage", "end touches [ * ] item b :>> x , y ;"),
                ("Redefinitions", ":>> x , y"),
            ],
        );
        assert_nodes(
            "sysml",
            "end line : Line connect a to b;",
            &[
                ("OwnedCrossFeature", "line : Line"),
                ("ConnectionUsage", "end line : Line connect a to b ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "end <s> links : T part a;",
            &[
                ("OwnedCrossFeature", "< s > links : T"),
                ("PartUsage", "end < s > links : T part a ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "end a : T ref x;",
            &[
                ("OwnedCrossFeature", "a : T"),
                ("ReferenceUsage", "end a : T ref x ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "end #sourceEnd a; end #targetEnd ::> b;",
            &[
                ("ExtendedUsage", "end # sourceEnd a ;"),
                ("References", "::> b"),
            ],
        );
        assert_nodes(
            "sysml",
            "part def P { end ordered part a : T; end nonunique part b : T; }",
            &[
                ("OwnedCrossFeature", "ordered"),
                ("OwnedCrossFeature", "nonunique"),
            ],
        );
        assert_nodes(
            "sysml",
            "end ordered nonunique part x; end nonunique ordered part y;",
            &[
                ("MultiplicityPart", "ordered nonunique"),
                ("MultiplicityPart", "nonunique ordered"),
            ],
        );
        assert_nodes(
            "sysml",
            "end x[*] nonunique item y; end causes[*] ref z; end in ref x; end ref item y;",
            &[
                ("EndCrossFeature", "x [ * ] nonunique"),
                ("ReferenceUsage", "end causes [ * ] ref z ;"),
                ("ReferenceUsage", "end in ref x ;"),
                ("ItemUsage", "end ref item y ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "end x [1] ordered #X item y; end x [1] nonunique ordered part y;",
            &[
                ("OwnedCrossFeature", "x [ 1 ] ordered"),
                ("ItemUsage", "end x [ 1 ] ordered # X item y ;"),
                ("OwnedCrossFeature", "x [ 1 ] nonunique ordered"),
            ],
        );
        assert_nodes(
            "sysml",
            "end ref a : T ref y; end a : T #M part x; end a : T #M y;",
            &[
                ("OwnedCrossFeature", "ref a : T"),
                ("PartUsage", "end a : T # M part x ;"),
                ("ExtendedUsage", "end a : T # M y ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "end a : T bind x = y; end x first a then b;",
            &[
                ("BindingConnectorAsUsage", "end a : T bind x = y ;"),
                ("SuccessionAsUsage", "end x first a then b ;"),
            ],
        );
        assert_nodes(
            "sysml",
            "end a : T #M succession flow of X from p to q;",
            &[(
                "SuccessionFlowUsage",
                "end a : T # M succession flow of X from p to q ;",
            )],
        );
    }
}
