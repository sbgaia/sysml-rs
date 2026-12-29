//! KerML 7.2.5.4 and 8.3.2.4.5 remove collisions before name resolution.
//! A hidden import alone does not violate namespace distinguishability.
use super::{validate, Batch, Code, Severity};

const SUPPLIERS: &str = "
    package A { classifier X; classifier Only; package S { classifier U; } }
    package B { classifier X; package S { classifier V; } }
    package C { classifier X; }";

fn parse(users: &str) -> Batch {
    Batch::parse("p.kerml", format!("{SUPPLIERS}{users}")).unwrap()
}

fn missing(batch: &Batch) -> Vec<&str> {
    batch
        .references()
        .iter()
        .filter(|site| site.target.is_none())
        .map(|site| site.text.as_str())
        .collect()
}

fn conflicts(batch: &Batch) -> Vec<Severity> {
    validate(batch)
        .unwrap()
        .iter()
        .filter(|d| {
            d.code == Code::NamespaceDistinguishability && d.severity != Severity::Undecided
        })
        .map(|d| d.severity)
        .collect()
}

#[test]
fn simple_and_qualified_uses_lose_all_conflicting_imports() {
    let batch = parse(
        "
        package R { public import A::*; public import B::*; }
        package G { package H { public import B::*; public import A::*; } }
        package M {
            private import A::*;
            private import B::*;
            private import C::*;
            feature f : X;
            feature g : S::U;
            feature o : Only;
        }
        package Q {
            private import G::*;
            feature q : R::X;
            feature h : H::X;
        }",
    );
    assert_eq!(missing(&batch), ["X", "S::U", "R::X", "H::X"]);
    assert!(conflicts(&batch).is_empty());
    let r = batch.find("R").unwrap().unwrap();
    let only = batch.resolve_global("A::Only").unwrap().unwrap().1;
    assert_eq!(batch.imported_memberships(r, &[]).unwrap(), [only]);
    assert_eq!(batch.resolve_visible(r, "X").unwrap(), None);
}

#[test]
fn private_imports_hide_conflicting_public_imports_before_export() {
    for imports in [
        "public import A::*; private import B::*;",
        "private import A::*; public import B::*;",
    ] {
        let batch = parse(&format!(
            "package R {{ {imports} }}
             package N {{ private import R::*; feature f : R::X; feature g : X; }}"
        ));
        assert_eq!(missing(&batch), ["R::X", "X"]);
        let r = batch.find("R").unwrap().unwrap();
        let only = batch.resolve_global("A::Only").unwrap().unwrap();
        assert_eq!(batch.imported_memberships(r, &[]).unwrap(), [only.1]);
        assert_eq!(batch.resolve_local(r, "Only").unwrap(), Some(only));
        let visible = batch.visible_memberships(r, &[], false, false).unwrap();
        let public = imports.starts_with("public");
        assert_eq!(visible, Vec::from_iter(public.then_some(only.1)));
        assert_eq!(
            batch.resolve_visible(r, "Only").unwrap(),
            public.then_some(only)
        );
        assert_eq!(batch.resolve_visible(r, "X").unwrap(), None);
        assert_eq!(batch.resolve_local(r, "X").unwrap(), None);
    }
}

#[test]
fn a_recursive_import_compares_owned_namespaces_at_the_destination() {
    let batch = parse(
        "
        package P { package L { classifier X; } package R { classifier X; } }
        package Q { private import P::**; feature x : X; feature y : L::X; }",
    );
    assert_eq!(missing(&batch), ["X"]);
    assert!(conflicts(&batch).is_empty());
}

#[test]
fn local_declarations_and_enclosing_scopes_survive() {
    for nearer in ["alias X for A::X;", "private import A::X;", "classifier X;"] {
        let batch = parse(&format!(
            "
            package Outer {{
                classifier X;
                package N {{
                    private import A::*;
                    private import B::*;
                    feature f : X;
                    package Inner {{ {nearer} feature g : X; }}
                }}
            }}"
        ));
        assert!(missing(&batch).is_empty());
        let n = batch.find("Outer::N").unwrap().unwrap();
        assert_eq!(
            batch.resolve_local(n, "X").unwrap(),
            batch.resolve_global("Outer::X").unwrap()
        );
        assert!(conflicts(&batch).is_empty());
    }
}

#[test]
fn several_routes_to_one_target_and_incomparable_kinds_are_distinguishable() {
    let batch = parse("
        package R { public import A::X; }
        package T { alias X for A::X; }
        package P { package X; }
        package Q { public import R::*; public import A::X; public import T::*; public import P::*; feature f : X; }");
    assert!(missing(&batch).is_empty());
    let q = batch.find("Q").unwrap().unwrap();
    assert_eq!(batch.find("Q::X").unwrap(), batch.find("A::X").unwrap());
    assert_eq!(batch.imported_memberships(q, &[]).unwrap().len(), 3);
    assert!(conflicts(&batch).is_empty());
}

#[test]
fn a_short_name_collision_hides_the_long_name_too() {
    let batch = parse(
        "
        package L { classifier <X> Long; }
        package Q { public import L::*; public import A::*; feature f : Long; }",
    );
    assert_eq!(missing(&batch), ["Long"]);
    assert_eq!(batch.find("Q::Long").unwrap(), None);
}

#[test]
fn unused_imports_are_silent_and_owned_duplicates_are_errors() {
    let imports = parse("package Q { private import A::*; private import B::*; }");
    assert!(conflicts(&imports).is_empty());
    let duplicates = parse("package Q { classifier X; classifier X; }");
    assert_eq!(conflicts(&duplicates), [Severity::Error; 2]);
}

#[test]
fn an_inherited_name_masks_an_import_only_during_lookup() {
    let batch = parse(
        "
        package Stock { feature rating; feature cost; }
        classifier Machine { feature rating; }
        classifier Pump specializes Machine {
            private import Stock::*;
            feature cost;
            feature mine subsets rating;
        }",
    );
    assert!(missing(&batch).is_empty());
    let pump = batch.find("Pump").unwrap().unwrap();
    let stock = batch.resolve_global("Stock::rating").unwrap().unwrap();
    let inherited = batch.resolve_global("Machine::rating").unwrap().unwrap();
    assert_eq!(batch.imported_memberships(pump, &[]).unwrap(), [stock.1]);
    assert_eq!(
        batch.resolve_local(pump, "rating").unwrap(),
        Some(inherited)
    );
    let use_site = batch
        .references()
        .iter()
        .find(|site| site.text == "rating")
        .unwrap();
    assert_eq!(use_site.target, Some(inherited.0));
}
