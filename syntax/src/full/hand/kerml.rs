//! KerML 8.2.4 and 8.2.5. Namespace and type members share the same elements,
//! but only a type can own a feature through a FeatureMembership.

use super::{Parsed, Parser};
mod connectors;
mod metadata;
mod relationships;

enum Element {
    Annotation,
    NonFeature,
    Feature,
}

impl Parser<'_, '_> {
    pub(super) fn kerml_member(&mut self) -> Parsed {
        let start = self.mark();
        self.k_element(false, false)?;
        self.finish(start, "NamespaceMember")?;
        self.finish(start, "NamespaceBodyElement")
    }

    fn k_element(&mut self, in_type: bool, function: bool) -> Parsed {
        let start = self.mark();
        self.member_prefix()?;
        let is_return = function && self.eat("return");
        let member = in_type && !is_return && self.eat("member");
        let element = self.mark();
        if !is_return && !member && self.k_non_feature()? {
            self.finish(start, "NonFeatureMember")?;
        } else {
            self.k_feature()?;
            self.finish(element, "FeatureElement")?;
            if is_return {
                return self.finish(start, "ReturnFeatureMember");
            }
            if in_type {
                self.finish(
                    start,
                    if member {
                        "TypeFeatureMember"
                    } else {
                        "OwnedFeatureMember"
                    },
                )?;
                self.finish(start, "FeatureMember")?;
            } else {
                self.finish(start, "NamespaceFeatureMember")?;
            }
        }
        if in_type {
            self.finish(start, "TypeBodyElement")?;
        }
        Some(())
    }

    pub(super) fn k_relationship_owned_element(&mut self) -> Parsed {
        let start = self.mark();
        match self.k_element_kind()? {
            Element::Annotation => self.finish(start, "OwnedAnnotation")?,
            kind => {
                if matches!(kind, Element::Feature) {
                    self.k_feature()?;
                    self.finish(start, "FeatureElement")?;
                }
                self.finish(start, "OwnedRelatedElement")?;
            }
        }
        self.finish(start, "RelationshipOwnedElement")
    }

    fn k_non_feature(&mut self) -> Option<bool> {
        let start = self.mark();
        if matches!(self.k_element_kind()?, Element::Feature) {
            return Some(false);
        }
        self.finish(start, "MemberElement")?;
        Some(true)
    }

    fn k_element_kind(&mut self) -> Option<Element> {
        let element = self.mark();
        let abstract_type = self.eat("abstract");
        while self.peek() == "#" {
            self.k_prefix_metadata()?;
        }
        let kind = match self.peek() {
            "class" => "Class",
            "struct" => "Structure",
            "classifier" => "Classifier",
            "type" => "Type",
            "datatype" => "DataType",
            "metaclass" => "Metaclass",
            "assoc" => "Association",
            "interaction" => "Interaction",
            "behavior" => "Behavior",
            "function" => "Function",
            "predicate" => "Predicate",
            _ => "",
        };
        if !kind.is_empty() {
            self.finish(element, "TypePrefix")?;
            self.bump()?;
            let label = if kind == "Association" && self.eat("struct") {
                "AssociationStructure"
            } else {
                kind
            };
            self.k_classifier(kind == "Type")?;
            self.k_body(matches!(kind, "Function" | "Predicate"))?;
            self.finish(element, label)?;
        } else if abstract_type {
            self.reset(element);
            return Some(Element::Feature);
        } else {
            if self.pos != element.pos
                && !matches!(
                    self.peek(),
                    "@" | "metadata" | "dependency" | "package" | "namespace"
                )
            {
                self.reset(element);
                return Some(Element::Feature);
            }
            match self.peek() {
                "@" | "metadata" => {
                    self.k_metadata()?;
                    self.finish(element, "MetadataFeature")?;
                    self.finish(element, "AnnotatingElement")?;
                    return Some(Element::Annotation);
                }
                text if matches!(text, "doc" | "comment" | "rep" | "locale" | "language")
                    || self.kind() == "REGULAR_COMMENT" =>
                {
                    self.annotation()?;
                    return Some(Element::Annotation);
                }
                "multiplicity" => self.k_multiplicity()?,
                "dependency" => {
                    self.reset(element);
                    self.dependency()?;
                }
                "package" | "library" | "standard" | "namespace" => {
                    self.reset(element);
                    self.package()?;
                }
                "specialization" | "subtype" | "subclassifier" | "subset" | "redefinition"
                | "typing" | "disjoining" | "disjoint" | "inverting" | "inverse"
                | "conjugation" | "conjugate" | "featuring" => self.k_relationship()?,
                _ => {
                    self.reset(element);
                    return Some(Element::Feature);
                }
            }
        }
        self.finish(element, "NonFeatureElement")?;
        Some(Element::NonFeature)
    }

    fn k_classifier(&mut self, plain: bool) -> Parsed {
        let start = self.mark();
        self.eat("all");
        self.identification()?;
        if self.peek() == "[" {
            self.k_bounds(true)?;
        }
        let mut specialized = false;
        while matches!(self.peek(), ":>" | "specializes" | "~" | "conjugates") {
            if matches!(self.peek(), "~" | "conjugates") {
                self.k_conjugation()?;
                specialized = true;
                if !plain {
                    break;
                }
                continue;
            }
            let part = self.mark();
            self.bump()?;
            loop {
                let item = self.mark();
                if plain {
                    self.k_general("OwnedSpecialization")?;
                } else {
                    self.qualified()?;
                    self.finish(item, "OwnedSubclassification")?;
                }
                if !self.eat(",") {
                    break;
                }
            }
            self.finish(
                part,
                if plain {
                    "SpecializationPart"
                } else {
                    "SuperclassingPart"
                },
            )?;
            specialized = true;
            if !plain {
                break;
            }
        }
        if plain && !specialized {
            return None;
        }
        self.k_parts(false)?;
        self.finish(
            start,
            if plain {
                "TypeDeclaration"
            } else {
                "ClassifierDeclaration"
            },
        )
    }

    fn k_body(&mut self, function: bool) -> Parsed {
        let start = self.mark();
        if !self.eat(";") {
            self.expect("{")?;
            self.k_items(function)?;
            self.expect("}")?;
        }
        self.finish(start, if function { "FunctionBody" } else { "TypeBody" })
    }

    pub(super) fn k_function_body_part(&mut self) -> Parsed {
        self.k_items(true)
    }
    fn k_items(&mut self, function: bool) -> Parsed {
        let body = self.mark();
        while self.peek() != "}" {
            let item = self.mark();
            if matches!(self.peek(), "public" | "private" | "protected") && self.nth(1) == "import"
            {
                self.import()?;
                self.finish(item, "TypeBodyElement")?;
            } else if self.nth(usize::from(matches!(
                self.peek(),
                "public" | "private" | "protected"
            ))) == "alias"
            {
                self.alias()?;
                self.finish(item, "TypeBodyElement")?;
            } else if self.nested(|p| p.k_element(true, function)).is_none() {
                if !function {
                    return None;
                }
                self.reset(item);
                self.member_prefix()?;
                self.nested(|p| p.expression())?;
                self.finish(item, "ResultExpressionMember")?;
                break;
            }
        }
        if function {
            self.finish(body, "FunctionBodyPart")?;
        }
        Some(())
    }
    fn k_basic_prefix(&mut self) -> Parsed {
        let start = self.mark();
        if matches!(self.peek(), "in" | "out" | "inout") {
            self.bump()?;
            self.finish(start, "FeatureDirection")?;
        }
        self.eat("derived");
        self.eat("abstract");
        if matches!(self.peek(), "composite" | "portion") {
            self.bump()?;
        }
        if matches!(self.peek(), "var" | "const") {
            self.bump()?;
        }
        self.finish(start, "BasicFeaturePrefix")
    }

    fn k_feature_kind(&self) -> &'static str {
        match self.peek() {
            "feature" => "Feature",
            "step" => "Step",
            "expr" => "Expression",
            "bool" => "BooleanExpression",
            "inv" => "Invariant",
            "connector" => "Connector",
            "binding" => "BindingConnector",
            "succession" if self.nth(1) == "flow" => "SuccessionFlow",
            "succession" => "Succession",
            "flow" => "Flow",
            _ => "",
        }
    }

    fn k_explicit(&self) -> bool {
        !self.k_feature_kind().is_empty()
    }

    fn k_feature(&mut self) -> Parsed {
        let start = self.mark();
        let end = self.peek() == "end" || (self.peek() == "const" && self.nth(1) == "end");
        if end {
            self.eat("const");
            self.expect("end")?;
            self.finish(start, "EndFeaturePrefix")?;
            let cross = self.mark();
            self.k_basic_prefix()?;
            let explicit = self.pos == cross.pos && (self.k_explicit() || self.peek() == "#");
            if explicit
                || (self.k_declaration().is_some() && (self.k_explicit() || self.peek() == "#"))
            {
                self.finish(cross, "OwnedCrossFeature")?;
                self.finish(cross, "OwnedCrossFeatureMember")?;
            } else {
                self.reset(cross);
            }
        } else {
            self.k_basic_prefix()?;
        }
        let mut metadata = None;
        while self.peek() == "#" {
            metadata = Some(self.mark());
            self.k_prefix_metadata()?;
        }
        let mut kind = self.k_feature_kind();
        if !kind.is_empty() {
            self.finish(start, "FeaturePrefix")?;
            self.bump()?;
            if kind == "Invariant" && matches!(self.peek(), "true" | "false") {
                self.bump()?;
            }
        } else if let Some(last) = metadata {
            self.reset(last);
            self.finish(start, "FeaturePrefix")?;
            self.k_prefix_metadata()?;
            kind = "Feature";
        }
        if matches!(
            kind,
            "Connector" | "BindingConnector" | "Succession" | "Flow" | "SuccessionFlow"
        ) {
            self.k_connector(kind)?;
            self.k_body(false)?;
            return self.finish(start, kind);
        }
        if kind.is_empty() || !matches!(self.peek(), ";" | "{" | "=" | ":=" | "default") {
            self.k_declaration()?;
        }
        self.k_value()?;
        self.k_body(matches!(
            kind,
            "Expression" | "BooleanExpression" | "Invariant"
        ))?;
        self.finish(start, if kind.is_empty() { "Feature" } else { kind })
    }

    fn k_declaration(&mut self) -> Parsed {
        let start = self.mark();
        self.eat("all");
        let id = self.mark();
        let named = self.at_name() || self.peek() == "<";
        if named {
            if self.eat("<") {
                self.name()?;
                self.expect(">")?;
            }
            if self.at_name() {
                self.name()?;
            }
            self.finish(id, "FeatureIdentification")?;
        }
        if matches!(self.peek(), "~" | "conjugates") {
            self.k_conjugation()?;
        } else if !self.k_specializations("FeatureSpecializationPart")? && !named {
            return None;
        }
        self.k_parts(true)?;
        self.finish(start, "FeatureDeclaration")
    }

    fn k_specializations(&mut self, label: &'static str) -> Option<bool> {
        let part = self.mark();
        let mut multiplicity = false;
        let mut specialized = false;
        loop {
            let spec = self.mark();
            if !multiplicity && matches!(self.peek(), "[" | "ordered" | "nonunique") {
                if self.peek() == "[" {
                    self.k_bounds(true)?;
                }
                if self.eat("ordered") {
                    self.eat("nonunique");
                } else if self.eat("nonunique") {
                    self.eat("ordered");
                }
                self.finish(spec, "MultiplicityPart")?;
                multiplicity = true;
                continue;
            }
            let (owned, single, list) = match self.peek() {
                ":" | "typed" => ("OwnedFeatureTyping", "TypedBy", "Typings"),
                ":>" | "subsets" => ("OwnedSubsetting", "Subsets", "Subsettings"),
                ":>>" | "redefines" => ("OwnedRedefinition", "Redefines", "Redefinitions"),
                "::>" | "references" => ("OwnedReferenceSubsetting", "", "References"),
                "=>" | "crosses" => ("OwnedCrossSubsetting", "", "Crosses"),
                _ => break,
            };
            if self.eat("typed") {
                self.expect("by")?;
            } else {
                self.bump()?;
            }
            if single == "TypedBy" {
                self.finish(spec, "TYPED_BY")?;
            }
            self.k_general(owned)?;
            if !single.is_empty() {
                self.finish(spec, single)?;
                while self.eat(",") {
                    self.k_general(owned)?;
                }
            }
            self.finish(spec, list)?;
            self.finish(spec, "FeatureSpecialization")?;
            specialized = true;
        }
        // A payload with only bounds uses OwnedMultiplicity directly.
        let any = specialized || (multiplicity && label != "PayloadFeatureSpecializationPart");
        if any {
            self.finish(part, label)?;
        }
        Some(any)
    }

    fn k_multiplicity(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("multiplicity")?;
        self.identification()?;
        let subset = self.mark();
        let label = if self.eat(":>") || self.eat("subsets") {
            self.k_general("OwnedSubsetting")?;
            self.finish(subset, "Subsets")?;
            "MultiplicitySubset"
        } else {
            self.k_bounds(false)?;
            "MultiplicityRange"
        };
        self.k_body(false)?;
        self.finish(start, label)?;
        self.finish(start, "Multiplicity")
    }

    fn k_bounds(&mut self, owned: bool) -> Parsed {
        let start = self.mark();
        self.expect("[")?;
        for i in 0..2 {
            let item = self.mark();
            if self.at_name() || self.peek() == "$" {
                self.feature_reference_expression()?;
            } else {
                self.literal_expression()?;
            }
            self.finish(item, "MultiplicityExpressionMember")?;
            if i == 1 || !self.eat("..") {
                break;
            }
        }
        self.expect("]")?;
        self.finish(start, "MultiplicityBounds")?;
        if owned {
            self.finish(start, "OwnedMultiplicityRange")?;
            self.finish(start, "OwnedMultiplicity")?;
        }
        Some(())
    }

    fn k_general(&mut self, label: &'static str) -> Parsed {
        let start = self.mark();
        self.k_path()?;
        self.finish(start, "GeneralType")?;
        self.finish(start, label)
    }

    fn k_value(&mut self) -> Parsed {
        let start = self.mark();
        let default = self.eat("default");
        if self.eat("=") || self.eat(":=") || default {
            self.nested(|p| p.expression())?;
            self.finish(start, "FeatureValue")?;
            self.finish(start, "ValuePart")?;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_nodes, assert_rejected};

    #[test]
    fn classes_and_memberships() {
        assert_nodes(
            "kerml",
            "abstract datatype Dye; datatype Ochre specializes Dye;",
            &[
                ("DataType", "abstract datatype Dye ;"),
                ("SuperclassingPart", "specializes Dye"),
            ],
        );
        assert_nodes(
            "kerml",
            "assoc Route { end feature start : A; end [1] feature finish : B; }",
            &[
                ("Feature", "end feature start : A ;"),
                ("OwnedCrossFeature", ""),
                ("Feature", "end [ 1 ] feature finish : B ;"),
                ("OwnedCrossFeature", "[ 1 ]"),
            ],
        );
        assert_nodes(
            "kerml",
            "struct C { member feature x; private feature y : A[1..*] ordered subsets z; }",
            &[
                ("TypeFeatureMember", "member feature x ;"),
                (
                    "OwnedFeatureMember",
                    "private feature y : A [ 1 .. * ] ordered subsets z ;",
                ),
                ("MultiplicityPart", "[ 1 .. * ] ordered"),
                ("Subsettings", "subsets z"),
            ],
        );
        assert_nodes(
            "kerml",
            "behavior Ring { in feature trigger : Strike; out feature echo : Strike; }",
            &[
                ("FeatureDirection", "in"),
                ("Feature", "out feature echo : Strike ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "function F { in x : A; return y : B; x }",
            &[
                ("ReturnFeatureMember", "return y : B ;"),
                ("ResultExpressionMember", "x"),
                ("FunctionBodyPart", "in x : A ; return y : B ; x"),
            ],
        );
        assert_nodes(
            "kerml",
            "multiplicity one [1]; multiplicity some :> one;",
            &[
                ("MultiplicityRange", "multiplicity one [ 1 ] ;"),
                ("MultiplicitySubset", "multiplicity some :> one ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "class C { feature x chains a.b inverse of y featured by C; }",
            &[
                ("ChainingPart", "chains a . b"),
                ("InvertingPart", "inverse of y"),
                ("TypeFeaturingPart", "featured by C"),
            ],
        );
        assert_nodes(
            "kerml",
            "type T :> A, B disjoint from C unions X, Y;",
            &[
                ("SpecializationPart", ":> A , B"),
                ("DisjoiningPart", "disjoint from C"),
                ("UnioningPart", "unions X , Y"),
            ],
        );
        assert_nodes(
            "kerml",
            "feature x typed by T, U redefines base crosses y.z;",
            &[
                ("Typings", "typed by T , U"),
                ("Redefinitions", "redefines base"),
                ("Crosses", "crosses y . z"),
            ],
        );
    }

    #[test]
    fn classifier_variants_and_function_bodies() {
        assert_nodes(
            "kerml",
            "abstract classifier A intersects B, C differences D, E;",
            &[
                ("IntersectingPart", "intersects B , C"),
                ("DifferencingPart", "differences D , E"),
            ],
        );
        assert_nodes(
            "kerml",
            "type T :> A conjugates B.c;",
            &[("ConjugationPart", "conjugates B . c")],
        );
        assert_nodes(
            "kerml",
            "assoc struct Bridge { end a references x; end b ::> y; }",
            &[
                (
                    "AssociationStructure",
                    "assoc struct Bridge { end a references x ; end b ::> y ; }",
                ),
                ("References", "references x"),
                ("References", "::> y"),
            ],
        );
        assert_nodes(
            "kerml",
            "metaclass Color; #Color interaction Exchange { step send; step receive; }",
            &[
                ("Metaclass", "metaclass Color ;"),
                ("TypePrefix", "# Color"),
                ("Step", "step send ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "predicate Ready { in x : T; return bool ok; x }",
            &[
                ("ReturnFeatureMember", "return bool ok ;"),
                ("BooleanExpression", "bool ok ;"),
                ("ResultExpressionMember", "x"),
            ],
        );
        assert_nodes(
            "kerml",
            "expr f { 1 } inv false blocked { false }",
            &[
                ("Expression", "expr f { 1 }"),
                ("Invariant", "inv false blocked { false }"),
            ],
        );
    }

    #[test]
    fn relationships_and_metadata() {
        assert_nodes(
            "kerml",
            "specialization S subtype X specializes Y;",
            &[
                (
                    "Specialization",
                    "specialization S subtype X specializes Y ;",
                ),
                ("SpecificType", "X"),
                ("GeneralType", "Y"),
            ],
        );
        assert_nodes(
            "kerml",
            "subclassifier X :> Y; conjugate A ~ B; disjoint C from D;",
            &[
                ("Subclassification", "subclassifier X :> Y ;"),
                ("Conjugation", "conjugate A ~ B ;"),
                ("Disjoining", "disjoint C from D ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "typing x : T; subset f :> g; redefinition x :>> z;",
            &[
                ("FeatureTyping", "typing x : T ;"),
                ("Subsetting", "subset f :> g ;"),
                ("Redefinition", "redefinition x :>> z ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "inverse x of y; featuring F of f by T;",
            &[
                ("FeatureInverting", "inverse x of y ;"),
                ("TypeFeaturing", "featuring F of f by T ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "#M class A; #M feature b; #M c; #M package P; #M dependency a to b;",
            &[
                ("Class", "# M class A ;"),
                ("Feature", "# M feature b ;"),
                ("Feature", "# M c ;"),
                ("Package", "# M package P ;"),
                ("PrefixMetadataAnnotation", "# M"),
            ],
        );
        assert_nodes(
            "kerml",
            "@a : M about X { feature :>> f = 1; doc /* h */ }",
            &[
                ("MetadataFeatureDeclaration", "a : M"),
                ("Annotation", "X"),
                ("MetadataBodyFeature", "feature :>> f = 1 ;"),
                ("Documentation", "doc /* h */"),
            ],
        );
        assert_nodes(
            "kerml",
            "dependency a to b { feature f; class C; @M; }",
            &[
                ("OwnedRelatedElement", "feature f ;"),
                ("OwnedRelatedElement", "class C ;"),
                ("OwnedAnnotation", "@ M ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "@M { private import T::*; alias A for X; :>> a.b [1] : C { x = 1; } }",
            &[
                ("NamespaceImport", "T :: *"),
                ("AliasMember", "alias A for X ;"),
                ("MetadataBodyFeature", ":>> a . b [ 1 ] : C { x = 1 ; }"),
                ("MetadataBodyFeature", "x = 1 ;"),
            ],
        );
        assert_nodes(
            "kerml",
            "specialization S subset x.y :> x.z; inverting I inverse x.y of a.b;",
            &[
                ("Subsetting", "specialization S subset x . y :> x . z ;"),
                ("FeatureInverting", "inverting I inverse x . y of a . b ;"),
            ],
        );
    }

    #[test]
    fn connection_ends() {
        assert_nodes(
            "kerml",
            "connector c : A from [1] x to y; connector xyz (x,y,z);",
            &[
                ("BinaryConnectorDeclaration", "c : A from [ 1 ] x to y"),
                ("ConnectorEnd", "[ 1 ] x"),
                ("NaryConnectorDeclaration", "xyz ( x , y , z )"),
            ],
        );
        assert_nodes(
            "kerml",
            "binding [1] x.y = z; succession first a then b;",
            &[
                ("BindingConnectorDeclaration", "[ 1 ] x . y = z"),
                ("SuccessionDeclaration", "first a then b"),
            ],
        );
        assert_nodes(
            "kerml",
            "flow f of x [1] : X from x.y.z to t;",
            &[
                ("PayloadFeature", "x [ 1 ] : X"),
                ("FeatureChainPrefix", "x . y ."),
                ("FlowEnd", "x . y . z"),
                ("FlowEnd", "t"),
            ],
        );
        assert_nodes(
            "kerml",
            "binding all of a = b; succession all;",
            &[
                ("BindingConnectorDeclaration", "all of a = b"),
                ("SuccessionDeclaration", "all"),
            ],
        );
        assert_nodes(
            "kerml",
            "connector from [1..*] a ::> x.y to b references z;",
            &[
                ("ConnectorEnd", "[ 1 .. * ] a ::> x . y"),
                ("ConnectorEnd", "b references z"),
            ],
        );
        assert_nodes(
            "kerml",
            "succession flow f of X[1] from a to b;",
            &[
                (
                    "SuccessionFlow",
                    "succession flow f of X [ 1 ] from a to b ;",
                ),
                ("PayloadFeature", "X [ 1 ]"),
            ],
        );
    }

    #[test]
    fn rejects_incomplete_declarations() {
        for source in [
            "class C specializes ;",
            "feature f : ;",
            "feature f [0..];",
            "class X { return y; }",
            "connector a to ;",
            "end in feature x;",
            "flow f of x [1] = 1;",
            "#M subtype X :> Y;",
            "binding a = ;",
            "metadata M { x = ; }",
            "inverse x y;",
            "type T;",
        ] {
            assert_rejected("kerml", source);
        }
    }
}
