//! Reuse a bound graph after an edit of one source that binding cannot see.
//!
//! Supported edits keep every record, name and reference of the source:
//! - White space and notes, which only move spans.
//! - Values of integer, real, string and Boolean literals of the same kind.
//! - The text of an existing comment, documentation or representation body.
//!
//! All spans of the source are replaced by those of the new parse. Renames,
//! changed references and any other scalar need a new binding.
use super::{Batch, Build, Field, Kind, PreparedSource, SourceRole, Value};
use crate::builder::SourceSpan;

const FILTERED: &str = "a package filter could read the changed value";

/// A value that binding reads at most through the filter of a package.
struct Change<'a> {
    node: usize,
    before: &'a Value,
    after: &'a Value,
}

fn checked(input: &PreparedSource) -> Result<&Build, &'static str> {
    let build = match &input.record.outcome {
        Ok(build) if input.checked.is_ok() && input.failure.is_none() => build,
        _ => return Err("the source was rejected"),
    };
    if input.record.source.role != SourceRole::Model {
        return Err("the source belongs to a library");
    }
    if !build.is_finished() || !build.issues.is_empty() {
        return Err("the construction is incomplete");
    }
    if build.dropped_references != 0 {
        return Err("the construction dropped references");
    }
    Ok(build)
}

fn replaceable(kind: Kind, field: Field, before: &Value, after: &Value) -> bool {
    match (before, after) {
        (Value::Text(_), Value::Text(_)) => match field {
            Field::Value => matches!(
                kind,
                Kind::LiteralInteger | Kind::LiteralRational | Kind::LiteralString
            ),
            Field::Body => matches!(
                kind,
                Kind::Comment | Kind::Documentation | Kind::TextualRepresentation
            ),
            _ => false,
        },
        (Value::Flag(_), Value::Flag(_)) => field == Field::Value && kind == Kind::LiteralBoolean,
        _ => false,
    }
}

// Mounting reads only from a span whether the text has the element.
fn same_origin(a: SourceSpan, b: SourceSpan) -> bool {
    (a == SourceSpan::ABSENT) == (b == SourceSpan::ABSENT)
}

/// The changed values, provided that nothing else but spans differs.
fn compare<'a>(a: &'a Build, b: &'a Build) -> Result<Vec<Change<'a>>, &'static str> {
    if a.root != b.root
        || a.nodes.len() != b.nodes.len()
        || a.references.len() != b.references.len()
    {
        return Err("the element structure changed");
    }
    for (x, y) in a.references.iter().zip(&b.references) {
        if x.owner != y.owner
            || x.field != y.field
            || x.expected != y.expected
            || x.text != y.text
            || !same_origin(x.span, y.span)
        {
            return Err("a reference changed");
        }
    }
    let mut changes = Vec::new();
    for (node, (x, y)) in a.nodes.iter().zip(&b.nodes).enumerate() {
        if x.kind != y.kind
            || x.owner != y.owner
            || x.values.len() != y.values.len()
            || !same_origin(x.span, y.span)
        {
            return Err("the element structure changed");
        }
        for (p, q) in x.values.iter().zip(&y.values) {
            if p.field != q.field {
                return Err("the element structure changed");
            }
            if p.value == q.value {
                continue;
            }
            if !replaceable(x.kind, p.field, &p.value, &q.value) {
                return Err("a name or another value that binding can read changed");
            }
            changes.push(Change {
                node,
                before: &p.value,
                after: &q.value,
            });
        }
    }
    Ok(changes)
}

fn describe(a: &Build, changes: &[Change<'_>]) -> &'static str {
    let numeric = |change: &Change<'_>| {
        matches!(
            a.nodes[change.node].kind,
            Kind::LiteralInteger | Kind::LiteralRational
        )
    };
    if changes.is_empty() {
        "layout only"
    } else if changes.iter().all(numeric) {
        "numeric literals"
    } else {
        "literal or comment text"
    }
}

impl PreparedSource {
    /// Which supported edit leads to `new`, or why there is none. This needs
    /// no bound graph, so that ordinary edits do not restore one. `filtered`
    /// is the recorded `Batch::has_package_filters` of the graph to patch.
    #[doc(hidden)]
    pub fn literal_edit(&self, new: &Self, filtered: bool) -> Result<&'static str, &'static str> {
        let (a, b) = (checked(self)?, checked(new)?);
        let changes = compare(a, b)?;
        if filtered && !changes.is_empty() {
            return Err(FILTERED);
        }
        Ok(describe(a, &changes))
    }
}

impl Batch {
    /// Whether binding could have read a value. A package import can evaluate
    /// a predicate during binding, even through a reference to another file.
    /// View filters only select exposures. No predicate can read a span.
    #[doc(hidden)]
    pub fn has_package_filters(&self) -> bool {
        let nodes = self.session.store.nodes();
        nodes.iter().any(|node| {
            node.kind == Kind::ElementFilterMembership
                && node
                    .parent
                    .is_some_and(|p| nodes[p.slot()].kind.is_a(Kind::Package))
        })
    }

    /// Only for a freshly decoded bound cache whose verified inputs include
    /// exactly `old` at this catalog index (including leading library files).
    /// The caller must verify that all other sources are unchanged.
    /// Returns the kind of edit, or the reason for leaving the model as it is.
    #[doc(hidden)]
    pub fn try_literal_patch(
        &mut self,
        doc_index: usize,
        old: &PreparedSource,
        new: &PreparedSource,
    ) -> Result<&'static str, &'static str> {
        const MISMATCH: &str = "the bound graph does not match the previous source";
        let doc = self.documents.get(doc_index).ok_or(MISMATCH)?;
        if !self.bound
            || self.edited
            || self.generated_flags.is_some()
            || self.supplied_ids.is_some()
        {
            return Err("the bound graph was edited or completed");
        }
        let labelled = |input: &PreparedSource| {
            let label = &input.record.source;
            label.path == doc.source.path
                && label.entry == doc.source.entry
                && label.role == doc.source.role
        };
        if !labelled(old) || !labelled(new) {
            return Err(MISMATCH);
        }
        let (a, b) = (checked(old)?, checked(new)?);
        let changes = compare(a, b)?;

        let slots = doc.slots.clone();
        let sites = self.reference_range(doc_index).map_err(|_| MISMATCH)?;
        let nodes = self.session.store.nodes();
        if slots.len() != a.nodes.len()
            || sites.len() != a.references.len()
            || slots
                .clone()
                .zip(&a.nodes)
                .any(|(slot, x)| nodes[slot].kind != x.kind || self.details[slot].span != x.span)
            || self.sites[sites.clone()]
                .iter()
                .zip(&a.references)
                .any(|(site, x)| {
                    site.owner.slot() != slots.start + x.owner.0 as usize
                        || site.field != x.field
                        || site.expected != x.expected
                        || site.text != x.text
                        || site.span != x.span
                })
        {
            return Err(MISMATCH);
        }
        if !changes.is_empty() && self.has_package_filters() {
            return Err(FILTERED);
        }
        let mut writes = Vec::with_capacity(changes.len());
        for change in &changes {
            let slot = slots.start + change.node;
            // Each supported kind has a single replaceable field.
            let index = self.details[slot]
                .values()
                .iter()
                .position(|v| {
                    matches!(v.field, Field::Value | Field::Body) && v.value == *change.before
                })
                .ok_or(MISMATCH)?;
            writes.push((slot, index, change.after));
        }

        // Nothing can fail from here on.
        for (extra, y) in self.details[slots].iter_mut().zip(&b.nodes) {
            extra.span = y.span;
        }
        for (site, y) in self.sites[sites].iter_mut().zip(&b.references) {
            site.span = y.span;
        }
        for (slot, index, value) in writes {
            self.details[slot].values_mut()[index]
                .value
                .clone_from(value);
        }
        // Later duplicate documents count preceding matches when deriving IDs.
        self.documents[doc_index].content.take();
        for doc in &mut self.documents[doc_index..] {
            doc.seed.take();
        }
        self.creations.take();
        self.ties.take();
        Ok(describe(a, &changes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LAYOUT: &str = "layout only";
    const NUMBERS: &str = "numeric literals";
    const TEXTS: &str = "literal or comment text";

    fn file(text: &str) -> PreparedSource {
        PreparedSource::parse("a.sysml", SourceRole::Model, text.as_bytes()).unwrap()
    }
    fn restored(files: Vec<PreparedSource>) -> Batch {
        let bytes = Batch::bind_prepared(files, 1)
            .unwrap()
            .encode_cache()
            .unwrap();
        Batch::decode_cache(&bytes, 1).unwrap()
    }
    // The snapshot has every span, target, scope input and value.
    fn check(texts: &[&str], index: usize, new: &str, path: &str) {
        let files = |texts: &[&str]| texts.iter().map(|text| file(text)).collect::<Vec<_>>();
        let mut batch = restored(files(texts));
        let (before, after) = (file(texts[index]), file(new));
        assert_eq!(before.literal_edit(&after, false), Ok(path), "{new}");
        assert_eq!(
            batch.try_literal_patch(index, &before, &after),
            Ok(path),
            "{new}"
        );
        let mut changed = texts.to_vec();
        changed[index] = new;
        let fresh = Batch::bind_prepared(files(&changed), 1).unwrap();
        assert_eq!(batch.encode_cache().unwrap(), fresh.encode_cache().unwrap());
        assert_eq!(batch.element_ids(), fresh.element_ids(), "{new}");
        assert_eq!(batch.reference_conflicts(), fresh.reference_conflicts());
    }

    #[test]
    fn patched_cache_and_duplicate_ids_match_fresh_binding() {
        let old = "attribute x = 1 + 2.5;";
        let new = "attribute x = 3 + 4.5;";
        let inputs = |text| vec![file("part p;"), file(text), file(new)];
        let mut batch = restored(inputs(old));
        assert_eq!(
            batch.try_literal_patch(1, &file(old), &file(new)),
            Ok(NUMBERS)
        );
        let fresh = Batch::bind_prepared(inputs(new), 1).unwrap();
        assert_eq!(batch.encode_cache().unwrap(), fresh.encode_cache().unwrap());
        assert_eq!(
            batch.expand().unwrap().element_ids().unwrap(),
            fresh.expand().unwrap().element_ids().unwrap()
        );
    }

    #[test]
    fn layout_edits_refresh_every_span() {
        let texts = [
            "package Kit { part def Wheel; }",
            "package Car { private import Kit::*; part a : Wheel; part b : Missing; }",
            "package Use { part c : Car::a; part d : Kit::Absent; }",
        ];
        for new in [
            texts[1],
            "// note\npackage Car {\n  private import Kit::*;\n  part a : Wheel;\n  part b : Missing;\n}\n",
            "package Car { private import Kit::*; part a :   Wheel; part b : Missing; } // end",
            "package Car {private import Kit::*;part a:Wheel;part b:Missing;}",
        ] {
            check(&texts, 1, new, LAYOUT);
        }
        // A target in the edited file keeps its incoming references.
        check(&texts, 0, "package Kit {\n  part def Wheel;\n}", LAYOUT);
    }

    #[test]
    fn literal_and_comment_edits_match_fresh_binding() {
        for (old, new, path) in [
            ("attribute x = 1;", "attribute x = 1234;", NUMBERS),
            ("attribute x = 10.25;", "attribute  x = 2.5;", NUMBERS),
            ("attribute s = \"a\";", "attribute s = \"longer\";", TEXTS),
            ("attribute s = \"a\";", "attribute s = \"\";", TEXTS),
            ("attribute b = true;", "attribute b = false;", TEXTS),
            (
                "package P { doc /* old */ part def T; part t : T; }",
                "package P { doc /* a new text */ part def T; part t : T; }",
                TEXTS,
            ),
        ] {
            // The other copy of the new text changes how the IDs are numbered.
            check(&["part p;", old, new], 1, new, path);
        }
    }

    #[test]
    fn rejects_other_changes_atomically() {
        let old = "attribute x = 1; part p : A;";
        let mut batch = restored(vec![file(old)]);
        let before = batch.encode_cache().unwrap();
        for new in [
            "attribute x = 2; part q : A;",
            "attribute x = 1; part q : A;",
            "attribute x = 2; part p : B;",
            "attribute x = 1.5; part p : A;",
            "attribute x = \"1\"; part p : A;",
            "attribute x = 1; part p :> A;",
            "attribute x = 1; part p : A; part q;",
            "part p : A; attribute x = 1;",
            "doc /* new */ attribute x = 1; part p : A;",
            "attribute x = ;",
        ] {
            assert!(file(old).literal_edit(&file(new), false).is_err(), "{new}");
            assert!(
                batch.try_literal_patch(0, &file(old), &file(new)).is_err(),
                "{new}"
            );
            assert_eq!(batch.encode_cache().unwrap(), before);
        }
    }

    #[test]
    fn rejects_a_graph_of_another_source() {
        let old = "attribute x = 1; part p : A;";
        let mut batch = restored(vec![file(old)]);
        let before = batch.encode_cache().unwrap();
        for other in [
            " attribute x = 1; part p : A;",
            "attribute x = 1; part p : B;",
            "attribute x = 1;",
        ] {
            // The same text on both sides is a supported edit by itself.
            for filtered in [false, true] {
                assert_eq!(file(other).literal_edit(&file(other), filtered), Ok(LAYOUT));
            }
            assert!(batch
                .try_literal_patch(0, &file(other), &file(other))
                .is_err());
        }
        assert!(batch.try_literal_patch(1, &file(old), &file(old)).is_err());
        assert_eq!(batch.encode_cache().unwrap(), before);
    }

    #[test]
    fn refuses_package_filters_in_other_files() {
        let (old, new) = (file("attribute x = 1;"), file("attribute x = 2;"));
        let mut batch = restored(vec![
            file("attribute x = 1;"),
            file("package P { filter x == 1; }"),
        ]);
        assert!(batch.has_package_filters());
        assert_eq!(batch.try_literal_patch(0, &old, &new), Err(FILTERED));
        // The recorded flag gives the same answer without the graph.
        assert_eq!(old.literal_edit(&new, true), Err(FILTERED));
        assert_eq!(old.literal_edit(&new, false), Ok(NUMBERS));
        assert!(!restored(vec![old]).has_package_filters());
    }

    #[test]
    fn filters_refuse_values_but_allow_layout() {
        let texts = [
            "package Kit { part def Wheel; }",
            "package P { public import Kit::*; filter true; doc /* a */ }",
            "part p : P::Wheel;",
        ];
        for new in [
            "package P { public import Kit::*; filter false; doc /* a */ }",
            "package P { public import Kit::*; filter true; doc /* b */ }",
        ] {
            let mut batch = restored(texts.iter().map(|text| file(text)).collect());
            let before = batch.encode_cache().unwrap();
            assert!(batch
                .try_literal_patch(1, &file(texts[1]), &file(new))
                .is_err());
            assert_eq!(batch.encode_cache().unwrap(), before);
        }
        check(
            &texts,
            1,
            "package P {\n  public import Kit::*;\n  filter true; // all\n  doc /* a */\n}",
            LAYOUT,
        );
    }
}
