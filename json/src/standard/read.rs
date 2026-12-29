//! Read standard JSON files into a model that already has the used projects.
//! Only the stored facts of a file enter the model. Everything else in it is
//! an answer of the tool that wrote it, compared with what this model gives.
mod compare;
mod mount;
use super::super::fields::columns;
use super::super::read::wire::{Result, Site};
use super::super::{Field, Kind, ReadError};
pub use crate::batch::{Difference, ImpliedDifference};
use crate::sources::Source;
use crate::Handle;
pub use mount::read_standard;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use uuid::Uuid;

/// One file with the root namespace it defines. Its source has the role of
/// the project it belongs to.
pub struct StandardFile<'a> {
    pub source: Source,
    pub data: &'a [u8],
}

/// What reading the files found beside the model.
#[derive(Debug, Default)]
pub struct Reading {
    /// Values in the files that this model does not give. The model keeps
    /// its own.
    pub differences: Vec<Difference>,
    /// Implied relationships that this model derives otherwise.
    pub implied: Vec<ImpliedDifference>,
    /// The files have implied relationships and the Kernel Semantic Library
    /// is missing, so there is nothing to compare them with.
    pub unchecked: bool,
    /// Members that the metaclass of an element does not have.
    pub unknown_members: Vec<(Uuid, String)>,
    /// References whose identity does not tell which element was meant, and
    /// nothing else in the file confirms the one that is there. If the file
    /// names another one, the reference stays open.
    pub positional: Vec<PositionalReference>,
}

/// A reference to an element of a standard library without a qualified name.
/// Its identity follows from its position, so another version of the library
/// can have another element there (KerML 9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionalReference {
    pub element_id: Uuid,
    pub property: &'static str,
    pub target_id: Uuid,
    /// The element that this library has there, such as `Kit::a for Kit::A`.
    pub found: String,
}

/// Why a file was refused.
#[derive(Debug)]
pub struct FileError {
    pub path: PathBuf,
    pub error: ReadError,
}

impl FileError {
    fn new(file: &StandardFile, error: ReadError) -> Self {
        Self {
            path: file.source.path.clone(),
            error,
        }
    }
}

impl std::fmt::Display for FileError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}: {}", self.path.display(), self.error)
    }
}
impl std::error::Error for FileError {}

/// The members of an element, without a limit that a newer version of the
/// language could exceed.
type Members<'a> = BTreeMap<String, &'a RawValue>;

fn members<'a>(site: Site<'a>) -> Result<Members<'a>> {
    struct Unique<'a>(Members<'a>);
    impl<'a> serde::Deserialize<'a> for Unique<'a> {
        fn deserialize<D: serde::Deserializer<'a>>(from: D) -> std::result::Result<Self, D::Error> {
            struct Visitor;
            impl<'a> serde::de::Visitor<'a> for Visitor {
                type Value = Unique<'a>;
                fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    out.write_str("an object")
                }
                fn visit_map<M: serde::de::MapAccess<'a>>(
                    self,
                    mut map: M,
                ) -> std::result::Result<Self::Value, M::Error> {
                    let mut found = Members::new();
                    while let Some((key, value)) = map.next_entry::<String, &RawValue>()? {
                        if let Some(old) = found.insert(key, value) {
                            let at = old.get();
                            return Err(serde::de::Error::custom(format!(
                                "a member is repeated, first with the value {}",
                                at.chars().take(40).collect::<String>()
                            )));
                        }
                    }
                    Ok(Unique(found))
                }
            }
            from.deserialize_map(Visitor)
        }
    }
    Ok(site.parse::<Unique>()?.0)
}

fn identity(site: Site<'_>) -> Result<Uuid> {
    let text = site.parse::<String>()?;
    let id = Uuid::try_parse(&text).ok().filter(|id| !id.is_nil());
    id.ok_or_else(|| site.error(format!("the identity {text:?} is not a UUID")))
}

fn reference(site: Site<'_>) -> Result<Uuid> {
    let fields = members(site)?;
    let id = fields.get("@id").map(|raw| site.at(raw));
    identity(id.ok_or_else(|| site.error("a reference requires an @id"))?)
}

/// Positions run over all files, in the order of each file.
struct Record<'a> {
    id: Uuid,
    kind: Kind,
    file: usize,
    site: Site<'a>,
    owner: Option<usize>,
    related: bool,
    implied: bool,
    children: [Vec<usize>; 2],
    owned: [Option<Site<'a>>; 2],
    /// Null counts as a statement here. It denies an owner.
    owners: [Option<Site<'a>>; 2],
}

#[derive(Default)]
struct Graph<'a> {
    records: Vec<Record<'a>>,
    index: HashMap<Uuid, usize>,
    /// Whether some element of each file says that its implied
    /// relationships are present.
    includes_implied: Vec<bool>,
}

impl<'a> Graph<'a> {
    /// Identities come first, since references can point in any direction.
    fn declare(&mut self, file: usize, data: &'a [u8]) -> Result<()> {
        let input = Site::new(data)?;
        let start = self.records.len();
        let mut includes_implied = false;
        for site in input.array()? {
            let fields = members(site)?;
            let required = |key: &str| {
                fields
                    .get(key)
                    .map(|raw| site.at(raw))
                    .ok_or_else(|| site.error(format!("an element has no {key}")))
            };
            let at = required("@id")?;
            let id = identity(at)?;
            let on = |e: ReadError| e.on(&id.to_string());
            let tag = required("@type").map_err(on)?;
            let name = tag.parse::<String>().map_err(on)?;
            let kind = Kind::from_name(&name)
                .filter(|&k| !columns(k).is_empty())
                .ok_or_else(|| on(tag.error(format!("unknown or abstract metaclass {name}"))))?;
            if self.index.insert(id, self.records.len()).is_some() {
                return Err(on(at.error("this identity belongs to another element too")));
            }
            let flag = |key: &str| match fields.get(key).map(|raw| site.at(raw)) {
                None => Ok(false),
                Some(at) => at
                    .parse::<Option<bool>>()
                    .map(|v| v == Some(true))
                    .map_err(on),
            };
            let implied = kind.is_a(Kind::Relationship) && flag("isImplied")?;
            includes_implied |= implied || flag("isImpliedIncluded")?;
            let relationship = kind.is_a(Kind::Relationship);
            let given = |key: &str| fields.get(key).map(|raw| site.at(raw));
            self.records.push(Record {
                id,
                kind,
                file,
                site,
                owner: None,
                related: false,
                implied,
                children: Default::default(),
                owned: [
                    optional(&fields, site, "ownedRelationship"),
                    optional(&fields, site, "ownedRelatedElement").filter(|_| relationship),
                ],
                owners: [
                    given("owningRelatedElement").filter(|_| relationship),
                    given("owningRelationship"),
                ],
            });
        }
        self.includes_implied.push(includes_implied);
        for i in start..self.records.len() {
            self.contain(i)
                .map_err(|e| e.on(&self.records[i].id.to_string()))?;
        }
        self.check_containment(start, input)
    }

    /// The lists of owned elements define containment and its order.
    fn contain(&mut self, i: usize) -> Result<()> {
        for side in 0..2 {
            let Some(list) = self.records[i].owned[side].take() else {
                continue;
            };
            let related = side == 1;
            for entry in list.array()? {
                let id = reference(entry)?;
                let file = self.records[i].file;
                let child = self.index.get(&id).copied();
                let Some(child) = child.filter(|&c| self.records[c].file == file) else {
                    return Err(entry.error(format!("the owned element {id} is not in this file")));
                };
                let record = &mut self.records[child];
                if !related && !record.kind.is_a(Kind::Relationship) {
                    return Err(entry.error(format!("the owned element {id} is no relationship")));
                }
                if record.owner.replace(i).is_some() {
                    return Err(entry.error(format!("the element {id} has two owners")));
                }
                record.related = related;
                self.records[i].children[side].push(child);
            }
        }
        Ok(())
    }

    /// The element that a relationship leads to.
    fn end(&self, record: &Record) -> Option<Uuid> {
        let (field, _) = crate::builder::stored_end(record.kind, Field::Target)?;
        let fields = members(record.site).ok()?;
        reference(optional(&fields, record.site, field.name())?).ok()
    }

    fn check_containment(&self, start: usize, input: Site<'_>) -> Result<()> {
        let records = &self.records[start..];
        let mut roots = (start..self.records.len()).filter(|&i| self.records[i].owner.is_none());
        let Some(root) = roots.next() else {
            return Err(input.error("the file has no root namespace"));
        };
        let refuse = |i: usize, reason: &str| {
            let r: &Record = &self.records[i];
            Err(r.site.error(reason).on(&r.id.to_string()))
        };
        if let Some(other) = roots.next() {
            let odd = if self.records[root].kind == Kind::Namespace {
                other
            } else {
                root
            };
            return refuse(
                odd,
                "no element of the file owns it, beside the root namespace",
            );
        }
        if self.records[root].kind != Kind::Namespace {
            return refuse(root, "the root of a file has to be a Namespace");
        }
        let mut reached = vec![false; records.len()];
        let mut pending = vec![root];
        while let Some(i) = pending.pop() {
            reached[i - start] = true;
            pending.extend(self.records[i].children.iter().flatten());
        }
        if let Some(i) = reached.iter().position(|r| !r) {
            return refuse(start + i, "it takes part in a containment cycle");
        }
        for r in records {
            for (side, value) in r.owners.iter().enumerate() {
                let Some(value) = value else { continue };
                let on = |e: ReadError| e.on(&r.id.to_string());
                let stated = match value.is_null() {
                    true => None,
                    false => Some(reference(*value).map_err(on)?),
                };
                let owner = r.owner.filter(|_| r.related == (side == 1));
                if stated != owner.map(|o| self.records[o].id) {
                    let reason = "its owner contradicts the lists of owned elements";
                    return Err(on(value.error(reason)));
                }
            }
        }
        Ok(())
    }

    /// What this tool derives again: each implied relationship with all it
    /// owns, and a membership left without a member.
    fn derived_again(&self) -> Vec<bool> {
        let mut dropped = vec![false; self.records.len()];
        let mut pending: Vec<_> = (0..self.records.len())
            .filter(|&i| {
                let r = &self.records[i];
                let members = &r.children[1];
                r.implied
                    || r.kind.is_a(Kind::OwningMembership)
                        && !members.is_empty()
                        && members.iter().all(|&c| self.records[c].implied)
            })
            .collect();
        while let Some(i) = pending.pop() {
            if !std::mem::replace(&mut dropped[i], true) {
                pending.extend(self.records[i].children.iter().flatten());
            }
        }
        dropped
    }
}

/// A member that is present and not null.
fn optional<'a>(fields: &Members<'a>, site: Site<'a>, key: &str) -> Option<Site<'a>> {
    let value = fields.get(key).map(|raw| site.at(raw));
    value.filter(|value| !value.is_null())
}
