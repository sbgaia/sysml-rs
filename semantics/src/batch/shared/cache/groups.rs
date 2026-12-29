//! A document owns a contiguous range of slots and lexical references.
//! The caller verifies the exact library, document order and payloads.
use super::{valid_documents, Batch, Library, Reader, SourceRole, Writer};

impl Batch {
    /// Save a settled text model as document payloads followed by shared
    /// binding metadata. A library extension requires the full snapshot.
    #[doc(hidden)]
    pub fn encode_groups(&self) -> Option<Vec<Vec<u8>>> {
        let prefix = self.library_plan.as_ref()?.slots;
        if !self.cacheable() || prefix == 0 || prefix != self.library_prefix_len() {
            return None;
        }
        let first = self.documents.partition_point(|d| d.slots.end <= prefix);
        let docs = &self.documents[first..];
        if docs.is_empty() || docs.iter().any(|d| d.source.role != SourceRole::Model) {
            return None;
        }
        let mut groups = Vec::with_capacity(docs.len() + 1);
        let mut next = self.sites.partition_point(|s| s.owner.slot() < prefix);
        let mut common = Writer::default();
        common.usize(prefix);
        common.usize(first);
        common.usize(next);
        for doc in docs {
            let mut out = Writer::default();
            out.group(&self.session.store, doc.slots.clone());
            out.document(doc);
            out.vec(self.details.get(doc.slots.clone())?, |w, d| w.extra(d));
            let start = next;
            while self
                .sites
                .get(next)
                .is_some_and(|s| doc.slots.contains(&s.owner.slot()))
            {
                next += 1;
            }
            out.vec(&self.sites[start..next], |w, s| w.site(s));
            groups.push(out.finish_group());
        }
        if next != self.sites.len() {
            return None;
        }
        // Settled defaults and dependency tails stay with the library.
        // Import state, inferred roles and passed names reflect binding
        // of the combined graph, even for owners in the library.
        let end = self.details.len();
        common.group(&self.session.store, end..end);
        self.write_metadata(&mut common, prefix);
        groups.push(common.finish_group());
        Some(groups)
    }
}

impl Library {
    /// Attach verified model documents in their original order, allocating
    /// all handles before resolving references to later documents.
    #[doc(hidden)]
    pub fn decode_groups(self, groups: &[&[u8]], workers: usize) -> Option<Batch> {
        let (&metadata, docs) = groups.split_last()?;
        let mut common = Reader::new(metadata);
        let prefix = common.usize()?;
        if docs.is_empty()
            || prefix == 0
            || prefix != self.plan.slots
            || common.usize()? != self.model.documents.len()
            || common.usize()? != self.model.sites.len()
            || self.model.library_prefix_len() != prefix
        {
            return None;
        }
        let mut model = match std::sync::Arc::try_unwrap(self.model) {
            Ok(from) => Self::prefix_data(from).ok()?,
            Err(model) => Self {
                model,
                plan: self.plan.clone(),
                identities: self.identities,
            }
            .copy(0, 0)
            .ok()?,
        };
        model.set_threads(workers);
        let mut readers = Vec::with_capacity(docs.len());
        for bytes in docs {
            let mut input = Reader::new(bytes);
            let slots = input.allocate_group(&mut model.session.store)?;
            readers.push((input, slots));
        }
        for (mut input, slots) in readers {
            input.link_group(&mut model.session.store, slots.clone())?;
            let doc = input.document()?;
            if doc.source.role != SourceRole::Model || doc.slots != slots {
                return None;
            }
            model.documents.push(doc);
            if input.len()? != slots.len() {
                return None;
            }
            for _ in slots.clone() {
                model.details.push(input.extra()?);
            }
            for _ in 0..input.len()? {
                let site = input.site()?;
                if !slots.contains(&site.owner.slot()) {
                    return None;
                }
                model.sites.push(site);
            }
            if !input.done() {
                return None;
            }
        }
        if !valid_documents(&model) {
            return None;
        }
        let empty = common.allocate_group(&mut model.session.store)?;
        if !empty.is_empty() {
            return None;
        }
        common.link_group(&mut model.session.store, empty)?;
        model.read_metadata(&mut common, prefix)?;
        model.settled = 0;
        model.library_plan = Some(self.plan);
        common.done().then_some(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::prepare_buffers;

    fn round_trip(library: Library) {
        let bytes = library.encode_cache().unwrap();
        let files = [
            ("usage.kerml", "feature x : User::Child; feature y : Kit::Absent;"),
            ("child.kerml", "package User { private import Kit::*; class Child specializes Parent { feature :>> idx; } }"),
        ];
        let model = library
            .into_model(prepare_buffers(&files, SourceRole::Model, 1).unwrap(), 1)
            .unwrap();
        let groups = model.encode_groups().unwrap();
        assert_eq!(groups.len(), files.len() + 1);
        let mut slices: Vec<_> = groups.iter().map(Vec::as_slice).collect();
        let library = Library::decode_cache(&bytes, 1).unwrap();
        for lib in [library.clone(), library] {
            let restored = lib.decode_groups(&slices, 2).unwrap();
            assert_eq!(restored.thread_limit(), 2);
            assert!(restored.encode_cache().unwrap() == model.encode_cache().unwrap());
            assert_eq!(restored.encode_groups().unwrap(), groups);
            assert_eq!(
                restored.reference_conflicts().unwrap(),
                model.reference_conflicts().unwrap()
            );
            assert_eq!(
                restored.element_ids().unwrap(),
                model.element_ids().unwrap()
            );
        }
        let library = Library::decode_cache(&bytes, 1).unwrap();
        for i in 0..slices.len() {
            let original = slices[i];
            slices[i] = &original[..original.len() - 1];
            assert!(library.clone().decode_groups(&slices, 1).is_none());
            slices[i] = original;
        }
    }

    #[test]
    fn grouped_model_keeps_forward_links_and_library_conflicts() {
        let kit = [(
            "kit.kerml",
            "package Kit { class Parent { feature <idx> index; } feature unknown : Missing; }",
        )];
        let library =
            Library::from_prepared(prepare_buffers(&kit, SourceRole::Library, 1).unwrap()).unwrap();
        assert!(library
            .load_prepared(Vec::new())
            .unwrap()
            .encode_groups()
            .is_none());
        round_trip(library);
    }

    #[test]
    #[ignore = "requires SYSML_LIBRARY pointing to the standard library"]
    fn grouped_model_reuses_standard_library() {
        let path = std::env::var_os("SYSML_LIBRARY").unwrap();
        round_trip(Library::load(&[std::path::PathBuf::from(path)], 2).unwrap());
    }
}
