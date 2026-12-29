use super::{Batch, Handle, Kind, PreparedSource, SourceRole};
use std::fmt::Write;

// Keep the typing sweep above 1,024 lookups and default selection above
// 16,384 slots. Mount all files together so neither pass has a settled prefix.
const FILES: usize = 32;

fn bind(workers: usize) -> Batch {
    let base = b"standard library package Base { classifier Anything; feature things : Anything; }";
    let mut files = vec![PreparedSource::parse("Base.kerml", SourceRole::Library, base).unwrap()];
    for i in 0..FILES {
        let next = (i + 1) % FILES;
        let mut text = format!(
            "package P{i} {{
            class Parent {{ feature <idx> index; }}
            class Child specializes Parent {{ feature :>> idx; }}
            feature missing : Missing{i};"
        );
        for j in 0..176 {
            write!(text, "feature f{j} : P{next}::Child;").unwrap();
        }
        text.push('}');
        files.push(
            PreparedSource::parse(format!("P{i}.kerml"), SourceRole::Library, text.as_bytes())
                .unwrap(),
        );
    }
    Batch::bind_prepared(files, workers).unwrap()
}

#[test]
fn parallel_binding_preserves_names_reference_order_and_defaults() {
    let snapshot = |workers| {
        let model = bind(workers);
        let missing = model
            .unbound_references()
            .unwrap()
            .map(|(_, site)| &site.text);
        let expected: Vec<_> = (0..FILES).map(|i| format!("Missing{i}")).collect();
        assert!(missing.eq(&expected));
        let names = model.names().unwrap();
        let find = |name: &str| model.find(name).unwrap().unwrap();
        for i in 0..FILES {
            let child = find(&format!("P{i}::Child"));
            let (feature, _) = model.resolve(child, "idx").unwrap().unwrap();
            assert_eq!(names.effective_name(feature), Ok(Some("index")));
            assert_ne!(feature, find(&format!("P{i}::Parent::index")));
        }
        // Handles are local to a store. Compare source-order slots across loads.
        let targets: Vec<_> = model
            .references()
            .iter()
            .map(|s| s.target.map(Handle::slot))
            .collect();
        let rows: Vec<_> = model
            .inferred()
            .unwrap()
            .into_iter()
            .map(|r| (r.owner.slot(), r.kind, r.source.slot(), r.target.slot()))
            .collect();
        let things = find("Base::things").slot();
        assert!(rows
            .iter()
            .any(|&(_, kind, _, target)| kind == Kind::Subsetting && target == things));
        (targets, rows)
    };
    let serial = snapshot(1);
    for workers in [2, 8] {
        let parallel = snapshot(workers);
        assert!(
            parallel.0 == serial.0,
            "reference targets with {workers} workers"
        );
        assert!(
            parallel.1 == serial.1,
            "implied relationships with {workers} workers"
        );
    }
}

#[test]
fn parallel_recheck_revisits_dependents_across_redefinitions() {
    // The providers depend on each other. Independent consumers import both,
    // with enough ordinary lookups for a full sweep across the redefinitions.
    let snapshot = |workers| {
        let source = |label: &str, text: &str| {
            PreparedSource::parse(
                format!("{label}.kerml"),
                SourceRole::Library,
                text.as_bytes(),
            )
            .unwrap()
        };
        let mut files = vec![
            source(
                "Left",
                "package Left {
                behavior Parent { in feature item; }
                feature rack : Right::Rack;
            }",
            ),
            source(
                "Right",
                "package Right {
                class Rack { feature pin; }
                feature peer : Left::Parent;
            }",
            ),
        ];
        for i in 0..16 {
            let mut text = format!(
                "package Client{i} {{
                private import Left::*;
                private import Right::*;
                feature fresh;
                behavior Derived specializes Parent {{
                    in feature {{ feature fresh; }}
                    feature earlier references item::fresh;
                    feature x references item {{ feature f subsets fresh; }}
                }}
                class Custom specializes Rack {{ feature :>> pin; }}"
            );
            for j in 0..64 {
                write!(text, "feature f{j} : Rack;").unwrap();
            }
            text.push('}');
            files.push(source(&format!("Client{i}"), &text));
        }
        let model = Batch::bind_prepared(files, workers).unwrap();
        let find = |name: &str| model.find(name).unwrap().unwrap();
        let mut selected = model
            .references()
            .iter()
            .filter(|s| matches!(s.text.as_str(), "item::fresh" | "fresh" | "pin"));
        for i in 0..16 {
            // Before the positional parameter inherits its name, the subset
            // can only see the outer fresh. Its final target must be local.
            let local = selected.next().unwrap().target.unwrap();
            assert_ne!(local, find(&format!("Client{i}::fresh")));
            assert_eq!(selected.next().unwrap().target, Some(local));
            assert_eq!(
                selected.next().unwrap().target,
                Some(find("Right::Rack::pin"))
            );
        }
        assert!(selected.next().is_none());
        model
            .references()
            .iter()
            .map(|s| s.target.unwrap().slot())
            .collect::<Vec<_>>()
    };
    let serial = snapshot(1);
    for workers in [2, 8] {
        assert_eq!(snapshot(workers), serial, "{workers} workers");
    }
}
