//! Private cache payloads for bound text graphs. Handles on disk are slot
//! numbers. Every load gets a fresh store, including for completion rows.
mod groups;
use super::{Batch, Bindings, Handle, Library, LibraryPlan, LibraryRows, SourceRole};
use crate::batch::codec::{Reader, Writer, MAX_NODES};
use crate::batch::structure::Side;
use crate::sources;
use std::thread;

impl Library {
    /// Save a library independently of any models that have used it. The
    /// caller supplies the version, input fingerprint and integrity check.
    #[doc(hidden)]
    pub fn encode_cache(&self) -> Option<Vec<u8>> {
        let model = &self.model;
        if model
            .documents
            .iter()
            .any(|d| d.source.role != SourceRole::Library)
        {
            return None;
        }
        // Plan the bound library alone. The shared plan may already contain
        // rows published by a user model and must never be serialized.
        let (mut out, rows) = model.write_and_plan()?;
        out.bool(rows.is_some());
        if let Some(rows) = rows {
            out.plan(&rows);
            // The first user of this newly built library can reuse the same
            // plan. Leave any plan published concurrently in place.
            let _ = self.plan.rows.set(rows);
        }
        Some(out.bytes)
    }

    /// Restore a trusted local payload after checking its version, inputs
    /// and integrity. A miss allows the caller to load the texts normally.
    #[doc(hidden)]
    pub fn decode_cache(bytes: &[u8], workers: usize) -> Option<Self> {
        let mut input = Reader::new(bytes);
        let model = Batch::read_bound(&mut input, workers)?;
        if model
            .documents
            .iter()
            .any(|d| d.source.role != SourceRole::Library)
        {
            return None;
        }
        let rows = if input.bool()? {
            Some(input.plan()?)
        } else {
            None
        };
        if !input.done() {
            return None;
        }

        let library = Self::from_bound(model);
        if let Some(rows) = rows {
            library.plan.rows.set(rows).ok()?;
        }
        Some(library)
    }
}

impl Batch {
    /// Save a freshly bound text model before completion or edits. The caller
    /// fingerprints every input, including the library files.
    #[doc(hidden)]
    pub fn encode_cache(&self) -> Option<Vec<u8>> {
        if !self.cacheable() {
            return None;
        }
        let mut out = self.write_bound()?;
        // Keep only an existing plan for the leading library. Unlike the
        // reusable library payload, this snapshot belongs to this model.
        let plan = self
            .library_plan
            .as_ref()
            .filter(|p| p.slots == self.library_prefix_len());
        if let Some((slots, rows)) = plan.and_then(|p| Some((p.slots, p.rows.get()?))) {
            out.usize(slots);
            out.plan(rows);
        } else {
            out.usize(0);
        }
        Some(out.bytes)
    }

    /// Restore a trusted model after the caller verifies compatibility,
    /// inputs and integrity. All handles belong to the newly allocated store.
    #[doc(hidden)]
    pub fn decode_cache(bytes: &[u8], workers: usize) -> Option<Self> {
        let mut input = Reader::new(bytes);
        let mut model = Self::read_bound(&mut input, workers)?;
        let slots = input.usize()?;
        if slots != 0 {
            if slots != model.library_prefix_len() {
                return None;
            }
            input.limit_handles(slots);
            model.library_plan = Some(
                LibraryPlan {
                    slots,
                    rows: input.plan()?.into(),
                }
                .into(),
            );
        }
        input.done().then_some(model)
    }

    fn cacheable(&self) -> bool {
        self.bound && !self.edited && self.generated_flags.is_none() && self.supplied_ids.is_none()
    }

    fn library_prefix_len(&self) -> usize {
        self.documents
            .iter()
            .take_while(|d| d.source.role == SourceRole::Library)
            .last()
            .map_or(0, |d| d.slots.end)
    }

    // Both only read the bound graph. For a large library one of the workers
    // writes the records while the others plan. Two workers do one after the
    // other, because the planning can use both of them.
    fn write_and_plan(&self) -> Option<(Writer, Option<(LibraryRows, Bindings)>)> {
        const LARGE: usize = 16_384;
        let workers = sources::available(self.threads);
        if workers > 2 && (LARGE..=MAX_NODES).contains(&self.details.len()) {
            let both = thread::scope(|scope| {
                let writer = thread::Builder::new()
                    .spawn_scoped(scope, || self.write_bound())
                    .ok()?;
                let rows = self.plan_library(workers - 1);
                Some((writer.join().unwrap(), rows))
            });
            if let Some((out, rows)) = both {
                return Some((out?, rows));
            }
        }
        let out = self.write_bound()?;
        Some((out, self.plan_library(self.threads)))
    }

    // None for a snapshot with more elements than the reader accepts.
    fn write_bound(&self) -> Option<Writer> {
        if self.session.store.nodes().len() > MAX_NODES {
            return None;
        }
        let mut out = Writer::default();
        out.store(&self.session.store);
        out.vec(&self.documents, |w, d| w.document(d));
        out.vec(&self.details, |w, d| w.extra(d));
        out.vec(&self.sites, |w, s| w.site(s));
        self.write_metadata(&mut out, 0);
        Some(out)
    }

    fn write_metadata(&self, out: &mut Writer, prefix: usize) {
        out.bool(self.unresolved);
        out.groups(self.pending_imports.iter());
        out.groups(self.session.role_redefinitions.iter());

        let generals = &self.session.library_generals;
        out.usize(generals.len());
        for slot in prefix..generals.len() {
            out.handles(generals.at(slot));
        }
        let valued = ordered(&self.session.valued, |(&owner, _)| owner);
        out.usize(valued.len());
        for (&owner, &target) in valued {
            out.handle(owner);
            out.handle(target);
        }

        // Fresh text graphs have no restored or edited multiplicities.
        let rings = self
            .defaults
            .rings
            .iter()
            .filter(|(h, _)| h.slot() >= prefix);
        out.usize(rings.clone().count());
        for (&a, &b) in rings {
            out.handle(a);
            out.handle(b);
        }
        let tails = ordered(
            self.dependency_tails
                .iter()
                .filter(|((h, _), _)| h.slot() >= prefix),
            |(&(h, s), _)| (h, s == Side::Target),
        );
        out.usize(tails.len());
        for (&(h, side), ends) in tails {
            out.handle(h);
            out.bool(side == Side::Target);
            out.handles(ends);
        }
        let passed = ordered(&self.passed, |(&owner, _)| owner);
        out.usize(passed.len());
        for (&owner, &site) in passed {
            out.handle(owner);
            out.usize(site);
        }
    }

    fn read_bound(input: &mut Reader<'_>, workers: usize) -> Option<Self> {
        let mut model = Batch::assemble(Vec::new()).ok()?;
        model.set_threads(workers);
        model.session.store = input.store()?;
        model.documents = input.vec(|r| r.document())?;
        model.details = input.extras()?;
        if !valid_documents(&model) {
            return None;
        }
        model.sites = input.vec(|r| r.site())?;
        model.read_metadata(input, 0)?;
        Some(model)
    }

    fn read_metadata(&mut self, input: &mut Reader<'_>, prefix: usize) -> Option<()> {
        let model = self;
        let slots = model.details.len();
        model.unresolved = input.bool()?;
        let pending = input.groups()?;
        model.session.role_redefinitions = input.groups()?.into_iter().collect();
        let count = input.usize()?;
        if count > slots {
            return None;
        }
        let generals = &mut model.session.library_generals;
        generals.resize(count);
        for slot in prefix..count {
            generals.set(slot, input.handles()?);
        }
        model.session.valued = input.pairs()?.into_iter().collect();
        model.defaults.rings.extend(input.pairs()?);
        for _ in 0..input.len()? {
            let edge = input.handle()?;
            let side = if input.bool()? {
                Side::Target
            } else {
                Side::Source
            };
            model
                .dependency_tails
                .insert((edge, side), input.handles()?);
        }
        model.passed.clear();
        for _ in 0..input.len()? {
            let owner = input.handle()?;
            let index = input.usize()?;
            model.sites.get(index)?;
            model.passed.insert(owner, index);
        }

        // Recreate indexes from retained endpoints without rebinding.
        model.index_sources().ok()?;
        for i in 0..model.sites.len() {
            if let Some(target) = model.sites[i].target {
                model.register_import(i, target).ok()?;
            }
        }
        model.pending_imports = pending.into_iter().collect();
        model.bound = true;
        Some(())
    }
}

// This leaves the assignments of a restored snapshot undecoded.
fn valid_documents(model: &Batch) -> bool {
    let mut next = 0;
    for doc in &model.documents {
        if doc.slots.start != next || !doc.slots.contains(&doc.root.slot()) {
            return false;
        }
        let Some(details) = model.details.get(doc.slots.clone()) else {
            return false;
        };
        if !details.iter().all(|d| d.values.within(details.len())) {
            return false;
        }
        next = doc.slots.end;
    }
    next == model.details.len()
}

fn ordered<T: Copy, K: Ord>(items: impl IntoIterator<Item = T>, key: impl Fn(T) -> K) -> Vec<T> {
    let mut entries: Vec<_> = items.into_iter().collect();
    entries.sort_unstable_by_key(|&item| key(item));
    entries
}

impl Writer {
    fn groups<'a>(&mut self, groups: impl Iterator<Item = (&'a Handle, &'a Vec<Handle>)>) {
        let groups = ordered(groups, |(&owner, _)| owner);
        self.usize(groups.len());
        for (&owner, list) in groups {
            self.handle(owner);
            self.handles(list);
        }
    }
}

impl Reader<'_> {
    fn groups(&mut self) -> Option<Vec<(Handle, Vec<Handle>)>> {
        self.vec(|r| Some((r.handle()?, r.handles()?)))
    }
}

#[test]
fn cached_library_preserves_references_and_reissues_handles() {
    use crate::sources::prepare_buffers;

    let files = [
        ("Kit.sysml", "package Kit { part def Wheel; }"),
        (
            "Car.sysml",
            "package Car { private import Kit::*; part def Axle { part wheel : Wheel; part missing : Unknown; } }",
        ),
    ];
    let sources = prepare_buffers(&files, SourceRole::Library, 1).unwrap();
    let fresh = Library::from_prepared(sources).unwrap();
    let mut bytes = fresh.encode_cache().unwrap();
    let cached = Library::decode_cache(&bytes, 2).unwrap();
    assert_eq!(cached.model.threads, 2);
    assert_eq!(cached.encode_cache().unwrap(), bytes);
    assert_ne!(fresh.handle(0), cached.handle(0));
    assert!(cached.model.kind(fresh.handle(0)).is_err());
    assert_eq!(
        fresh.identities().unwrap().ids,
        cached.identities().unwrap().ids
    );
    assert!(cached.model.unresolved);
    assert!(!cached.model.defaults.rings.is_empty());
    assert!(cached
        .model
        .references()
        .iter()
        .any(|s| s.text == "Wheel" && s.target.is_some()));
    let usage = [("user.sysml", "part tire : Kit::Wheel;")];
    let load = |library: &Library| {
        let sources = prepare_buffers(&usage, SourceRole::Model, 1).unwrap();
        let model = library.load_prepared(sources).unwrap();
        model
            .references()
            .iter()
            .map(|s| s.target.map(Handle::slot))
            .collect::<Vec<_>>()
    };
    assert_eq!(load(&fresh), load(&cached));
    assert!(Library::decode_cache(&bytes[..bytes.len() - 1], 1).is_none());
    bytes.push(0);
    assert!(Library::decode_cache(&bytes, 1).is_none());
}

#[test]
fn cached_library_defers_assignments_and_shares_them_between_models() {
    use crate::builder::{Assignment, Field, Value};
    use crate::sources::prepare_buffers;

    let kit = [(
        "kit.sysml",
        "package Kit { abstract part def Wheel; attribute size = 12; }",
    )];
    let sources = prepare_buffers(&kit, SourceRole::Library, 1).unwrap();
    let fresh = Library::from_prepared(sources).unwrap();
    let bytes = fresh.encode_cache().unwrap();
    let cached = Library::decode_cache(&bytes, 1).unwrap();
    let pending = |model: &Batch| -> Vec<usize> {
        let rows = model.details.iter().enumerate();
        rows.filter(|(_, d)| d.values.is_undecoded())
            .map(|(slot, _)| slot)
            .collect()
    };
    // Nothing in this library has to be read while it is restored.
    let all = pending(&cached.model);
    let filled = |model: &Batch| {
        let rows = model.details.iter();
        rows.filter(|d| !d.values().is_empty()).count()
    };
    assert!(!all.is_empty());
    assert_eq!(all.len(), filled(&fresh.model));
    assert!(valid_documents(&cached.model));
    assert_eq!(pending(&cached.model), all);

    let mut first = cached.load_prepared(Vec::new()).unwrap();
    let second = cached.load_prepared(Vec::new()).unwrap();
    let slot = (0..fresh.model.details.len())
        .find(|&slot| {
            let mut values = fresh.model.details[slot].values().iter();
            values.any(|a| a.field == Field::Value)
        })
        .unwrap();
    let before = second.details[slot].values().len();
    first.details[slot].values_mut().push(Assignment {
        field: Field::IsEnd,
        value: Value::Flag(true),
    });
    assert_eq!(first.details[slot].values().len(), before + 1);
    for model in [&second, &*cached.model] {
        assert_eq!(model.details[slot].values().len(), before);
    }
    assert_eq!(
        second.details[slot].values().as_ptr(),
        cached.model.details[slot].values().as_ptr()
    );
    assert_eq!(cached.encode_cache().unwrap(), bytes);
}

#[test]
fn cached_empty_library_restores() {
    let fresh = Library::from_prepared(Vec::new()).unwrap();
    let bytes = fresh.encode_cache().unwrap();
    let cached = Library::decode_cache(&bytes, 1).unwrap();
    assert!(cached.model.details.is_empty());
    assert_eq!(cached.encode_cache().unwrap(), bytes);
    for end in 0..bytes.len() {
        assert!(Library::decode_cache(&bytes[..end], 1).is_none());
    }
}

#[test]
fn cache_rejects_an_element_index_outside_its_document() {
    use crate::builder::{Assignment, Field, Id, Value};
    use crate::sources::prepare_buffers;

    let files = [
        ("a.kerml", "package A { class B; }"),
        ("b.kerml", "package C { class D; class E; }"),
    ];
    let restores = |index: usize| {
        let sources = prepare_buffers(&files, SourceRole::Library, 1).unwrap();
        let mut model = Batch::bind_prepared(sources, 1).unwrap();
        assert!(index < model.details.len());
        model.details[0].values_mut().push(Assignment {
            field: Field::Source,
            value: Value::Element(Id(index as u32)),
        });
        Batch::decode_cache(&model.encode_cache().unwrap(), 1).is_some()
    };
    let sources = prepare_buffers(&files[..1], SourceRole::Library, 1).unwrap();
    let first = Batch::bind_prepared(sources, 1).unwrap().details.len();
    assert!(restores(first - 1));
    assert!(!restores(first));
}

#[test]
fn library_payload_and_plan_do_not_depend_on_the_worker_count() {
    use crate::sources::prepare_buffers;
    use std::fmt::Write;

    // Large enough to write the records while the library is planned. The
    // variable gives the plan a snapshot, without which it is not kept.
    let mut things = String::from(
        "package Things { class Thing specializes Occurrences::Occurrence { var feature v; }",
    );
    for i in 0..6000 {
        write!(things, "feature f{i} : Thing;").unwrap();
    }
    things.push('}');
    let base = "standard library package Base {
        classifier Anything; feature things : Anything; }";
    let occurrences = "standard library package Occurrences {
        class Occurrence specializes Base::Anything { feature snapshots : Occurrence; }
        feature occurrences : Occurrence subsets Base::things; }";
    let files = [
        ("Base.kerml", base),
        ("Occurrences.kerml", occurrences),
        ("Things.kerml", things.as_str()),
    ];
    let sources = prepare_buffers(&files, SourceRole::Library, 8).unwrap();
    let mut library = Library::bind_prepared(sources, 8).unwrap();
    assert!(library.model.details.len() >= 16_384);
    // Every call plans the library again.
    let mut encode = |workers| {
        let model = std::sync::Arc::get_mut(&mut library.model).unwrap();
        model.set_threads(workers);
        let bytes = library.encode_cache().unwrap();
        assert!(library.plan.rows.get().is_some());
        bytes
    };
    let serial = encode(1);
    for workers in [2, 3, 8] {
        assert!(encode(workers) == serial, "{workers} workers");
    }
}

#[test]
#[ignore = "requires SYSML_LIBRARY pointing to the standard library"]
fn cached_standard_library_reuses_planning_rows() {
    let path = std::env::var_os("SYSML_LIBRARY").unwrap();
    let fresh = Library::load(&[std::path::PathBuf::from(path)], 2).unwrap();
    let bytes = fresh.encode_cache().unwrap();
    let cached = Library::decode_cache(&bytes, 1).unwrap();
    for lib in [&fresh, &cached] {
        assert!(lib.plan.rows.get().is_some());
        let mut model = lib.load_prepared(Vec::new()).unwrap();
        assert_eq!(model.settle_library().unwrap(), 0);
        assert!(model.library_rows().is_some());
    }
    assert_eq!(
        fresh.identities().unwrap().ids,
        cached.identities().unwrap().ids
    );
}

#[test]
fn bound_model_cache_preserves_imports_conflicts_and_editable_ids() {
    use crate::batch::Edit;
    use crate::sources::prepare_buffers;

    let kit = [(
        "kit.kerml",
        "package Kit { class Parent { feature <idx> index; } }",
    )];
    let files = [
        ("child.kerml", "package User { private import Kit::*; class Child specializes Parent { feature :>> idx; } }"),
        ("usage.kerml", "feature x : User::Child; feature y : Kit::Absent;"),
    ];
    let library =
        Library::from_prepared(prepare_buffers(&kit, SourceRole::Library, 1).unwrap()).unwrap();
    let mut model = library
        .into_model(prepare_buffers(&files, SourceRole::Model, 1).unwrap(), 1)
        .unwrap();
    assert!(model.documents[1].altered);
    let mut bytes = model.encode_cache().unwrap();
    let mut cached = Batch::decode_cache(&bytes, 2).unwrap();
    assert!(cached.library_plan.is_none());
    assert_eq!(cached.thread_limit(), 2);
    assert_eq!(cached.encode_cache().unwrap(), bytes);
    assert!(Library::decode_cache(&bytes, 1).is_none());
    assert!(Batch::decode_cache(&bytes[..bytes.len() - 1], 1).is_none());
    bytes.push(0);
    assert!(Batch::decode_cache(&bytes, 1).is_none());
    let roles = cached
        .documents
        .iter()
        .map(|d| d.source.role)
        .collect::<Vec<_>>();
    assert_eq!(
        roles,
        [SourceRole::Library, SourceRole::Model, SourceRole::Model]
    );
    assert!(cached.kind(model.documents[1].root).is_err());
    let conflicts = model.reference_conflicts().unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(cached.reference_conflicts().unwrap(), conflicts);
    let references = |m: &Batch| {
        m.references()
            .iter()
            .map(|s| (s.owner.slot(), s.span, s.target.map(Handle::slot)))
            .collect::<Vec<_>>()
    };
    assert_eq!(references(&model), references(&cached));
    let ids = model.element_ids().unwrap();
    assert_eq!(cached.element_ids().unwrap(), ids);
    for graph in [&mut model, &mut cached] {
        graph.complete().unwrap();
        assert!(graph.encode_cache().is_none());
        let child = graph.find("User::Child").unwrap().unwrap();
        graph.edit_model(&[Edit::Name(child, "Renamed")]).unwrap();
        assert!(graph.encode_cache().is_none());
        graph.bind().unwrap();
        assert!(graph.encode_cache().is_none());
        assert_eq!(graph.find("User::Renamed").unwrap(), Some(child));
        assert_eq!(graph.element_ids().unwrap(), ids);
        graph.complete().unwrap();
    }
    assert_eq!(references(&model), references(&cached));
    assert_eq!(model.element_ids().unwrap(), cached.element_ids().unwrap());
}

#[test]
#[ignore = "requires SYSML_LIBRARY pointing to the standard library"]
fn bound_model_cache_reuses_file_library_rows() {
    use crate::sources::prepare_buffers;
    let path = std::env::var_os("SYSML_LIBRARY").unwrap();
    let lib = Library::load(&[std::path::PathBuf::from(path)], 2).unwrap();
    lib.encode_cache().unwrap();
    let files = [(
        "client.kerml",
        "package Client { feature x : Base::Anything; }",
    )];
    let mut fresh = lib
        .into_model(prepare_buffers(&files, SourceRole::Model, 1).unwrap(), 2)
        .unwrap();
    let bytes = fresh.encode_cache().unwrap();
    let mut cached = Batch::decode_cache(&bytes, 1).unwrap();
    assert_eq!(cached.encode_cache().unwrap(), bytes);
    assert_eq!(cached.settle_library().unwrap(), 0);
    assert!(cached.library_rows().is_some());
    cached.settled = 0;
    for model in [&mut fresh, &mut cached] {
        assert!(model.find("Client::x").unwrap().is_some());
        model.complete_model_sources().unwrap();
    }
    assert_eq!(fresh.generated().len(), cached.generated().len());
    assert_eq!(fresh.element_ids().unwrap(), cached.element_ids().unwrap());
}
