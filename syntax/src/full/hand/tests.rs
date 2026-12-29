use crate::{parse_detailed, parse_full, Error, SyntaxTree};

/// Check the tree of valid source or the error of invalid source. The result
/// tells which of the two it was.
pub(super) fn accepts(entry: &str, source: &str) -> bool {
    match parse_full(entry, source.as_bytes()) {
        Ok(tree) => {
            check_layout(&tree, source);
            true
        }
        Err(Error(kind, byte)) => {
            assert_eq!(kind, "syntax", "{entry} {source}");
            assert!(byte <= source.len(), "{entry} {source}");
            false
        }
    }
}

pub(super) fn parse<'a>(entry: &str, source: &'a str) -> SyntaxTree<'a> {
    let tree = parse_full(entry, source.as_bytes())
        .unwrap_or_else(|error| panic!("{entry} rejected {source}: {error:?}"));
    check_layout(&tree, source);
    tree
}

// Each node directly follows its children, which lie inside its token range
// in source order. The semantic builder walks the tree with these bounds.
fn check_layout(tree: &SyntaxTree<'_>, source: &str) {
    let root = tree.nodes.last().unwrap();
    assert_eq!(
        (root.first, root.start, root.end as usize),
        (0, 0, tree.tokens.len() + 1),
        "{source}"
    );
    for (i, node) in tree.nodes.iter().enumerate() {
        let first = node.first as usize;
        let (mut next, mut end) = (i, node.end);
        while next > first {
            let child = tree.nodes[next - 1];
            let label = tree.label(child);
            assert!(
                (first..next).contains(&(child.first as usize)),
                "{label} in {source}"
            );
            assert!(
                node.start <= child.start && child.start <= child.end && child.end <= end,
                "{label} in {source}"
            );
            (next, end) = (child.first as usize, child.start);
        }
    }
}

/// The tokens of each node with this label, separated by single spaces.
pub(super) fn texts(tree: &SyntaxTree<'_>, label: &str) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|n| tree.label(**n) == label)
        .map(|n| {
            let tokens = &tree.tokens[n.start as usize..n.end as usize];
            tokens.iter().map(|t| t.text).collect::<Vec<_>>().join(" ")
        })
        .collect()
}

pub(super) fn count(tree: &SyntaxTree<'_>, label: &str) -> usize {
    let nodes = tree.nodes.iter();
    nodes.filter(|n| tree.label(**n) == label).count()
}

/// Require a node for each pair of a label and the tokens it covers.
pub(super) fn assert_nodes(entry: &str, source: &str, expected: &[(&str, &str)]) {
    let tree = parse(entry, source);
    for (label, text) in expected {
        let found = texts(&tree, label);
        assert!(
            found.iter().any(|t| t == text),
            "{entry} {source}: {label} covers {found:?}, not {text:?}"
        );
    }
}

/// Require a syntax error that both entry points report at the same byte.
pub(super) fn assert_rejected(entry: &str, source: &str) {
    let error = parse_full(entry, source.as_bytes())
        .err()
        .unwrap_or_else(|| panic!("{entry} accepted {source}"));
    assert_eq!(error.0, "syntax", "{entry} {source}");
    let failure = parse_detailed(entry, source.as_bytes()).err().unwrap();
    assert_eq!(failure.error, error, "{entry} {source}");
    assert!(!failure.diagnostics.is_empty(), "{entry} {source}");
}

#[test]
fn shared_declarations() {
    for entry in ["sysml", "kerml"] {
        assert_eq!(parse(entry, "").nodes.len(), 1);
        assert_nodes(
            entry,
            "package P;",
            &[
                ("PackageDeclaration", "package P"),
                ("Package", "package P ;"),
            ],
        );
        assert_nodes(
            entry,
            "library package <p> 'Sample' { public import A::B::*; private import all A::**; alias C for A::B { doc /* text */ } }",
            &[
                ("Identification", "< p > 'Sample'"),
                ("NamespaceImport", "A :: B :: *"),
                ("MembershipImport", "A :: **"),
                ("AliasMember", "alias C for A :: B { doc /* text */ }"),
                ("Documentation", "doc /* text */"),
            ],
        );
        assert_nodes(
            entry,
            "comment C about A, B::c locale \"en\" /* hello */",
            &[
                (
                    "Comment",
                    "comment C about A , B :: c locale \"en\" /* hello */",
                ),
                ("Annotation", "B :: c"),
            ],
        );
        assert_nodes(
            entry,
            "dependency D from A, B to C;",
            &[
                ("Identification", "D"),
                ("Dependency", "dependency D from A , B to C ;"),
            ],
        );
    }
}

#[test]
fn each_dialect_has_its_own_declarations() {
    assert_nodes(
        "sysml",
        "part def P;",
        &[("PartDefinition", "part def P ;")],
    );
    assert_nodes("kerml", "class C;", &[("Class", "class C ;")]);
    for (entry, source, error) in [
        ("sysml", "class C;", Error("syntax", 6)),
        ("kerml", "part def P;", Error("syntax", 5)),
        ("text", "package P;", Error("unknown language", 0)),
    ] {
        assert_eq!(parse_full(entry, source.as_bytes()).err(), Some(error));
    }
}

// SysML 8.2.2.1.2 and KerML 8.2.2.6 list the reserved words. A word that only
// the other language reserves is an ordinary name.
#[test]
fn reserved_words_depend_on_the_dialect() {
    const BOTH: &str = "about abstract alias all and as binding by comment crosses default
        dependency derived doc else end false filter first flow for from hastype if implies import
        in inout istype language library locale meta metadata nonunique not null of or ordered out
        package private protected public redefines references rep return specializes standard
        subsets succession then to true xor";
    const SYSML: &str = "accept action actor after allocate allocation analysis assert assign
        assume at attribute bind calc case concern connect connection constant constraint decide
        def defined do entry enum event exhibit exit expose fork frame include individual interface
        item join loop merge message objective occurrence parallel part perform port ref render
        rendering require requirement satisfy send snapshot stakeholder state subject terminate
        timeslice transition until use variant variation verification verify via view viewpoint
        when while";
    const KERML: &str = "assoc behavior bool chains class classifier composite conjugate conjugates
        conjugation connector const datatype differences disjoining disjoint expr feature featured
        featuring function interaction intersects inv inverse inverting member metaclass
        multiplicity namespace portion predicate redefinition specialization step struct
        subclassifier subset subtype type typed typing unions var";
    for (entry, reserved, names) in [("sysml", SYSML, KERML), ("kerml", KERML, SYSML)] {
        for word in names.split_whitespace().chain(["new"]) {
            let declaration = format!("package {word}");
            assert_nodes(
                entry,
                &format!("{declaration};"),
                &[("PackageDeclaration", &declaration)],
            );
        }
        for word in reserved.split_whitespace().chain(BOTH.split_whitespace()) {
            let error = parse_full(entry, format!("package {word};").as_bytes()).err();
            assert_eq!(error, Some(Error("syntax", 8)), "{entry} {word}");
        }
    }
}

#[test]
fn constructor_introducer_is_contextual() {
    for (entry, kw) in [("sysml", "attribute"), ("kerml", "feature")] {
        let source = format!("{kw} new; {kw} a = new; {kw} b = new T();");
        let tree = parse(entry, &source);
        assert_eq!(texts(&tree, "ConstructorExpression"), ["new T ( )"]);
        assert_eq!(texts(&tree, "FeatureReferenceExpression"), ["new"]);
    }
}

#[test]
fn deep_nesting_is_kept_up_to_the_limit() {
    for (source, label, expected) in [
        (
            format!("{}{}", "package P {".repeat(4096), "}".repeat(4096)),
            "Package",
            4096,
        ),
        (
            format!("attribute x = {}1{};", "(".repeat(512), ")".repeat(512)),
            "SequenceExpression",
            512,
        ),
        (
            format!("attribute x = {}b + 1;", "a.".repeat(2048)),
            "QualifiedName",
            2049,
        ),
    ] {
        assert_eq!(count(&parse("sysml", &source), label), expected, "{label}");
    }

    // More than the 16,384 levels that the parser reserves stack space for.
    let source = format!(
        "attribute x = {}1{};",
        "(".repeat(20_000),
        ")".repeat(20_000)
    );
    let failure = parse_detailed("sysml", source.as_bytes()).err().unwrap();
    assert_eq!(failure.error.0, "syntax work limit");
    assert!(failure.diagnostics.is_empty());
}

#[test]
fn context_hints_preserve_the_offending_delimiter() {
    for (entry, source, hint) in [
        ("sysml", "attribute x = 1 + ;", "operand"),
        ("sysml", "private import ;", "name to import"),
        ("sysml", "part p : ;", "type name"),
        ("kerml", "class X specializes ;", "type to specialize"),
    ] {
        let failure = parse_detailed(entry, source.as_bytes()).err().unwrap();
        let d = &failure.diagnostics[0];
        assert_eq!(&source[d.start..d.end], ";");
        assert!(
            d.remedy.as_deref().is_some_and(|s| s.contains(hint)),
            "{d:?}"
        );
        assert!(!d.expected.is_empty());
        if hint != "operand" {
            let text = d.to_string();
            let message = text.strip_suffix(d.remedy.as_deref().unwrap()).unwrap();
            assert!(message.contains("expected a name"), "{message}");
        }
    }
}

fn first_finding(entry: &str, source: &str) -> (crate::Diagnostic, usize) {
    let failure = parse_detailed(entry, source.as_bytes())
        .err()
        .unwrap_or_else(|| panic!("{entry} accepted {source}"));
    let count = failure.diagnostics.len();
    (failure.diagnostics.into_iter().next().unwrap(), count)
}

fn assert_missing_value(entry: &str, source: &str, found: &str) -> usize {
    let (d, count) = first_finding(entry, source);
    assert_eq!(&source[d.start..d.end], found, "{source}");
    for label in ["NAME", "DECIMAL_VALUE", "STRING_VALUE", "(", "true"] {
        assert!(d.expected.contains(&label), "{source}: {d:?}");
    }
    let remedy = d.remedy.as_deref().unwrap_or_default();
    assert!(remedy.contains("operand"), "{source}: {d:?}");
    count
}

#[test]
fn missing_values_after_operators() {
    for (entry, keyword) in [("sysml", "attribute"), ("kerml", "feature")] {
        for operator in [
            "+", "-", "*", "/", "%", "^", "**", "<", ">", "<=", ">=", "==", "!=", "===", "!==",
            "&", "|", "and", "or", "xor", "implies", "??", "..",
        ] {
            let source = format!("{keyword} x = a {operator} ;");
            assert_eq!(assert_missing_value(entry, &source, ";"), 1, "{source}");
        }
        for (value, found) in [
            ("1 *", ";"),
            ("* *", ";"),
            ("a.b::c <", ";"),
            ("a < b >", ";"),
            ("x[1] *", ";"),
            ("f(1) >", ";"),
            ("xs.?{it} |", ";"),
            ("xs.{it} >", ";"),
            ("xs->f {it} <", ";"),
            ("not", ";"),
            ("~", ";"),
            ("(1 * )", ")"),
            ("f(a > , b)", ","),
            ("if a < ? b else c", "?"),
            ("if a ? b * else c", "else"),
        ] {
            assert_missing_value(entry, &format!("{keyword} x = {value};"), found);
        }
    }
    assert_missing_value("sysml", "constraint c { ~ }", "}");
    assert_missing_value("sysml", "constraint c { a > }", "}");
    assert_missing_value("kerml", "inv { a > }", "}");
}

#[test]
fn missing_types_after_classification_operators() {
    for (entry, keyword) in [("sysml", "attribute"), ("kerml", "feature")] {
        for operator in ["as", "istype", "hastype", "@", "@@", "meta"] {
            for (open, close) in [("", ";"), ("(", ")")] {
                let source = format!("{keyword} x = {open}a {operator} {close};");
                let (d, _) = first_finding(entry, &source);
                assert_eq!(&source[d.start..d.end], close, "{source}");
                assert_eq!(d.expected, ["NAME", "$"], "{source}");
                assert_eq!(d.remedy.as_deref(), Some("add the name of a type"));
            }
        }
    }
}

#[test]
fn operator_symbols_outside_expressions_take_no_value() {
    for (entry, sources) in [
        (
            "sysml",
            &[
                "part < ;",
                "part <a> , b;",
                "part a {} <b> , c;",
                "#m < ;",
                "#m <a> , b;",
                "part p[0..* ;",
                "port p : ~ ;",
                "assert not ;",
                "attribute x = * y;",
            ][..],
        ),
        (
            "kerml",
            &[
                "class < ;",
                "class <a> , b;",
                "#m <a> , b;",
                "inv true < ;",
                "feature f[0..* ;",
                "class A ~ ;",
                "feature x = * y;",
            ][..],
        ),
    ] {
        let shared = [
            "package P { private import A::* }",
            "package P { private import A::** }",
            "package P { private import A::*::** }",
            "package P { package <p> }",
        ];
        for source in sources.iter().chain(&shared) {
            let (d, _) = first_finding(entry, source);
            assert!(!d.expected.contains(&"DECIMAL_VALUE"), "{source}: {d:?}");
            let remedy = d.remedy.as_deref().unwrap_or_default();
            assert!(!remedy.contains("operand"), "{source}: {d:?}");
        }
    }
}

#[test]
fn declaration_errors_explain_which_construct_to_use() {
    for (text, token, correction) in [
        ("part def A :> ::B;", "::", "global namespace"),
        ("part def A[2];", "[", "multiplicity"),
        ("part def A :>> B;", ":>>", "specialize"),
        ("part def = A;", "=", "definition name"),
    ] {
        let (d, _) = first_finding("sysml", text);
        assert_eq!(&text[d.start..d.end], token);
        assert!(
            d.remedy.as_deref().is_some_and(|s| s.contains(correction)),
            "{d:?}"
        );
    }
}
