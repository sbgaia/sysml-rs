//! JSON interchange for SysML and KerML models.
//!
//! Use [write_source_json] for explicit records and [write_expanded_json]
//! after completion. Read either export with [Interchange]. For the standard
//! serialization of a root namespace use [standard_json] and [read_standard].
//!
//! ```
//! use sysml_semantics::batch::Batch;
//! use sysml_json::{write_source_json, Interchange};
//!
//! let batch = Batch::parse("bike.sysml", "package Bike { part front; }")?;
//! let mut bytes = Vec::new();
//! write_source_json(&batch, &mut bytes)?;
//! let reopened = Interchange::read(&bytes)?.restore(batch.layout()?)?;
//! assert!(reopened.find("Bike::front")?.is_some());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![forbid(unsafe_code)]
mod expanded;
mod inferred;
mod read;
mod references;
mod restore;
mod standard;
use batch::{
    interchange::{enumeration, fields, needs_value, redefined_default, Column, Side},
    Batch,
};
pub use batch::{EditState, Layout, MemberName, Reopened, RestoreError};
use builder::{Field, Value};
use read::wire::DESCRIPTION;
pub use read::{Interchange, ReadError};
use references::Place;
pub use standard::{
    read_standard, standard_json, Contents, Derived, Difference, FileError, ImpliedDifference,
    PositionalReference, Reading, Standard, StandardFile,
};
use std::collections::hash_map::{Entry, HashMap};
use std::io::{self, Write};
use std::sync::{mpsc, Mutex};
use std::thread;
use sysml_semantics::{batch, builder, library_ids, sources, Error, Handle, Kind, Result};
use uuid::Uuid;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn invalid_text(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn boolean(out: &mut impl Write, value: bool) -> io::Result<()> {
    out.write_all(if value { b"true" } else { b"false" })
}

/// An array with a value for each of the items.
fn array<W: Write, T, E: From<io::Error>>(
    out: &mut W,
    items: impl IntoIterator<Item = T>,
    mut write: impl FnMut(&mut W, T) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    out.write_all(b"[")?;
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        write(out, item)?;
    }
    Ok(out.write_all(b"]")?)
}

fn quoted(w: &mut impl Write, value: &str) -> io::Result<()> {
    w.write_all(b"\"")?;
    let mut start = 0;
    for (i, c) in value.bytes().enumerate() {
        if c >= 32 && !matches!(c, b'"' | b'\\') {
            continue;
        }
        w.write_all(&value.as_bytes()[start..i])?;
        match c {
            b'"' | b'\\' => w.write_all(&[b'\\', c])?,
            b'\n' => w.write_all(b"\\n")?,
            b'\r' => w.write_all(b"\\r")?,
            b'\t' => w.write_all(b"\\t")?,
            8 => w.write_all(b"\\b")?,
            12 => w.write_all(b"\\f")?,
            _ => write!(w, "\\u{c:04x}")?,
        }
        start = i + 1;
    }
    w.write_all(&value.as_bytes()[start..])?;
    w.write_all(b"\"")
}

/// See [Batch::description].
fn write_description(out: &mut impl Write, text: Option<&str>) -> io::Result<()> {
    let Some(text) = text else { return Ok(()) };
    write!(out, ",\"{DESCRIPTION}\":")?;
    quoted(out, text)
}

/// KerML integers have no machine-word limit. Strip lexical leading
/// zeroes so every emitted integer is a valid JSON number.
fn integer(out: &mut impl Write, value: &str) -> io::Result<()> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("invalid integer"));
    }
    let canonical = digits.trim_start_matches('0');
    if canonical.is_empty() {
        return out.write_all(b"0");
    }
    if value.starts_with('-') {
        out.write_all(b"-")?;
    }
    out.write_all(canonical.as_bytes())
}

/// Preserve the shortest fixed or scientific spelling real writers use,
/// including a decimal point when fixed notation would look integral.
/// A longer number is written in full, because the literal stands for it.
fn real(out: &mut impl Write, text: &str) -> io::Result<()> {
    let value: f64 = text.parse().map_err(|_| invalid("invalid number"))?;
    if !value.is_finite() {
        return Err(invalid("non-finite number"));
    }
    let plain = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        value.to_string()
    };
    let decimal = format!("{value:e}");
    let (mantissa, exponent) = decimal
        .split_once('e')
        .ok_or_else(|| invalid("missing exponent"))?;
    let exponent: i32 = exponent.parse().map_err(|_| invalid("invalid exponent"))?;
    let number = builder::digits;
    if let Some((digits, power)) = number(text).filter(|_| number(text) != number(&decimal)) {
        return write!(out, "{digits}e{power:+03}");
    }
    let scientific = format!("{mantissa}e{exponent:+03}");
    if scientific.len() < plain.len() {
        out.write_all(scientific.as_bytes())
    } else {
        out.write_all(plain.as_bytes())?;
        if !plain.contains('.') {
            out.write_all(b".0")?;
        }
        Ok(())
    }
}

/// What an export does about references that are still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenReferences {
    /// Omit their targets. Refuse answers that depend on them.
    Strict,
    /// Omit their targets, and withhold and report the answers.
    Dropped,
    /// Like Dropped, and write the text of every lexical reference.
    Kept,
}

/// Records that a thread writes to memory at once.
const PART: usize = 256;

struct Projection<'a> {
    batch: &'a Batch,
    names: batch::Names<'a>,
    ids: Vec<Uuid>,
    library: Vec<Option<bool>>,
    shorthand: HashMap<Handle, Handle>,
    many: HashMap<(Handle, Side), Vec<Handle>>,
    // Site indices by element, only for the profile retaining spellings.
    sites: HashMap<Handle, Vec<usize>>,
    lenient: bool,
    // Generated records whose ID waits for a name.
    provisional: Vec<Handle>,
    // By slot, the elements without a record.
    left_out: &'a [bool],
    descriptions: Mutex<HashMap<Handle, Option<String>>>,
}

impl<'a> Projection<'a> {
    fn new(batch: &'a Batch, open: OpenReferences, left_out: &'a [bool]) -> io::Result<Self> {
        let lenient = open != OpenReferences::Strict;
        if !batch.is_bound() {
            return Err(invalid("batch has not been bound"));
        }
        let ids = if lenient {
            batch.provisional_ids()
        } else {
            batch.element_ids().map(|ids| (ids, Vec::new()))
        };
        let (ids, provisional) = ids.map_err(|e| match e {
            crate::Error::Duplicate => invalid("duplicate elementId in model"),
            crate::Error::Pending => invalid("elementId requires resolved names"),
            _ => invalid("cannot assign elementId"),
        })?;
        // Library membership follows containment, even in detached trees.
        let nodes = batch.nodes();
        let mut library = vec![None; nodes.len()];
        let mut path = Vec::new();
        for start in 0..nodes.len() {
            let mut slot = start;
            let inside = loop {
                if let Some(known) = library[slot] {
                    break known;
                }
                path.push(slot);
                match nodes[slot].parent {
                    _ if nodes[slot].kind.is_a(Kind::LibraryPackage) => break true,
                    Some(parent) => slot = parent.slot(),
                    None => break false,
                }
            };
            for slot in path.drain(..) {
                library[slot] = Some(inside);
            }
        }
        let many = batch.multi_ends();
        let shorthand = batch
            .succession_references()
            .map_err(|_| invalid("unavailable succession sources"))?
            .into_iter()
            .collect();
        let mut sites = HashMap::<_, Vec<_>>::new();
        if open == OpenReferences::Kept {
            for (i, site) in batch.references().iter().enumerate() {
                sites.entry(site.owner).or_default().push(i);
            }
        }
        Ok(Self {
            batch,
            ids,
            sites,
            lenient,
            provisional,
            left_out,
            descriptions: Mutex::default(),
            library,
            many,
            shorthand,
            names: batch.names().map_err(|_| invalid("names unavailable"))?,
        })
    }

    // A name that waits for an open reference is absent from a lenient
    // export. Both spellings make a single report.
    fn settled<'n>(
        &self,
        h: Handle,
        field: Field,
        name: crate::Result<Option<&'n str>>,
        pending: &mut Vec<(Handle, Field)>,
    ) -> crate::Result<Option<&'n str>> {
        if !self.lenient {
            return name;
        }
        let name = references::pending(name)?;
        if name.is_none() && pending.last() != Some(&(h, field)) {
            pending.push((h, field));
        }
        Ok(name.flatten())
    }

    fn reference(&self, out: &mut impl Write, h: Handle) -> io::Result<()> {
        // One write costs less than one for each piece.
        let mut text = *br#"{"@id":"00000000-0000-0000-0000-000000000000""#;
        let id = self.ids[h.slot()].as_hyphenated();
        id.encode_lower(&mut text[8..44]);
        out.write_all(&text)?;
        if self.left_out.get(h.slot()) == Some(&true) {
            let mut known = self.descriptions.lock().unwrap();
            let text = match known.entry(h) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(place) => place.insert(
                    (self.batch.description(h))
                        .map_err(|_| invalid("an element of the library has no description"))?,
                ),
            };
            write_description(out, text.as_deref())?;
        }
        out.write_all(b"}")
    }

    fn list(&self, out: &mut impl Write, items: impl Iterator<Item = Handle>) -> io::Result<()> {
        array(out, items, |out, h| self.reference(out, h))
    }

    /// Collect the answers of the record that wait for a reference.
    fn payload(
        &self,
        out: &mut Vec<u8>,
        h: Handle,
        pending: &mut Vec<(Handle, Field)>,
    ) -> io::Result<()> {
        let nodes = self.batch.nodes();
        let item = &nodes[h.slot()];
        let kind = item.kind;
        let id = self.ids[h.slot()];
        let values = self.batch.assignments_at(h).unwrap_or_default();
        let assigned = |f| values.iter().find(|a| a.field == f).map(|a| &a.value);
        let text = |f| match assigned(f) {
            Some(Value::Text(s)) => Some(s.as_str()),
            _ => None,
        };
        let membership = kind.is_a(Kind::Membership);
        let mut buffer = Uuid::encode_buffer();
        let id = id.as_hyphenated().encode_lower(&mut buffer).as_bytes();
        out.write_all(br#"{"payload":{"@type":""#)?;
        out.write_all(kind.name().as_bytes())?;
        out.write_all(br#"","@id":""#)?;
        out.write_all(id)?;
        out.write_all(b"\"")?;
        let structural = if kind.is_a(Kind::Connector) || kind.is_a(Kind::Association) {
            Some(
                self.batch
                    .participants(h, &self.shorthand, self.lenient)
                    .map_err(|_| invalid("malformed association or connector ends"))?,
            )
        } else {
            None
        };
        let names = membership.then(|| self.names.member(h));
        let names = names.unwrap_or(Ok((None, None)));
        for &column in fields::columns(kind) {
            let mut key = || -> io::Result<()> {
                // Every emitted column follows @id or another column.
                out.write_all(b",\"")?;
                out.write_all(column.name().as_bytes())?;
                out.write_all(b"\":")
            };
            use Column::*;
            match column {
                Identity => {
                    key()?;
                    out.write_all(b"\"")?;
                    out.write_all(id)?;
                    out.write_all(b"\"")?;
                }
                Library => {
                    key()?;
                    boolean(out, self.library[h.slot()] == Some(true))?;
                }
                Owner | OwningRelationship | OwningRelatedElement | ImportedElement => {
                    let value = match column {
                        Owner => self.batch.structural_owner(h),
                        OwningRelationship => self.batch.owning_relationship(h),
                        OwningRelatedElement => self.batch.owning_related_element(h),
                        ImportedElement => self.batch.imported_element(h),
                        _ => unreachable!(),
                    };
                    if let Some(value) = value {
                        key()?;
                        self.reference(out, value)?;
                    }
                }
                Owned(field) => {
                    key()?;
                    let related = field == Field::OwnedRelatedElement;
                    self.list(out, self.batch.related_children(h, related))?;
                }
                End(column_field, side, many) => {
                    let single = if side == Side::Source {
                        item.source
                    } else {
                        item.target
                    };
                    if many {
                        key()?;
                        if let Some(ends) = &structural {
                            let values = references::end_list(ends, side);
                            if values.contains(&None) {
                                pending.push((h, column_field));
                            }
                            self.list(out, values.iter().flatten().copied())?;
                        } else if let Some(items) = self.many.get(&(h, side)) {
                            self.list(out, items.iter().copied())?;
                        } else {
                            self.list(out, single.into_iter())?;
                        }
                    } else if let Some(target) = single {
                        key()?;
                        self.reference(out, target)?;
                    }
                }
                Text(field, default) => {
                    let value = match field {
                        Field::DeclaredName if !membership => {
                            item.has_name.then_some(item.name.as_str())
                        }
                        Field::DeclaredShortName | Field::ReqId if !membership => {
                            item.short.as_deref()
                        }
                        Field::Visibility => Some(self.batch.visibility_name(h)),
                        Field::Direction => self.batch.scalar_text(h, field),
                        Field::MemberName => self
                            .settled(h, field, names.map(|n| n.0), pending)
                            .map_err(|_| invalid("member name pending"))?,
                        Field::MemberShortName => self
                            .settled(h, Field::MemberName, names.map(|n| n.1), pending)
                            .map_err(|_| invalid("member short name pending"))?,
                        _ => text(field),
                    }
                    .or(default.filter(|_| !needs_value(column)));
                    if let Some(value) = value {
                        key()?;
                        quoted(out, value)?;
                    }
                }
                Texts(field) => {
                    key()?;
                    let given = values.iter().filter(|a| a.field == field);
                    array(out, given, |out, a| match &a.value {
                        Value::Text(value) => quoted(out, value),
                        _ => Err(invalid("expected a string")),
                    })?;
                }
                Boolean(field, _)
                    if needs_value(column) && !values.iter().any(|a| a.field == field) => {}
                Boolean(field, default) => {
                    key()?;
                    let mut value = self.batch.read_boolean(h, field, default);
                    if self.lenient && matches!(value, Err(crate::Error::Pending)) {
                        pending.push((h, field));
                        value = Ok(h.slot() < self.batch.explicit_elements().len()
                            && self.batch.flag(h, field));
                    }
                    let value = value.map_err(|_| invalid("boolean property unavailable"))?;
                    boolean(out, value)?;
                }
                Integer(field) => {
                    if let Some(value) = text(field) {
                        key()?;
                        integer(out, value)?;
                    }
                }
                Real(field) => {
                    if let Some(value) = text(field) {
                        key()?;
                        real(out, value)?;
                    }
                }
            }
        }
        if let Some(sites) = self.sites.get(&h) {
            let [clients, suppliers] = [Field::Client, Field::Supplier]
                .map(|field| kind == Kind::Dependency && self.batch.needs_places(sites, h, field));
            let texts = sites.iter().map(|&i| {
                let site = &self.batch.references()[i];
                let place = match site.field {
                    Field::Client if clients => site.target,
                    Field::Supplier if suppliers => site.target,
                    _ if site.given() => site.target,
                    _ => return (site.field, site.text.as_str(), Place::Implied),
                };
                let place =
                    place.map_or(Place::Open, |h| Place::At(self.ids[h.slot()].to_string()));
                (site.field, site.text.as_str(), place)
            });
            references::write(out, texts)?;
        }
        out.write_all(br#"},"identity":{"@id":""#)?;
        out.write_all(id)?;
        out.write_all(br#""}}"#)
    }
}

/// Write a source export with this treatment of open references. Returns
/// the withheld answers.
pub fn write_source_json_as(
    batch: &Batch,
    out: &mut impl Write,
    open: OpenReferences,
) -> io::Result<Vec<(Handle, Field)>> {
    if batch.is_expanded() || batch.is_partially_expanded() {
        return Err(invalid(
            "source-only export requires a pre-completion batch",
        ));
    }
    write_graph_json(batch, out, open, &[])
}

/// Write strict source payloads in construction order. Unresolved slots
/// retain no target. Use [crate::write_source_json_with_references] to
/// keep their spelling.
pub fn write_source_json(batch: &Batch, out: &mut impl Write) -> io::Result<()> {
    write_source_json_as(batch, out, OpenReferences::Strict).map(drop)
}

/// Like [crate::write_source_json], with the text of each lexical reference
/// in a trailing `@unresolved` member, as in the native export. Bound
/// references are included. After an edit an open name of a dependency can
/// precede a bound one. Each name is then written as an object with its
/// `text` and the `@id` of its target, if it has one. Read it with [Interchange::read_with_references].
/// Returns each source, target, memberName or derived flag withheld because
/// it depends on an open reference. An empty list or a flag in any other
/// place is an answer.
pub fn write_source_json_with_references(
    batch: &Batch,
    out: &mut impl Write,
) -> io::Result<Vec<(Handle, Field)>> {
    write_source_json_as(batch, out, OpenReferences::Kept)
}

/// Write every record of an expanded batch, including generated
/// memberships and helper elements. This describes the installed
/// relationships, not the coverage of the completion implementation.
pub fn write_expanded_json(batch: &Batch, out: &mut impl Write) -> io::Result<()> {
    write_expanded_json_as(batch, out, OpenReferences::Strict).map(drop)
}

/// Like [crate::write_expanded_json], with the text of each lexical
/// reference in a trailing `@unresolved` member. Returns the withheld
/// answers as for [crate::write_source_json_with_references]. The ID of a
/// generated record can depend on a name that waits for a reference. It
/// is written as if the name were absent and also reported, with
/// [Field::ElementId], since binding the reference can change it.
/// Read it with [Interchange::restore] and [Batch::layout].
pub fn write_expanded_json_with_references(
    batch: &Batch,
    out: &mut impl Write,
) -> io::Result<Vec<(Handle, Field)>> {
    write_expanded_json_as(batch, out, OpenReferences::Kept)
}

/// Like [crate::write_source_json_as] for an expanded batch.
pub fn write_expanded_json_as(
    batch: &Batch,
    out: &mut impl Write,
    open: OpenReferences,
) -> io::Result<Vec<(Handle, Field)>> {
    if !batch.is_expanded() {
        return Err(invalid("expanded export requires batch expansion"));
    }
    write_graph_json(batch, out, open, &[])
}

/// Promote a partial graph and stream it once, like
/// [crate::write_expanded_json_as]. A failed write or flush rolls back the
/// promotion. The caller must discard any partial output.
pub fn write_promoted_json_as(
    batch: &mut Batch,
    out: &mut impl Write,
    open: OpenReferences,
) -> io::Result<Vec<(Handle, Field)>> {
    if !batch.is_partially_expanded() {
        return Err(invalid("promotion requires a partially expanded graph"));
    }
    let mut pending = Vec::new();
    batch.with_completion(
        |error| io::Error::new(io::ErrorKind::InvalidData, error),
        |graph| {
            pending = write_expanded_json_as(graph, out, open)?;
            out.flush()
        },
    )?;
    Ok(pending)
}

fn write_graph_json(
    batch: &Batch,
    out: &mut impl Write,
    open: OpenReferences,
    left_out: &[bool],
) -> io::Result<Vec<(Handle, Field)>> {
    let _index = batch.index_names();
    let projection = Projection::new(batch, open, left_out)?;
    let written = |slot: &usize| left_out.get(*slot) != Some(&true);
    let provisional = projection.provisional.iter().filter(|h| written(&h.slot()));
    let mut pending: Vec<_> = provisional.map(|&h| (h, Field::ElementId)).collect();
    out.write_all(b"[")?;
    let mut slots = batch.export_slots().filter(written);
    let (mut parts, mut texts) = (Vec::new(), Vec::new());
    while slots.clone().next().is_some() {
        // A thread waits until its text is taken, and so few are in memory.
        let (done, text) = mpsc::sync_channel(0);
        parts.push((slots.clone().take(PART), done));
        texts.push(text);
        slots.nth(PART - 1);
    }
    let mut separator = &b"\n"[..];
    let spare = Mutex::new(Vec::new());
    let write = |(): &mut (), (part, done): (_, mpsc::SyncSender<Vec<u8>>)| {
        let mut text: Vec<u8> = spare.lock().unwrap().pop().unwrap_or_default();
        let mut pending = Vec::new();
        for slot in part {
            let h = batch.element_at(slot);
            let h = h.map_err(|_| invalid("invalid source handle"))?;
            projection.payload(&mut text, h, &mut pending)?;
            text.extend_from_slice(b",\n");
        }
        let _ = done.send(text);
        Ok(pending)
    };
    // One thread passes them on, so that more only take more memory.
    let threads = sources::available(batch.thread_limit()).min(4);
    let found: Vec<io::Result<_>> = thread::scope(|scope| {
        let share = || sources::collect(parts, threads, || (), write);
        let found = thread::Builder::new().spawn_scoped(scope, share)?;
        // A failed part sends nothing and is the last one.
        for mut text in texts.into_iter().map_while(|text| text.recv().ok()) {
            out.write_all(std::mem::replace(&mut separator, b",\n"))?;
            out.write_all(&text[..text.len() - 2])?;
            text.clear();
            spare.lock().unwrap().push(text);
        }
        Ok::<_, io::Error>(found.join().unwrap())
    })?;
    for found in found {
        pending.append(&mut found?);
    }
    if separator == b",\n" {
        out.write_all(b"\n")?;
    }
    out.write_all(b"]\n")?;
    Ok(pending)
}
/// Write the model in its present state of completion, like
/// [crate::write_source_json_as] and [crate::write_expanded_json_as], but
/// without the elements of its library sources. A partial completion is
/// completed first. Keep the open references, so that a later reader can
/// name an element that its library lacks.
///
/// A model is refused if it changes its library, since the file has no
/// place for that. It does so if an element of the library was edited,
/// or if a declaration of the model gives a type of the library another
/// general or another domain. A library that was read from JSON is
/// refused too, since it can have such edits. Save these models with
/// their library.
pub fn write_model_json(
    batch: &mut Batch,
    out: &mut impl Write,
    open: OpenReferences,
) -> io::Result<Vec<(Handle, Field)>> {
    batch.require_same_library()?;
    if batch.is_partially_expanded() {
        let mut pending = Vec::new();
        batch.with_completion(
            |error| io::Error::new(io::ErrorKind::InvalidData, error),
            |graph| {
                pending = write_graph_json(graph, out, open, &graph.library_slots())?;
                out.flush()
            },
        )?;
        return Ok(pending);
    }
    write_graph_json(batch, out, open, &batch.library_slots())
}

/// Read a file from [write_model_json]. It refers to the elements
/// of its library by identity, and all that its stated elements name have
/// to be in this library. [Interchange::restore] then gives a model over
/// this library.
///
/// Save a model without its library and open it again over the same library.
///
/// ```
/// use sysml_semantics::batch::Library;
/// use sysml_json::{write_model_json, read_json, OpenReferences};
/// use sysml_semantics::sources::{prepare_buffers, SourceRole};
///
/// let kit = [("kit.sysml", "package Kit { part def Wheel; }")];
/// let library = Library::from_prepared(prepare_buffers(&kit, SourceRole::Library, 1)?)?;
/// let bike = [("bike.sysml", "part front : Kit::Wheel;")];
/// let mut model = library.load_prepared(prepare_buffers(&bike, SourceRole::Model, 1)?)?;
/// let mut saved = Vec::new();
/// write_model_json(&mut model, &mut saved, OpenReferences::Kept)?;
///
/// let file = read_json(&library, &saved)?;
/// let layout = file.inferred_layout("bike.json")?;
/// let again = file.restore(layout)?;
/// assert!(again.references()[0].target.is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_json(
    library: &batch::Library,
    bytes: &[u8],
) -> std::result::Result<Interchange, ReadError> {
    Interchange::read_over(bytes, library)
}
