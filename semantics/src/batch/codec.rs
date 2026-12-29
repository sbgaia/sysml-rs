//! Binary records for local caches. Handles on disk are slot
//! numbers. Only a fresh store can issue the handles used after a reload.
mod compact;
mod group;
mod prepared;
pub(super) use compact::MAX_NODES;
use group::Group;
use std::ops::Range;

use super::lazy::{Rows, Values};
use super::{Document, Extra, Site, SitePath};
use crate::sources::{Source, SourceRole};
use crate::{Handle, Kind, Store, Visibility, KINDS};
use std::sync::Arc;
use sysml_model::{Assignment, Field, Id, Node, SourceSpan, Value};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Writer {
    pub(super) bytes: Vec<u8>,
    group: Option<Group>,
    // Set by a whole store. Its elements and references are then compact.
    compact: bool,
}

impl Writer {
    pub(super) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub(super) fn bool(&mut self, value: bool) {
        self.u8(value.into());
    }

    pub(super) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn usize(&mut self, value: usize) {
        self.u64(value as u64);
    }

    fn blob(&mut self, bytes: &[u8]) {
        self.usize(bytes.len());
        self.bytes.extend_from_slice(bytes);
    }

    pub(super) fn string(&mut self, value: &str) {
        self.blob(value.as_bytes());
    }

    pub(super) fn vec<T>(&mut self, values: &[T], mut put: impl FnMut(&mut Self, &T)) {
        self.usize(values.len());
        for value in values {
            put(self, value);
        }
    }

    pub(super) fn handle(&mut self, h: Handle) {
        let slot = self
            .group
            .as_mut()
            .map_or(h.slot() as u32, |g| g.address(h));
        self.u32(slot);
    }

    pub(super) fn optional_handle(&mut self, h: Option<Handle>) {
        self.bool(h.is_some());
        if let Some(h) = h {
            self.handle(h);
        }
    }

    pub(super) fn handles(&mut self, values: &[Handle]) {
        self.vec(values, |w, &h| w.handle(h));
    }

    pub(super) fn pairs(&mut self, values: &[(Handle, Handle)]) {
        self.vec(values, |w, &(a, b)| {
            w.handle(a);
            w.handle(b);
        });
    }

    pub(super) fn kind(&mut self, kind: Kind) {
        self.u8(kind as u8);
    }

    pub(super) fn field(&mut self, field: Field) {
        self.u8(field as u8);
    }

    /// Start a full snapshot. The records after it can only be read by a
    /// [Reader] that restored this store.
    pub(super) fn store(&mut self, store: &Store) {
        self.compact = true;
        self.compact_nodes(store);
    }

    // The nodes of a group.
    fn nodes(&mut self, store: &Store, slots: Range<usize>) {
        // Put all metaclasses first so forward references work.
        let nodes = &store.nodes()[slots];
        self.vec(nodes, |w, node| w.kind(node.kind));
        for node in nodes {
            self.string(&node.name);
            self.bool(node.short.is_some());
            if let Some(name) = &node.short {
                self.string(name);
            }
            self.u8(node.visibility as u8);
            self.bool(node.is_end);
            self.bool(node.owned_as_related);
            self.bool(node.has_name);
            self.bool(node.may_redefine);
            self.optional_handle(node.source);
            self.optional_handle(node.target);
            self.handles(&node.children);
        }
    }

    pub(super) fn document(&mut self, doc: &Document) {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            self.blob(doc.source.path.as_os_str().as_bytes());
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let path: Vec<u8> = doc
                .source
                .path
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect();
            self.blob(&path);
        }
        #[cfg(not(any(unix, windows)))]
        self.string(&doc.source.path.to_string_lossy());
        self.bool(doc.source.role == SourceRole::Library);
        self.string(doc.source.entry);
        self.handle(doc.root);
        let base = self.group.as_ref().map_or(0, |g| g.slots.start);
        self.usize(doc.slots.start - base);
        self.usize(doc.slots.end - base);
        // Binding captures the text IDs before changing a name. Unchanged
        // documents can still derive them lazily from their records.
        self.bool(doc.altered);
        if doc.altered {
            self.vec(doc.ids.get().map_or(&[], |ids| ids.as_ref()), |w, id| {
                w.bool(id.is_some());
                if let Some(id) = id {
                    w.bytes.extend_from_slice(id.as_bytes());
                }
            });
        }
    }

    fn span(&mut self, span: SourceSpan) {
        self.u32(span.start);
        self.u32(span.end);
    }

    pub(super) fn site(&mut self, site: &Site) {
        if self.compact {
            return self.compact_site(site);
        }
        self.handle(site.owner);
        self.field(site.field);
        self.kind(site.expected);
        self.string(&site.text);
        self.span(site.span);
        self.usize(site.position);
        self.u32(site.revision);
        self.optional_handle(site.target);
        self.bool(site.installed.is_some());
        if let Some(field) = site.installed {
            self.field(field);
        }
        self.bool(site.given);
        self.bool(site.path.global);
        self.vec(&site.path.parts, |w, part| w.string(part));
    }

    pub(super) fn extra(&mut self, extra: &Extra) {
        let encoded = extra.values.encoded();
        if self.compact {
            // Only a row with assignments stays encoded.
            let filled = encoded.is_some() || !extra.values().is_empty();
            self.marked_span(extra.span, filled);
            if !filled {
                return;
            }
        } else {
            self.span(extra.span);
        }
        // Both formats share these bytes, so an undecoded row fits in either.
        match encoded {
            Some(bytes) => self.bytes.extend_from_slice(bytes),
            None => self.assignments(extra.values()),
        }
    }

    fn assignments(&mut self, values: &[Assignment]) {
        self.vec(values, |w, assignment| {
            w.field(assignment.field);
            match &assignment.value {
                Value::Text(value) => {
                    w.u8(0);
                    w.string(value);
                }
                Value::Flag(value) => {
                    w.u8(1);
                    w.bool(*value);
                }
                Value::Element(id) => {
                    w.u8(2);
                    w.u32(id.0);
                }
                Value::Projected(id) => {
                    w.u8(3);
                    w.u32(id.0);
                }
            }
        });
    }
}

// A checked assignment value that still borrows its text.
enum RawValue<'a> {
    Text(&'a str),
    Flag(bool),
    Element(Id),
    Projected(Id),
}

// Every node has one owner at most. Any cycle is then out of reach from the
// roots.
fn acyclic(nodes: &[Node], locals: &[Handle]) -> bool {
    let mut pending: Vec<_> = locals
        .iter()
        .copied()
        .filter(|h| nodes[h.slot()].parent.is_none())
        .collect();
    let mut seen = 0;
    while let Some(h) = pending.pop() {
        pending.extend_from_slice(&nodes[h.slot()].children);
        seen += 1;
    }
    seen == locals.len()
}

pub(super) struct Reader<'a> {
    rest: &'a [u8],
    slots: Vec<Handle>,
    local: Range<usize>,
    // See [Writer].
    compact: bool,
}

impl<'a> Reader<'a> {
    pub(super) fn new(rest: &'a [u8]) -> Self {
        Self {
            rest,
            slots: Vec::new(),
            local: 0..0,
            compact: false,
        }
    }

    // Completion rows at the end of a payload can only name library slots.
    pub(super) fn limit_handles(&mut self, slots: usize) {
        self.slots.truncate(slots);
    }

    pub(super) fn done(&self) -> bool {
        self.rest.is_empty()
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.rest.split_at_checked(n)?;
        self.rest = rest;
        Some(bytes)
    }

    pub(super) fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub(super) fn bool(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub(super) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub(super) fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    pub(super) fn usize(&mut self) -> Option<usize> {
        self.u64()?.try_into().ok()
    }

    // Every record occupies at least one byte.
    pub(super) fn len(&mut self) -> Option<usize> {
        let len = self.usize()?;
        (len <= self.rest.len()).then_some(len)
    }

    fn blob(&mut self) -> Option<&'a [u8]> {
        let n = self.len()?;
        self.take(n)
    }

    fn text(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.blob()?).ok()
    }

    pub(super) fn string(&mut self) -> Option<String> {
        self.text().map(str::to_owned)
    }

    pub(super) fn vec<T>(&mut self, mut get: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let count = self.len()?;
        // Never reserve an arbitrarily large buffer from a count alone.
        let mut values = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            values.push(get(self)?);
        }
        Some(values)
    }

    pub(super) fn handle(&mut self) -> Option<Handle> {
        let slot = self.u32()?;
        self.slots.get(slot as usize).copied()
    }

    pub(super) fn optional_handle(&mut self) -> Option<Option<Handle>> {
        Some(if self.bool()? {
            Some(self.handle()?)
        } else {
            None
        })
    }

    pub(super) fn handles(&mut self) -> Option<Vec<Handle>> {
        self.vec(Self::handle)
    }

    pub(super) fn pairs(&mut self) -> Option<Vec<(Handle, Handle)>> {
        self.vec(|r| Some((r.handle()?, r.handle()?)))
    }

    pub(super) fn kind(&mut self) -> Option<Kind> {
        KINDS.get(self.u8()? as usize).copied()
    }

    pub(super) fn field(&mut self) -> Option<Field> {
        Field::from_index(self.u8()?)
    }

    pub(super) fn store(&mut self) -> Option<Store> {
        let mut store = Store::new().ok()?;
        self.compact = true;
        self.compact_nodes(&mut store)?;
        Some(store)
    }

    pub(super) fn allocate_group(&mut self, store: &mut Store) -> Option<Range<usize>> {
        let start = store.nodes().len();
        let count = self.len()?;
        // One kind, two lengths, six flags including visibility, and two
        // optional endpoint markers, even on an empty node.
        const MIN_NODE_BYTES: usize = 1 + 2 * 8 + 6 + 2;
        if count > self.rest.len() / MIN_NODE_BYTES || start.checked_add(count)? > u32::MAX as usize
        {
            return None;
        }
        store.reserve(count);
        self.slots = Vec::with_capacity(count);
        for _ in 0..count {
            let handle = store.create(self.kind()?, String::new()).ok()?;
            self.slots.push(handle);
        }
        self.local = start..start + count;
        Some(self.local.clone())
    }

    fn read_nodes(&mut self, store: &mut Store) -> Option<()> {
        let count = self.local.len();
        for node in store.nodes_mut().get_mut(self.local.clone())? {
            node.name = self.string()?;
            if self.bool()? {
                node.short = Some(self.string()?);
            }
            node.visibility = match self.u8()? {
                0 => Visibility::Public,
                1 => Visibility::Protected,
                2 => Visibility::Private,
                _ => return None,
            };
            node.is_end = self.bool()?;
            node.owned_as_related = self.bool()?;
            node.has_name = self.bool()?;
            node.may_redefine = self.bool()?;
            node.source = self.optional_handle()?;
            node.target = self.optional_handle()?;
            node.children = self.handles()?;
        }

        // Derive the inverse containment links and reject multiple owners.
        let nodes = store.nodes_mut();
        let locals = &self.slots[..count];
        for &parent in locals {
            for i in 0..nodes[parent.slot()].children.len() {
                let child = nodes[parent.slot()].children[i];
                if !self.local.contains(&child.slot())
                    || nodes[child.slot()].parent.replace(parent).is_some()
                {
                    return None;
                }
            }
        }
        acyclic(nodes, locals).then_some(())
    }

    pub(super) fn document(&mut self) -> Option<Document> {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::OsStr::from_bytes(self.blob()?).into()
        };
        #[cfg(windows)]
        let path = {
            use std::os::windows::ffi::OsStringExt;
            let (words, tail) = self.blob()?.as_chunks::<2>();
            if !tail.is_empty() {
                return None;
            }
            let path: Vec<_> = words.iter().copied().map(u16::from_le_bytes).collect();
            std::ffi::OsString::from_wide(&path).into()
        };
        #[cfg(not(any(unix, windows)))]
        let path = self.string()?.into();
        let role = if self.bool()? {
            SourceRole::Library
        } else {
            SourceRole::Model
        };
        let entry = match self.blob()? {
            b"sysml" => "sysml",
            b"kerml" => "kerml",
            _ => return None,
        };
        let root = self.handle()?;
        let base = self.local.start;
        let slots = base.checked_add(self.usize()?)?..base.checked_add(self.usize()?)?;
        if !slots.contains(&root.slot()) || slots.end > self.local.end {
            return None;
        }
        let source = Source { path, role, entry };
        let mut doc = Document::new(source, root, slots, Default::default());
        doc.altered = self.bool()?;
        if doc.altered {
            let ids = self.vec(|r| {
                Some(if r.bool()? {
                    Some(Uuid::from_slice(r.take(16)?).ok()?)
                } else {
                    None
                })
            })?;
            // Only library sources receive path IDs. Binding can also
            // replace an unnamed member in an ordinary model.
            let expected = if role == SourceRole::Library {
                doc.slots.len()
            } else {
                0
            };
            if ids.len() != expected {
                return None;
            }
            doc.ids = super::identity::path_ids(ids);
        } else if role == SourceRole::Model {
            doc.ids = super::identity::path_ids([]);
        }
        Some(doc)
    }

    fn span(&mut self) -> Option<SourceSpan> {
        let start = self.u32()?;
        let end = self.u32()?;
        (start <= end).then_some(SourceSpan { start, end })
    }

    pub(super) fn site(&mut self) -> Option<Site> {
        if self.compact {
            return self.compact_site();
        }
        Some(Site {
            owner: self.handle()?,
            field: self.field()?,
            expected: self.kind()?,
            text: self.string()?,
            span: self.span()?,
            position: self.usize()?,
            revision: self.u32()?,
            target: self.optional_handle()?,
            installed: if self.bool()? {
                Some(self.field()?)
            } else {
                None
            },
            given: self.bool()?,
            path: Arc::new(SitePath {
                global: self.bool()?,
                parts: self.vec(Self::string)?,
            }),
        })
    }

    /// The record of one element in a group.
    pub(super) fn extra(&mut self) -> Option<Extra> {
        let span = self.span()?;
        let values = self.assignments(self.local.len())?;
        Some(Extra::new(span, values))
    }

    /// The compact records of a whole snapshot, one for each element. All
    /// assignments are checked here but decoded when first read.
    pub(super) fn extras(&mut self) -> Option<Vec<Extra>> {
        let slots = self.local.len();
        if self.len()? != slots {
            return None;
        }
        let mut extras = Vec::with_capacity(slots);
        let mut rows = Rows::new(slots);
        let mut filled = Vec::new();
        for slot in 0..slots {
            let (span, has_values) = self.marked_span()?;
            extras.push(Extra::new(span, Vec::new()));
            if !has_values {
                continue;
            }
            let before = self.rest;
            let (count, elements) = self.check_assignments(slots)?;
            if count == 0 {
                return None;
            }
            rows.push(&before[..before.len() - self.rest.len()], elements)?;
            filled.push(slot);
        }
        let rows = rows.finish();
        for (row, slot) in (0..).zip(filled) {
            extras[slot].values = Values::Deferred(rows.clone(), row);
        }
        Some(extras)
    }

    // The only grammar of an assignment, whether it is kept or just checked.
    fn assignment(&mut self, slots: usize) -> Option<(Field, RawValue<'a>)> {
        let field = self.field()?;
        let value = match self.u8()? {
            0 => RawValue::Text(self.text()?),
            1 => RawValue::Flag(self.bool()?),
            tag @ (2 | 3) => {
                let id = Id(self.u32()?);
                if id.0 as usize >= slots {
                    return None;
                }
                if tag == 2 {
                    RawValue::Element(id)
                } else {
                    RawValue::Projected(id)
                }
            }
            _ => return None,
        };
        Some((field, value))
    }

    // The number of assignments and one past the largest element index. An
    // index is below the slot count, which itself fits in 32 bits.
    fn check_assignments(&mut self, slots: usize) -> Option<(usize, u32)> {
        let count = self.len()?;
        let mut elements = 0;
        for _ in 0..count {
            if let (_, RawValue::Element(id)) = self.assignment(slots)? {
                elements = elements.max(id.0 + 1);
            }
        }
        Some((count, elements))
    }

    pub(super) fn assignments(&mut self, slots: usize) -> Option<Vec<Assignment>> {
        self.vec(|r| {
            let (field, value) = r.assignment(slots)?;
            let value = match value {
                RawValue::Text(text) => Value::Text(text.to_owned()),
                RawValue::Flag(flag) => Value::Flag(flag),
                RawValue::Element(id) => Value::Element(id),
                RawValue::Projected(id) => Value::Projected(id),
            };
            Some(Assignment { field, value })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_primitives_and_counts() {
        assert!(Reader::new(&[2]).bool().is_none());
        assert!(Reader::new(&[255]).field().is_none());
        assert!(Reader::new(&[255]).kind().is_none());
        assert!(Reader::new(&[255; 8]).store().is_none());
        assert!(Reader::new(&[255; 8]).handles().is_none());
        let mut writer = Writer::default();
        writer.blob(&[255]);
        assert!(Reader::new(&writer.bytes).string().is_none());
    }

    fn records() -> Vec<u8> {
        let values = [
            (Field::Value, Value::Text("né".into())),
            (Field::IsEnd, Value::Flag(true)),
            (Field::Source, Value::Element(Id(1))),
            (Field::Target, Value::Projected(Id(2))),
        ];
        let values = values.map(|(field, value)| Assignment { field, value });
        let span = SourceSpan { start: 1, end: 4 };
        encode_records(&[
            Extra::new(span, values.to_vec()),
            Extra::new(SourceSpan::ABSENT, Vec::new()),
            Extra::new(span, values[1..2].to_vec()),
        ])
    }

    fn encode_records(records: &[Extra]) -> Vec<u8> {
        let mut writer = Writer {
            compact: true,
            ..Writer::default()
        };
        writer.vec(records, |w, record| w.extra(record));
        writer.bytes
    }

    fn deferred(bytes: &[u8]) -> Option<Vec<Extra>> {
        let mut reader = Reader::new(bytes);
        reader.local = 0..3;
        let records = reader.extras()?;
        reader.done().then_some(records)
    }

    #[test]
    fn deferred_records_share_decoding_and_isolate_edits() {
        let bytes = records();
        let first = deferred(&bytes).unwrap();
        let pending = |records: &[Extra]| -> Vec<_> {
            records.iter().map(|r| r.values.is_undecoded()).collect()
        };
        // Neither checks, writing nor an edit of a copy decode the original.
        assert!(first[0].values.within(2));
        assert!(!first[0].values.within(1));
        assert!(first[1].values.within(0));
        assert_eq!(encode_records(&first), bytes);
        let mut edited = first.clone();
        edited[0].values_mut().remove(0);
        edited[1].values_mut().push(Assignment {
            field: Field::IsEnd,
            value: Value::Flag(false),
        });
        assert_eq!(pending(&first), [true, false, true]);
        assert_eq!(edited[0].values().len(), 3);
        assert!(!edited[0].values.within(1));
        assert_eq!(edited[1].values().len(), 1);

        let second = first.clone();
        let text = &second[0].values()[0].value;
        assert_eq!(*text, Value::Text("né".into()));
        assert_eq!(first[0].values().as_ptr(), second[0].values().as_ptr());
        assert_eq!(pending(&first), [false, false, true]);
        assert!(first[1].values().is_empty());
        assert_eq!(encode_records(&first), bytes);

        // The same holds for a row that was read before its edit.
        let mut later = second.clone();
        later[0].values_mut().clear();
        assert!(later[0].values().is_empty());
        assert_eq!(second[0].values().len(), 4);
    }

    #[test]
    fn deferred_records_refuse_what_immediate_decoding_refuses() {
        let immediate = |bytes: &[u8]| {
            let mut reader = Reader::new(bytes);
            reader.local = 0..3;
            let records = reader.vec(|r| {
                let (span, filled) = r.marked_span()?;
                let values = if filled {
                    r.assignments(3)?
                } else {
                    Vec::new()
                };
                (values.is_empty() != filled).then(|| Extra::new(span, values))
            })?;
            (records.len() == 3 && reader.done()).then_some(records)
        };
        let mut bytes = records();
        for end in 0..bytes.len() {
            assert!(deferred(&bytes[..end]).is_none());
        }
        for at in 0..bytes.len() {
            let original = bytes[at];
            for value in 0..=u8::MAX {
                bytes[at] = value;
                let expected = immediate(&bytes);
                let actual = deferred(&bytes);
                assert_eq!(actual.is_some(), expected.is_some(), "{value} at {at}");
                let (Some(expected), Some(actual)) = (expected, actual) else {
                    continue;
                };
                for (a, b) in actual.iter().zip(&expected) {
                    assert_eq!(a.span, b.span);
                    for count in 0..4 {
                        assert_eq!(a.values.within(count), b.values.within(count));
                    }
                    let fields = |x: &Extra| -> Vec<_> {
                        let values = x.values().iter();
                        values.map(|v| (v.field, v.value.clone())).collect()
                    };
                    assert_eq!(fields(a), fields(b));
                }
                assert_eq!(encode_records(&actual), bytes);
                assert_eq!(encode_records(&expected), bytes);
            }
            bytes[at] = original;
        }
    }

    #[test]
    fn undecoded_records_fit_in_a_group() {
        let restored = deferred(&records()).unwrap();
        let mut writer = Writer::default();
        writer.vec(&restored, |w, record| w.extra(record));
        // Writing in the other format does not decode them either.
        assert!(restored[0].values.is_undecoded());
        let mut reader = Reader::new(&writer.bytes);
        reader.local = 0..3;
        let copy = reader.vec(Reader::extra).unwrap();
        assert!(reader.done());
        assert_eq!(encode_records(&copy), records());
    }

    #[test]
    fn restores_forward_references_and_rejects_bad_containment() {
        let mut store = Store::new().unwrap();
        let package = store.create(Kind::Package, "P".into()).unwrap();
        let member = store.create(Kind::OwningMembership, String::new()).unwrap();
        store.attach(package, member).unwrap();
        let encode = |store: &Store| {
            let mut writer = Writer::default();
            writer.store(store);
            writer.bytes
        };
        let bytes = encode(&store);
        let copy = Reader::new(&bytes).store().unwrap();
        assert!(copy.get(package).is_err());
        let root = copy.at(0).unwrap();
        let child = copy.at(1).unwrap();
        assert_eq!(copy.get(root).unwrap().children, [child]);
        assert_eq!(copy.get(child).unwrap().parent, Some(root));
        for n in 0..bytes.len() {
            assert!(Reader::new(&bytes[..n]).store().is_none());
        }
        store.nodes_mut()[1].children.push(package);
        assert!(Reader::new(&encode(&store)).store().is_none());
        store.nodes_mut()[1].children.clear();
        store.nodes_mut()[0].children.push(member);
        assert!(Reader::new(&encode(&store)).store().is_none());
    }
}
