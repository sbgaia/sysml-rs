//! The standard JSON serialization (KerML 10.4), one array for each root
//! namespace. Every property of an element appears, inherited and redefined
//! ones too, with null for an absent single value. An answer that is not
//! known has no place in this form, so the writer refuses it by name.
#[rustfmt::skip]
mod properties;
mod open;
mod read;
use super::{array, boolean, integer, invalid, invalid_text, quoted, real, Batch, Field, Kind};
use crate::batch::Site;
use crate::batch::{interchange::Walks, properties::LinkRead};
use crate::sources::SourceRole;
use crate::{Error, Handle};
use std::collections::HashMap;
use std::io::{self, Write};

use uuid::Uuid;

use open::Open;
pub use read::{
    read_standard, Difference, FileError, ImpliedDifference, PositionalReference, Reading,
    StandardFile,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Multiplicity {
    One,
    Optional,
    Ordered,
    Unordered,
}

#[derive(Clone, Copy)]
enum Read {
    Link,
    Flag(Field),
    Text(Field),
    Integer,
    Real,
    Computed(Scalar),
}

#[derive(Clone, Copy)]
enum Scalar {
    AliasIds,
    DeclaredName,
    DeclaredShortName,
    ElementId,
    IsLibraryElement,
    IsModelLevelEvaluable,
    IsConjugated,
    IsReference,
    MayTimeVary,
    MemberElementId,
    MemberName,
    MemberShortName,
    Name,
    QualifiedName,
    ShortName,
    Text,
}

struct Property {
    owner: Kind,
    name: &'static str,
    derived: bool,
    multiplicity: Multiplicity,
    read: Read,
}

/// The properties of a metaclass by name. A redefinition with the same name
/// replaces what it redefines.
fn properties(kind: Kind) -> Vec<&'static Property> {
    let mut found: Vec<&Property> = Vec::new();
    for property in properties::PROPERTIES {
        if !kind.is_a(property.owner) {
            continue;
        }
        match found.last_mut() {
            Some(last) if last.name == property.name => {
                if property.owner.is_a(last.owner) {
                    *last = property;
                }
            }
            _ => found.push(property),
        }
    }
    found
}

/// The derived values in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Derived {
    /// None of them. The published schema requires every property, so it
    /// refuses such a file, while the text of the standard allows it.
    Omitted,
    /// Each value that is known. An unknown one is left out by itself.
    Known,
    /// All of them, or the file is not written.
    All,
}

/// What a file says beyond the stored facts, as in the includesDerived and
/// includesImplied metadata of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contents {
    pub derived: Derived,
    /// Write the implied relationships. Derived values depend on this choice
    /// (KerML 8.3.1), so they always describe the relationships in the file.
    pub implied: bool,
}

/// A model prepared for writing any of its documents.
pub struct Standard<'a> {
    batch: &'a Batch,
    names: crate::batch::Names<'a>,
    contents: Contents,
    ids: Vec<Uuid>,
    standing: Vec<Standing>,
    open: Open<'a>,
}

/// Whether a file can refer to an element by its elementId.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    Lasting,
    /// An unresolved name decides the identity.
    Open,
    /// Another load of the same library can give it another identity.
    Fleeting,
    Detached,
}

/// Prepare the model for these contents and pass it to `write`. Implied
/// relationships are installed on request. To leave them out of a model
/// that already has them, this works on an explicit copy.
pub fn standard_json<R>(
    batch: &mut Batch,
    contents: Contents,
    write: impl FnOnce(&Standard) -> io::Result<R>,
) -> io::Result<R> {
    let failed = |e: Error| invalid_text(format!("the model cannot be prepared, {e}"));
    if contents.implied {
        batch.complete().map_err(failed)?;
        if batch
            .standard_target(&["Base", "Anything"])
            .map_err(failed)?
            .is_none()
        {
            return Err(invalid(
                "implied relationships need the Kernel Semantic Library",
            ));
        }
        return write(&Standard::new(batch, contents, identities(batch)?)?);
    }
    if batch.is_expanded() || batch.is_partially_expanded() {
        let mut copy = batch.explicit_snapshot_with_references().map_err(failed)?;
        return standard_json(&mut copy, contents, write);
    }
    if !batch.is_bound() {
        return Err(invalid("batch has not been bound"));
    }
    let ids = identities(batch)?;
    batch.without_implied(|batch| write(&Standard::new(batch, contents, ids)?))
}

fn null(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"null")
}

/// The identity of each element, and those that wait for an open name.
type Identities = (Vec<Uuid>, Vec<Handle>);

fn identities(batch: &Batch) -> io::Result<Identities> {
    batch.provisional_ids().map_err(|e| match e {
        Error::Duplicate => invalid("duplicate elementId in model"),
        _ => invalid("the elements have no settled elementId"),
    })
}

/// Why a property was not written.
enum Stop {
    Unknown(Error),
    Refused(io::Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Unknown(error)
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Refused(error)
    }
}

impl<'a> Standard<'a> {
    fn new(
        batch: &'a Batch,
        contents: Contents,
        (ids, provisional): Identities,
    ) -> io::Result<Self> {
        let mut standing = vec![Standing::Detached; ids.len()];
        for (file, document) in batch.documents().iter().enumerate() {
            // Only path identities and those of a JSON file outlive a load.
            // The documents of the model itself are written together.
            let source = &document.source;
            let kept =
                source.role == SourceRole::Model || batch.text_ids(file).is_ok_and(<[_]>::is_empty);
            let mut pending = vec![(document.root, kept)];
            while let Some((h, above)) = pending.pop() {
                let explicit = h.slot() < batch.explicit_elements().len();
                // Generated elements take a path below their owner.
                let lasting = kept
                    || !explicit && above
                    || explicit && matches!(batch.library_id(h), Ok(Some(_)));
                standing[h.slot()] = if lasting {
                    Standing::Lasting
                } else {
                    Standing::Fleeting
                };
                let children = &batch.nodes()[h.slot()].children;
                pending.extend(children.iter().map(|&child| (child, lasting)));
            }
        }
        for h in provisional {
            standing[h.slot()] = Standing::Open;
        }
        Ok(Self {
            names: batch
                .names()
                .map_err(|_| invalid("batch has not been bound"))?,
            batch,
            contents,
            ids,
            standing,
            open: Open::new(batch),
        })
    }

    /// Name the element and property that prevent an export.
    fn refuse(&self, h: Handle, property: &str, reason: &str) -> io::Error {
        let kind = self.batch.kind(h).map_or("Element", Kind::name);
        let path = self.names.path(h).unwrap_or_default();
        let id = self.ids[h.slot()];
        invalid_text(format!(
            "{property} of {kind} '{path}' ({id}) cannot be written, {reason}"
        ))
    }

    /// Write one root namespace with everything it owns. Owners precede
    /// their elements, and the order follows ownership alone.
    pub fn write(&self, document: usize, out: &mut impl Write) -> io::Result<()> {
        let batch = self.batch;
        let root = batch
            .documents()
            .get(document)
            .ok_or_else(|| invalid("no such document"))?
            .root;
        let unnamed = |site: &&Site| site.target.is_none() && open::identity(site).is_none();
        for site in batch.references().iter().filter(unnamed) {
            if batch.containing_document(site.owner) == Ok(Some(document)) {
                let reason = format!("the name '{}' is unresolved", site.text);
                return Err(self.refuse(site.owner, site.field.name(), &reason));
            }
        }
        if self.contents.implied && batch.has_deferred(document) {
            return Err(invalid(
                "some implied relationships of this document are undecided",
            ));
        }
        let mut columns = HashMap::<Kind, Vec<(&Property, Option<&LinkRead>)>>::new();
        let mut pending = vec![root];
        let mut text = Vec::new();
        out.write_all(b"[")?;
        while let Some(h) = pending.pop() {
            out.write_all(if h == root { b"\n" } else { b",\n" })?;
            let kind = batch.nodes()[h.slot()].kind;
            let columns = columns.entry(kind).or_insert_with(|| {
                let written =
                    |p: &&Property| self.contents.derived != Derived::Omitted || !p.derived;
                properties(kind)
                    .into_iter()
                    .filter(written)
                    .map(|p| (p, LinkRead::find(p.owner, p.name)))
                    .collect()
            });
            text.clear();
            self.element(h, kind, columns, &mut text)?;
            out.write_all(&text)?;
            let start = pending.len();
            pending.extend(batch.related_children(h, false));
            pending.extend(batch.related_children(h, true));
            pending[start..].reverse();
        }
        out.write_all(b"\n]\n")
    }

    fn element(
        &self,
        h: Handle,
        kind: Kind,
        columns: &[(&Property, Option<&LinkRead>)],
        out: &mut Vec<u8>,
    ) -> io::Result<()> {
        if self.standing[h.slot()] == Standing::Open {
            return Err(self.refuse(h, "elementId", "it waits for an unresolved name"));
        }
        out.write_all(b"{\"@type\":")?;
        quoted(out, kind.name())?;
        out.write_all(b",\"@id\":")?;
        self.identity(h, out)?;
        let walks = Walks::default();
        for (property, link) in columns {
            let start = out.len();
            write!(out, ",\"{}\":", property.name)?;
            match self.property(h, property, *link, &walks, out) {
                Ok(()) => {}
                Err(Stop::Refused(error)) => return Err(error),
                Err(Stop::Unknown(_))
                    if property.derived && self.contents.derived == Derived::Known =>
                {
                    out.truncate(start)
                }
                Err(Stop::Unknown(error)) => return Err(self.unknown(h, property, error)),
            }
        }
        out.write_all(b"}")
    }

    fn property(
        &self,
        h: Handle,
        property: &Property,
        link: Option<&LinkRead>,
        walks: &Walks,
        out: &mut Vec<u8>,
    ) -> Result<(), Stop> {
        match link {
            Some(_) if !property.derived && self.open_end(h, property, out)? => Ok(()),
            // The views answer from the resolved references alone.
            Some(link) if property.derived && !link.containment() && self.open.affects(h) => {
                Err(Error::Pending.into())
            }
            Some(link) => self.link(h, property, link, walks, out),
            None => self.scalar(h, property, out),
        }
    }

    fn identity(&self, h: Handle, out: &mut impl Write) -> io::Result<()> {
        let mut buffer = Uuid::encode_buffer();
        let id = self.ids[h.slot()].as_hyphenated().encode_lower(&mut buffer);
        out.write_all(b"\"")?;
        out.write_all(id.as_bytes())?;
        out.write_all(b"\"")
    }

    fn unknown(&self, h: Handle, property: &Property, error: Error) -> io::Error {
        self.refuse(
            h,
            property.name,
            match error {
                Error::Pending => "its value is not known",
                Error::Duplicate => "it has more than one value",
                Error::Cycle => "it depends on itself",
                Error::Missing if property.derived => {
                    "the standard requires a value and this model gives it none. \
                     Derived properties can be left out"
                }
                Error::Missing => "it has no value",
                _ => "its value is unavailable",
            },
        )
    }

    fn link(
        &self,
        h: Handle,
        property: &Property,
        link: &LinkRead,
        walks: &Walks,
        out: &mut Vec<u8>,
    ) -> Result<(), Stop> {
        if matches!(
            property.multiplicity,
            Multiplicity::Ordered | Multiplicity::Unordered
        ) {
            let targets = link.read_from(self.batch, h, walks)?;
            return array(out, targets, |out, target| {
                self.reference(h, property, target, out)
            });
        }
        match link.single(self.batch, h)? {
            Some(target) => self.reference(h, property, target, out),
            // In a complete model a derivation without a result is a fact, even
            // where the property requires one, as whileArgument of a `loop`.
            // Without the implied relationships the value can just be left out.
            None if property.multiplicity == Multiplicity::One
                && !(property.derived && self.contents.implied) =>
            {
                Err(Error::Missing.into())
            }
            None => Ok(null(out)?),
        }
    }

    fn reference(
        &self,
        h: Handle,
        property: &Property,
        target: Handle,
        out: &mut Vec<u8>,
    ) -> Result<(), Stop> {
        out.write_all(b"{\"@id\":")?;
        self.identity(target, out)?;
        out.write_all(b"}")?;
        let reason = match self.standing[target.slot()] {
            Standing::Lasting => return Ok(()),
            Standing::Open => "the identity of its value waits for an unresolved name",
            Standing::Detached => "its value belongs to no document",
            Standing::Fleeting => {
                "its value belongs to a used project in textual notation without lasting \
                 identities. Load that project from its standard JSON"
            }
        };
        Err(self.refuse(h, property.name, reason).into())
    }

    fn scalar(&self, h: Handle, property: &Property, out: &mut Vec<u8>) -> Result<(), Stop> {
        let batch = self.batch;
        let text = match property.read {
            Read::Flag(Field::IsImpliedIncluded) => {
                return Ok(boolean(out, self.contents.implied)?)
            }
            // Whether a tool generated the relationship to meet a semantic rule.
            Read::Flag(Field::IsImplied) if h.slot() >= batch.explicit_elements().len() => {
                return Ok(boolean(out, true)?)
            }
            Read::Flag(field) => return Ok(boolean(out, batch.boolean(h, field)?)?),
            Read::Integer => return Ok(integer(out, batch.literal_integer_text(h)?)?),
            Read::Real => {
                let text = batch.stored_text(h, Kind::LiteralRational, Field::Value)?;
                return Ok(real(out, text.ok_or(Error::Missing)?)?);
            }
            // An implied parameter has its direction from its membership.
            Read::Text(Field::Direction) => batch.direction_text(h)?,
            Read::Text(field) => match super::enumeration(batch.kind(h)?, field) {
                Some((_, default)) if h.slot() < batch.explicit_elements().len() => {
                    batch.enumeration_text(h, field, default)
                }
                Some((_, default)) => default,
                None => batch.text(h, field)?,
            },
            Read::Link => return Err(Error::Unsupported.into()),
            Read::Computed(scalar) => {
                let flag = match scalar {
                    Scalar::ElementId => return Ok(self.identity(h, out)?),
                    Scalar::MemberElementId => {
                        return match batch.nodes()[h.slot()].target {
                            Some(target) => Ok(self.identity(target, out)?),
                            None => {
                                match self.open.ends(h).iter().find_map(|s| open::identity(s)) {
                                    Some(id) => Ok(write!(out, "\"{id}\"")?),
                                    None => Err(Error::Pending.into()),
                                }
                            }
                        };
                    }
                    Scalar::AliasIds => return texts(out, batch.alias_ids(h)?),
                    Scalar::Text => return texts(out, batch.requirement_text(h)?),
                    Scalar::QualifiedName => {
                        let name = match self.names.qualified_name(h) {
                            Err(Error::Cycle) => Ok(None),
                            name => name,
                        };
                        return match name? {
                            Some(name) => Ok(quoted(out, &name)?),
                            None => Ok(null(out)?),
                        };
                    }
                    Scalar::DeclaredName => return optional(out, batch.declared_name(h)),
                    Scalar::DeclaredShortName => {
                        return optional(out, batch.declared_short_name(h))
                    }
                    Scalar::Name => return optional(out, self.names.effective_name(h)),
                    Scalar::ShortName => return optional(out, self.names.effective_short_name(h)),
                    Scalar::MemberName => {
                        return optional(out, self.member(h).map(|names| names.0))
                    }
                    Scalar::MemberShortName => {
                        return optional(out, self.member(h).map(|names| names.1))
                    }
                    Scalar::IsLibraryElement => batch.library_namespace(h).map(|h| h.is_some()),
                    Scalar::IsModelLevelEvaluable => batch.is_model_level_evaluable(h),
                    Scalar::IsConjugated => batch.is_conjugated(h),
                    Scalar::IsReference => batch.is_reference(h),
                    Scalar::MayTimeVary => batch.is_variable(h),
                };
                return Ok(boolean(out, flag?)?);
            }
        };
        match text {
            Some(text) => Ok(quoted(out, text)?),
            None if property.multiplicity == Multiplicity::One => Err(Error::Missing.into()),
            None => Ok(null(out)?),
        }
    }

    /// An owning membership redefines memberName as the name of its element.
    fn member(&self, h: Handle) -> crate::Result<(Option<&str>, Option<&str>)> {
        if self.batch.kind(h)?.is_a(Kind::OwningMembership) {
            return self.names.owned_member_names(h);
        }
        self.names.member(h)
    }
}

fn optional(out: &mut Vec<u8>, text: crate::Result<Option<&str>>) -> Result<(), Stop> {
    match text? {
        Some(text) => Ok(quoted(out, text)?),
        None => Ok(null(out)?),
    }
}

fn texts(out: &mut Vec<u8>, values: Vec<&str>) -> Result<(), Stop> {
    Ok(array(out, values, quoted)?)
}
