//! The records of a full snapshot. Most properties of most elements are
//! absent, so flags name those that follow. Lengths are variable, and links
//! are distances between slots because most of them stay close.
//!
//! Every accepted record has exactly one spelling. Groups keep fixed widths.
use super::{acyclic, Handle, Reader, Site, SitePath, Store, Visibility, Writer};
use std::cmp::Ordering;
use std::sync::Arc;
use sysml_model::{Node, SourceSpan};

// The flags of a node. The first seven are the common ones and fit in a byte.
const CHILDREN: u64 = 1;
const SOURCE: u64 = 1 << 1;
const TARGET: u64 = 1 << 2;
const NAME: u64 = 1 << 3;
const HAS_NAME: u64 = 1 << 4;
const AS_RELATED: u64 = 1 << 5;
const MAY_REDEFINE: u64 = 1 << 6;
const SHORT: u64 = 1 << 7;
const IS_END: u64 = 1 << 8;
// The visibility takes the highest bits.
const VISIBILITY_SHIFT: u32 = 9;

// The flags of a reference.
const INSTALLED: u64 = 1;
const GIVEN: u64 = 1 << 1;
const GLOBAL: u64 = 1 << 2;
// The path is just the text between its separators.
const PLAIN: u64 = 1 << 3;
const SITE_FLAGS: u64 = INSTALLED | GIVEN | GLOBAL | PLAIN;

// A kind and the flags.
const MIN_NODE_BYTES: usize = 2;

// A node takes far more memory than its shortest record, so the size of the
// payload alone is too weak a bound. A larger model is loaded from its texts,
// so the cache does not write one either.
pub(in crate::batch) const MAX_NODES: usize = 4_000_000;

fn flags<const N: usize>(bits: [(u64, bool); N]) -> u64 {
    bits.iter()
        .filter(|(_, set)| *set)
        .fold(0, |all, (bit, _)| all | bit)
}

impl Writer {
    // Seven bits at a time, the lowest first.
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.u8(value as u8 | 0x80);
            value >>= 7;
        }
        self.u8(value as u8);
    }

    fn short_text(&mut self, text: &str) {
        self.varint(text.len() as u64);
        self.bytes.extend_from_slice(text.as_bytes());
    }

    // The sign goes into the lowest bit, so short distances stay short.
    fn near(&mut self, base: usize, h: Handle) {
        let distance = h.slot() as i64 - base as i64;
        self.varint(((distance << 1) ^ (distance >> 63)) as u64);
    }

    /// A span and one more bit, which tells of something that follows.
    pub(super) fn marked_span(&mut self, span: SourceSpan, mark: bool) {
        if span == SourceSpan::ABSENT {
            self.varint(mark.into());
            return;
        }
        // The reader refuses the length of a reversed span as too large.
        let length = u64::from(span.end.wrapping_sub(span.start));
        self.varint((length + 1) << 1 | u64::from(mark));
        self.varint(span.start.into());
    }

    pub(super) fn compact_nodes(&mut self, store: &Store) {
        self.usize(store.nodes().len());
        for (slot, node) in store.nodes().iter().enumerate() {
            self.kind(node.kind);
            let present = flags([
                (CHILDREN, !node.children.is_empty()),
                (SOURCE, node.source.is_some()),
                (TARGET, node.target.is_some()),
                (NAME, !node.name.is_empty()),
                (HAS_NAME, node.has_name),
                (AS_RELATED, node.owned_as_related),
                (MAY_REDEFINE, node.may_redefine),
                (SHORT, node.short.is_some()),
                (IS_END, node.is_end),
            ]);
            self.varint(present | (node.visibility as u64) << VISIBILITY_SHIFT);
            if !node.name.is_empty() {
                self.short_text(&node.name);
            }
            if let Some(short) = &node.short {
                self.short_text(short);
            }
            for end in [node.source, node.target].into_iter().flatten() {
                self.near(slot, end);
            }
            if !node.children.is_empty() {
                self.varint(node.children.len() as u64);
                let mut last = slot;
                for &child in &node.children {
                    self.near(last, child);
                    last = child.slot();
                }
            }
        }
    }

    pub(super) fn compact_site(&mut self, site: &Site) {
        let path = &site.path;
        let plain = !path.global && path.parts.iter().eq(site.text.split("::"));
        self.varint(flags([
            (INSTALLED, site.installed.is_some()),
            (GIVEN, site.given),
            (GLOBAL, path.global),
            (PLAIN, plain),
        ]));
        self.near(0, site.owner);
        self.field(site.field);
        self.kind(site.expected);
        self.short_text(&site.text);
        self.marked_span(site.span, site.target.is_some());
        if let Some(target) = site.target {
            self.near(site.owner.slot(), target);
        }
        self.varint(site.position as u64);
        self.varint(site.revision.into());
        if let Some(field) = site.installed {
            self.field(field);
        }
        if !plain {
            self.varint(path.parts.len() as u64);
            for part in &path.parts {
                self.short_text(part);
            }
        }
    }
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0;
        for shift in (0..u64::BITS).step_by(7) {
            let byte = self.u8()?;
            let bits = u64::from(byte & 0x7f);
            if bits << shift >> shift != bits {
                return None;
            }
            value |= bits << shift;
            if byte < 0x80 {
                // A final zero would be a longer spelling of the same number.
                return (byte != 0 || shift == 0).then_some(value);
            }
        }
        None
    }

    // Everything counted occupies at least one byte.
    fn short_len(&mut self) -> Option<usize> {
        let len: usize = self.varint()?.try_into().ok()?;
        (len <= self.rest.len()).then_some(len)
    }

    fn short_text(&mut self) -> Option<&'a str> {
        let len = self.short_len()?;
        std::str::from_utf8(self.take(len)?).ok()
    }

    fn near(&mut self, base: usize) -> Option<Handle> {
        let value = self.varint()?;
        let distance = (value >> 1) as i64 ^ -((value & 1) as i64);
        let slot = (base as i64).checked_add(distance)?;
        self.slots.get(usize::try_from(slot).ok()?).copied()
    }

    pub(super) fn marked_span(&mut self) -> Option<(SourceSpan, bool)> {
        let head = self.varint()?;
        let mark = head & 1 != 0;
        let Some(length) = (head >> 1).checked_sub(1) else {
            return Some((SourceSpan::ABSENT, mark));
        };
        let start: u32 = self.varint()?.try_into().ok()?;
        let end = start.checked_add(length.try_into().ok()?)?;
        let span = SourceSpan { start, end };
        (span != SourceSpan::ABSENT).then_some((span, mark))
    }

    /// Append each node once it is complete. The handles come first, so that
    /// a node can name later ones.
    pub(super) fn compact_nodes(&mut self, store: &mut Store) -> Option<()> {
        let start = store.nodes().len();
        let count = self.len()?;
        // Slots on disk count from the start of the store.
        if start != 0 || count > MAX_NODES || count > self.rest.len() / MIN_NODE_BYTES {
            return None;
        }
        self.slots = store.upcoming(count).ok()?;
        self.local = 0..count;
        store.try_reserve(count).ok()?;
        let mut parents = Vec::new();
        parents.try_reserve_exact(count).ok()?;
        parents.resize(count, None);
        let mut rising = true;
        for slot in 0..count {
            let parent = self.slots[slot];
            let mut node = self.compact_node(slot)?;
            for child in &node.children {
                if parents[child.slot()].replace(parent).is_some() {
                    return None;
                }
                match child.slot().cmp(&slot) {
                    Ordering::Greater => {}
                    Ordering::Equal => return None,
                    Ordering::Less => {
                        store.nodes_mut()[child.slot()].parent = Some(parent);
                        rising = false;
                    }
                }
            }
            node.parent = parents[slot];
            store.push(node).ok()?;
        }
        // Slots that rise from every owner to its children exclude a cycle.
        (rising || acyclic(store.nodes(), &self.slots)).then_some(())
    }

    // The caller knows the parent.
    fn compact_node(&mut self, slot: usize) -> Option<Node> {
        let kind = self.kind()?;
        let flags = self.varint()?;
        let has = |flag: u64| flags & flag != 0;
        // This also refuses unknown flags.
        let visibility = match flags >> VISIBILITY_SHIFT {
            0 => Visibility::Public,
            1 => Visibility::Protected,
            2 => Visibility::Private,
            _ => return None,
        };
        let mut name = String::new();
        if has(NAME) {
            name = self.short_text()?.to_owned();
            if name.is_empty() {
                return None;
            }
        }
        let mut short = None;
        if has(SHORT) {
            short = Some(self.short_text()?.to_owned());
        }
        let mut source = None;
        if has(SOURCE) {
            source = Some(self.near(slot)?);
        }
        let mut target = None;
        if has(TARGET) {
            target = Some(self.near(slot)?);
        }
        let mut children = Vec::new();
        if has(CHILDREN) {
            let count = self.short_len()?;
            // No element is owned twice, so a larger count is corrupt.
            if count == 0 || count > self.slots.len() {
                return None;
            }
            children.try_reserve_exact(count).ok()?;
            let mut last = slot;
            for _ in 0..count {
                let child = self.near(last)?;
                last = child.slot();
                children.push(child);
            }
        }
        Some(Node {
            visibility,
            kind,
            name,
            short,
            parent: None,
            children,
            target,
            source,
            is_end: has(IS_END),
            owned_as_related: has(AS_RELATED),
            has_name: has(HAS_NAME),
            may_redefine: has(MAY_REDEFINE),
        })
    }

    pub(super) fn compact_site(&mut self) -> Option<Site> {
        let flags = self.varint()?;
        let has = |flag: u64| flags & flag != 0;
        if flags & !SITE_FLAGS != 0 || (has(GLOBAL) && has(PLAIN)) {
            return None;
        }
        let owner = self.near(0)?;
        let field = self.field()?;
        let expected = self.kind()?;
        let text = self.short_text()?;
        let (span, has_target) = self.marked_span()?;
        let mut target = None;
        if has_target {
            target = Some(self.near(owner.slot())?);
        }
        let position = self.varint()?.try_into().ok()?;
        let revision = self.varint()?.try_into().ok()?;
        let mut installed = None;
        if has(INSTALLED) {
            installed = Some(self.field()?);
        }
        let parts = if has(PLAIN) {
            text.split("::").map(str::to_owned).collect()
        } else {
            let mut parts = Vec::new();
            for _ in 0..self.short_len()? {
                parts.push(self.short_text()?.to_owned());
            }
            if !has(GLOBAL) && parts.iter().eq(text.split("::")) {
                return None;
            }
            parts
        };
        Some(Site {
            owner,
            field,
            expected,
            text: text.to_owned(),
            span,
            position,
            revision,
            target,
            installed,
            given: has(GIVEN),
            path: Arc::new(SitePath {
                global: has(GLOBAL),
                parts,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;
    use sysml_model::Field;

    #[test]
    fn numbers_have_one_spelling() {
        for value in [0, 1, 127, 128, 16_383, 16_384, u64::MAX - 1, u64::MAX] {
            let mut writer = Writer::default();
            writer.varint(value);
            let mut reader = Reader::new(&writer.bytes);
            assert_eq!(reader.varint(), Some(value));
            assert!(reader.done());
            let cut = &writer.bytes[..writer.bytes.len() - 1];
            assert!(Reader::new(cut).varint().is_none());
        }
        assert!(Reader::new(&[0x80, 0]).varint().is_none());
        // One bit too many, and one byte too many.
        let mut long = [0xff; 11];
        long[9] = 2;
        assert!(Reader::new(&long).varint().is_none());
        long[9] = 0x81;
        assert!(Reader::new(&long).varint().is_none());
    }

    #[test]
    fn spans_keep_their_ends_and_mark() {
        let max = u32::MAX;
        let read = |span, mark| {
            let mut writer = Writer::default();
            writer.marked_span(span, mark);
            let mut reader = Reader::new(&writer.bytes);
            let restored = reader.marked_span()?;
            reader.done().then_some(restored)
        };
        for (start, end) in [(0, 0), (3, 9), (0, max), (max - 1, max), (max, max)] {
            for mark in [false, true] {
                let span = SourceSpan { start, end };
                assert_eq!(read(span, mark), Some((span, mark)));
            }
        }
        for (start, end) in [(1, 0), (max, 0), (max, max - 1)] {
            assert_eq!(read(SourceSpan { start, end }, false), None);
        }
        // An absent span spelled as an empty one at the last offset.
        let mut writer = Writer::default();
        writer.varint(2);
        writer.varint(max.into());
        assert!(Reader::new(&writer.bytes).marked_span().is_none());
    }

    // The feature precedes the membership that owns it.
    fn sample() -> Store {
        let mut store = Store::new().unwrap();
        let package = store.create(Kind::Package, "P".into()).unwrap();
        let feature = store.create(Kind::Feature, "né".into()).unwrap();
        let member = store.create(Kind::OwningMembership, String::new()).unwrap();
        let typing = store.create(Kind::FeatureTyping, String::new()).unwrap();
        store.attach(package, member).unwrap();
        store.attach(member, feature).unwrap();
        store.attach(feature, typing).unwrap();
        let nodes = store.nodes_mut();
        nodes[1].short = Some(String::new());
        nodes[1].visibility = Visibility::Protected;
        nodes[1].is_end = true;
        nodes[1].owned_as_related = true;
        nodes[1].has_name = true;
        nodes[2].visibility = Visibility::Private;
        nodes[2].source = Some(package);
        nodes[3].source = Some(feature);
        nodes[3].target = Some(typing);
        nodes[3].may_redefine = true;
        store
    }

    fn encode(store: &Store) -> Vec<u8> {
        let mut writer = Writer::default();
        writer.store(store);
        writer.bytes
    }

    fn decode(bytes: &[u8]) -> Option<Store> {
        let mut reader = Reader::new(bytes);
        let store = reader.store()?;
        reader.done().then_some(store)
    }

    #[test]
    fn nodes_keep_every_property_in_less_space() {
        let facts = |store: &Store| -> Vec<_> {
            let nodes = store.nodes().iter();
            nodes
                .map(|n| {
                    let slots: Vec<_> = n.children.iter().map(|h| h.slot()).collect();
                    (
                        n.kind,
                        n.name.clone(),
                        n.short.clone(),
                        n.visibility,
                        [n.is_end, n.owned_as_related, n.has_name, n.may_redefine],
                        [n.parent, n.source, n.target].map(|h| h.map(Handle::slot)),
                        slots,
                    )
                })
                .collect()
        };
        let store = sample();
        let bytes = encode(&store);
        let copy = decode(&bytes).unwrap();
        assert_eq!(facts(&copy), facts(&store));
        assert_eq!(encode(&copy), bytes);
        // Every link belongs to the new store, whatever the order of slots.
        for node in copy.nodes() {
            let ends = [node.parent, node.source, node.target];
            for &h in ends.iter().flatten().chain(&node.children) {
                assert!(copy.get(h).is_ok());
                assert!(store.get(h).is_err());
            }
        }
        let mut fixed = Writer::default();
        fixed.nodes(&store, 0..store.nodes().len());
        assert!(bytes.len() * 2 < fixed.bytes.len());
    }

    #[test]
    fn altered_nodes_are_refused_or_have_sound_containment() {
        let mut bytes = encode(&sample());
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end]).is_none());
        }
        for at in 0..bytes.len() {
            let original = bytes[at];
            for value in 0..=u8::MAX {
                bytes[at] = value;
                let Some(store) = decode(&bytes) else {
                    continue;
                };
                assert_eq!(encode(&store), bytes, "{value} at {at}");
                for slot in 0..store.nodes().len() {
                    let h = store.at(slot).unwrap();
                    let mut owners = store.nodes().iter().enumerate();
                    let owner = owners.find(|(_, n)| n.children.contains(&h));
                    let parent = store.nodes()[slot].parent;
                    assert_eq!(parent.map(Handle::slot), owner.map(|(i, _)| i));
                    let mut above = parent;
                    for _ in store.nodes() {
                        above = above.and_then(|h| store.nodes()[h.slot()].parent);
                    }
                    assert_eq!(above, None, "a cycle with {value} at {at}");
                }
            }
            bytes[at] = original;
        }
    }

    #[test]
    fn refuses_too_many_nodes_before_allocating() {
        let count = MAX_NODES + 1;
        let mut writer = Writer::default();
        writer.usize(count);
        // Enough bytes that only the limit on nodes can refuse the count.
        let size = writer.bytes.len() + count * MIN_NODE_BYTES;
        writer.bytes.resize(size, 0);
        let mut reader = Reader::new(&writer.bytes);
        assert!(reader.store().is_none());
        assert_eq!(reader.slots.capacity(), 0);
        assert_eq!(reader.rest.len(), count * MIN_NODE_BYTES);
    }

    #[test]
    fn rejects_cycles_apart_from_the_roots() {
        let mut store = sample();
        let [_, feature, member, _] = [0, 1, 2, 3].map(|slot| store.at(slot).unwrap());
        // The package loses the membership, which the feature takes.
        store.nodes_mut()[0].children.clear();
        store.nodes_mut()[feature.slot()].children.push(member);
        assert!(decode(&encode(&store)).is_none());
        // An element that owns itself.
        let mut store = sample();
        let package = store.at(0).unwrap();
        store.nodes_mut()[0].children.push(package);
        assert!(decode(&encode(&store)).is_none());
    }

    #[test]
    fn references_keep_paths_that_differ_from_their_text() {
        let store = sample();
        let [package, feature] = [0, 1].map(|slot| store.at(slot).unwrap());
        let site = |text: &str, global, parts: &[&str]| Site {
            owner: feature,
            field: Field::Type,
            expected: Kind::Type,
            text: text.into(),
            span: SourceSpan { start: 7, end: 9 },
            position: 2,
            revision: 300,
            target: Some(package),
            installed: Some(Field::Target),
            given: true,
            path: Arc::new(SitePath {
                global,
                parts: parts.iter().map(|&p| p.to_owned()).collect(),
            }),
        };
        let mut bare = site("A", false, &["A"]);
        bare.span = SourceSpan::ABSENT;
        bare.target = None;
        bare.installed = None;
        bare.given = false;
        let sites = [
            bare,
            site("A::B", false, &["A", "B"]),
            site("A::'b c'", false, &["A", "b c"]),
            site("A", false, &["Renamed"]),
            site("$::A", true, &["A"]),
            site("", false, &[]),
        ];
        let encode = |sites: &[Site]| {
            let mut writer = Writer::default();
            writer.store(&store);
            writer.vec(sites, |w, site| w.site(site));
            writer.bytes
        };
        let decode = |bytes: &[u8]| {
            let mut reader = Reader::new(bytes);
            let store = reader.store()?;
            let sites = reader.vec(Reader::site)?;
            reader.done().then_some((store, sites))
        };
        let mut bytes = encode(&sites);
        let (copy, restored) = decode(&bytes).unwrap();
        assert_eq!(restored.len(), sites.len());
        for (a, b) in restored.iter().zip(&sites) {
            assert!(copy.get(a.owner).is_ok());
            assert_eq!(a.owner.slot(), b.owner.slot());
            assert_eq!(a.target.map(Handle::slot), b.target.map(Handle::slot));
            assert_eq!((a.field, a.expected), (b.field, b.expected));
            assert_eq!((&a.text, a.span), (&b.text, b.span));
            assert_eq!((a.position, a.revision), (b.position, b.revision));
            assert_eq!((a.installed, a.given), (b.installed, b.given));
            assert_eq!(a.path.global, b.path.global);
            assert_eq!(a.path.parts, b.path.parts);
        }
        let start = {
            let mut writer = Writer::default();
            writer.store(&store);
            writer.bytes.len()
        };
        for end in start..bytes.len() {
            assert!(decode(&bytes[..end]).is_none());
        }
        for at in start..bytes.len() {
            let original = bytes[at];
            for value in 0..=u8::MAX {
                bytes[at] = value;
                if let Some((_, sites)) = decode(&bytes) {
                    assert_eq!(encode(&sites), bytes, "{value} at {at}");
                }
            }
            bytes[at] = original;
        }
    }
}
