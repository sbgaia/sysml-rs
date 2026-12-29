//! One finalized source before mounting. All IDs are local to this file.
use super::{Id, Reader, Source, Writer};
use crate::builder::{reference_route, Build, BuildRecord, Reference};
use crate::sources::{PreparedSource, SourceRecord};

impl PreparedSource {
    /// Save a successful construction. Rejections still need their original
    /// source bytes for recovery and diagnostics.
    #[doc(hidden)]
    pub fn encode_cache(&self) -> Option<Vec<u8>> {
        self.checked.ok()?;
        let build = self.record.outcome.as_ref().ok()?;
        let root = build.root?;
        let mut out = Writer::default();
        out.string(self.record.source.entry);
        out.u32(root.0);
        out.usize(build.nodes.len());
        for node in &build.nodes {
            out.kind(node.kind);
            out.span(node.span);
            out.bool(node.owner.is_some());
            if let Some(owner) = node.owner {
                out.u32(owner.0);
            }
            out.assignments(&node.values);
        }
        out.vec(&build.references, |w, site| {
            w.u32(site.owner.0);
            w.field(site.field);
            w.kind(site.expected);
            w.span(site.span);
            w.string(&site.text);
        });
        out.usize(build.dropped_references);
        Some(out.bytes)
    }

    /// Restore a trusted payload after the caller verifies compatibility,
    /// source bytes and integrity. The current catalog supplies path and role.
    #[doc(hidden)]
    pub fn decode_cache(source: Source, bytes: &[u8]) -> Option<Self> {
        let mut input = Reader::new(bytes);
        if input.blob()? != source.entry.as_bytes() {
            return None;
        }
        let root = Id(input.u32()?);
        let count = input.len()?;
        if root.0 as usize >= count || count > u32::MAX as usize {
            return None;
        }
        let mut nodes = Vec::with_capacity(count.min(4096));
        for slot in 0..count {
            let kind = input.kind()?;
            let span = input.span()?;
            let owner = if input.bool()? {
                Some(Id(input.u32()?))
            } else {
                None
            };
            if kind.is_abstract() || owner.is_none() != (slot == root.0 as usize) {
                return None;
            }
            let values = input.assignments(count)?;
            nodes.push(BuildRecord {
                kind,
                span,
                owner,
                values,
            });
        }
        let references = input.vec(|r| {
            let owner = Id(r.u32()?);
            let field = r.field()?;
            let expected = r.kind()?;
            if reference_route(nodes.get(owner.0 as usize)?.kind, field)?.expected != expected {
                return None;
            }
            Some(Reference {
                owner,
                field,
                expected,
                span: r.span()?,
                text: r.string()?,
            })
        })?;
        let dropped = input.usize()?;
        if !input.done() {
            return None;
        }
        let build = Build::from_cache(root, nodes, references, dropped);
        // Check containment even for ordinary model sources. This verifies
        // unique ownership and reachability before any node is mounted.
        crate::library_ids::check(&build, source.entry).ok()?;
        Some(Self {
            record: SourceRecord {
                source,
                outcome: Ok(build),
            },
            checked: Ok(()),
            failure: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::Batch;
    use crate::builder::{BuildIssue, SourceSpan};
    use crate::sources::SourceRole;

    #[test]
    fn prepared_files_preserve_defaults_ownership_and_lexical_sites() {
        let files = [
            ("base.kerml", "package Base { class Wheel { feature size; } }"),
            ("car.sysml", "package Car { private import Base::*;\r\n part def Axle { part tire : Wheel; attribute n = 1 + 2; } }"),
            ("use.sysml", "part axle : Car::Axle; part spare : Missing;"),
        ];
        let mut fresh = Vec::new();
        let mut cached = Vec::new();
        for (path, text) in files {
            let file = PreparedSource::parse(path, SourceRole::Model, text.as_bytes()).unwrap();
            let bytes = file.encode_cache().unwrap();
            let restored =
                PreparedSource::decode_cache(file.record.source.clone(), &bytes).unwrap();
            assert!(restored.record.outcome.as_ref().unwrap().is_finished());
            assert_eq!(restored.encode_cache().unwrap(), bytes);
            fresh.push(file);
            cached.push(restored);
        }
        let fresh = Batch::bind_prepared(fresh, 1).unwrap();
        let cached = Batch::bind_prepared(cached, 2).unwrap();
        assert_eq!(
            fresh.encode_cache().unwrap(),
            cached.encode_cache().unwrap()
        );
        assert_eq!(fresh.references().last().unwrap().text, "Missing");
        assert!(cached.find("Car::Axle::tire").unwrap().is_some());
        assert_eq!(
            fresh.expand().unwrap().element_ids().unwrap(),
            cached.expand().unwrap().element_ids().unwrap()
        );
    }

    #[test]
    fn prepared_files_use_current_path_and_require_matching_language() {
        let mut file = PreparedSource::parse("a.kerml", SourceRole::Model, b"class A;").unwrap();
        file.record.outcome.as_mut().unwrap().dropped_references = 3;
        let bytes = file.encode_cache().unwrap();
        let mut source = file.record.source;
        source.path = "kit.kerml".into();
        source.role = SourceRole::Library;
        let restored = PreparedSource::decode_cache(source.clone(), &bytes).unwrap();
        assert_eq!(restored.record.source.path, source.path);
        assert_eq!(restored.record.source.role, SourceRole::Library);
        assert_eq!(restored.record.outcome.unwrap().dropped_references, 3);
        source.entry = "sysml";
        assert!(PreparedSource::decode_cache(source, &bytes).is_none());
    }

    #[test]
    fn rejects_failed_construction_and_malformed_records() {
        let parse =
            |text: &[u8]| PreparedSource::parse("a.sysml", SourceRole::Model, text).unwrap();
        assert!(parse(b"part def {").encode_cache().is_none());
        let mut file = parse(b"part wheel : Wheel;");
        let source = file.record.source.clone();
        let rejects = |bytes: &[u8]| PreparedSource::decode_cache(source.clone(), bytes).is_none();
        let mut bytes = file.encode_cache().unwrap();
        for end in 0..bytes.len() {
            assert!(rejects(&bytes[..end]));
        }
        bytes.push(0);
        assert!(rejects(&bytes));
        let build = file.record.outcome.as_mut().unwrap();
        let node = build.nodes.iter_mut().find(|n| n.owner.is_some()).unwrap();
        node.owner = Some(Id(u32::MAX));
        assert!(rejects(&file.encode_cache().unwrap()));
        let mut record = file.record;
        record.outcome.as_mut().unwrap().issues.push(BuildIssue {
            rule: "part",
            span: SourceSpan::ABSENT,
            reason: "invalid containment",
        });
        assert!(PreparedSource::from(record).encode_cache().is_none());
    }
}
