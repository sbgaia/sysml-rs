//! Read a source interchange graph without parsing text or introducing
//! declarations, default relationships, or new identities.
mod emit;
mod outside;
pub(super) mod wire;
use super::{
    fields::{columns, literals, reference_type, stored_end},
    needs_value, redefined_default, references, Column, Field, Kind,
};
use crate::batch::Library;
use crate::builder::{Assignment, Build, BuildRecord, Id, SourceSpan, Value};
pub(super) use outside::Outside;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
pub use wire::ReadError;
use wire::{Result, Site};

/// Immutable records in input order. IDs are local to this interchange.
/// The supplied string identities need not be UUIDs.
#[derive(Debug, Default)]
pub struct Interchange {
    pub(super) model: Build,
    /// Of the records, then of the library elements that they name.
    pub(super) ids: Vec<Arc<str>>,
    pub(super) index: HashMap<Arc<str>, Id>,
    pub(super) related: Vec<bool>,
    pub(super) library: Vec<bool>,
    /// One per reference, in the same order.
    pub(super) places: Vec<references::Place<Id>>,
    pub(super) outside: Option<Outside>,
}

impl Interchange {
    pub fn records(&self) -> &[BuildRecord] {
        &self.model.nodes
    }
    pub fn record(&self, id: Id) -> Option<&BuildRecord> {
        self.model.nodes.get(id.0 as usize)
    }
    pub fn identity(&self, id: Id) -> Option<&str> {
        self.ids.get(id.0 as usize).map(AsRef::as_ref)
    }
    pub fn find(&self, identity: &str) -> Option<Id> {
        self.index.get(identity).copied()
    }

    /// Check identities first so references may point forward or backward.
    /// No records escape if a stored value or a redundant view is invalid.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        Self::read_profile(bytes, false, None)
    }

    /// Also accept the text of lexical references in a trailing `@unresolved`
    /// member, as written by [crate::write_source_json_with_references]
    /// and the native exporter. A mounted model can then keep open ends.
    /// Supplied targets take precedence over their spelling.
    pub fn read_with_references(bytes: &[u8]) -> Result<Self> {
        Self::read_profile(bytes, true, None)
    }

    /// See [crate::read_json].
    pub(crate) fn read_over(bytes: &[u8], library: &Library) -> Result<Self> {
        Self::read_profile(bytes, true, Some(Outside::new(library)))
    }

    fn read_profile(bytes: &[u8], spellings: bool, outside: Option<Outside>) -> Result<Self> {
        let input = Site::new(bytes)?;
        let mut graph = Self {
            outside,
            ..Self::default()
        };
        if let Some(outside) = &graph.outside {
            outside
                .library
                .check_identities()
                .map_err(|e| input.error(format!("the library has no distinct identities, {e}")))?;
        }
        let mut payloads = input.array()?;
        graph.model.nodes.reserve(payloads.len());
        graph.ids.reserve(payloads.len());
        graph.index.reserve(payloads.len());
        for site in &mut payloads {
            let item = site.object()?;
            if item.get("@type").is_some() {
                return Err(site.error(
                    "this is the standard JSON. Read it with exchange.load or sysml-cli exchange",
                ));
            }
            if item.0.len() != 2 {
                return Err(site.error("expected a payload and an identity"));
            }
            let identity = item.required(*site, "identity")?.reference()?;
            *site = item.required(*site, "payload")?;
            graph
                .declare(*site, &identity)
                .map_err(|e| e.on(&identity))?;
        }
        let mut checks = Vec::new();
        for (i, &site) in payloads.iter().enumerate() {
            let id = Id(u32::try_from(i).map_err(|_| site.error("element count exceeded"))?);
            graph
                .assign(id, site, spellings, &mut checks)
                .map_err(|e| e.on(&graph.ids[i]))?;
        }
        graph.ownership(&payloads)?;
        graph.project_endpoints();
        for check in checks {
            graph
                .check(&check)
                .map_err(|e| e.on(&graph.ids[check.id.0 as usize]))?;
        }
        Ok(graph)
    }

    // Build the same relationship views as the parser. Other read-only
    // names for a single endpoint refer to that one stored value.
    fn project_endpoints(&mut self) {
        let outside: Vec<_> = self.outside.iter().flat_map(Outside::kinds).collect();
        self.model.project_endpoints(&outside);
        for node in &mut self.model.nodes {
            for &column in columns(node.kind) {
                let Column::End(field, side, false) = column else {
                    continue;
                };
                if stored_end(node.kind, field) || node.elements(field).next().is_some() {
                    continue;
                }
                let target = node.elements(side.field()).next();
                if let Some(target) = target {
                    node.values.push(Assignment {
                        field,
                        value: Value::Projected(target),
                    });
                }
            }
        }
    }

    fn declare(&mut self, site: Site<'_>, identity: &str) -> Result<()> {
        if identity.is_empty() {
            return Err(site.error("empty identity"));
        }
        let id = site.member("@id")?;
        if id.text()? != identity {
            return Err(id.error("payload and identity disagree"));
        }
        let tag = site.member("@type")?;
        let name = tag.text()?;
        let kind = Kind::from_name(&name)
            .filter(|k| !columns(*k).is_empty())
            .ok_or_else(|| tag.error(format!("unknown or abstract metaclass {name}")))?;
        // Keep the entire length representable for the endpoint projector.
        let len =
            u32::try_from(self.ids.len() + 1).map_err(|_| site.error("element count exceeded"))?;
        let identity = Arc::<str>::from(identity);
        if self.index.insert(identity.clone(), Id(len - 1)).is_some() {
            return Err(id.error("repeated identity"));
        }
        let library = self.outside.as_ref();
        if library.is_some_and(|library| library.element(&identity).is_some()) {
            return Err(id.error(
                "the library has this element too. Read a file that was saved with its library \
                 without another one",
            ));
        }
        self.model.nodes.push(BuildRecord {
            kind,
            span: SourceSpan::ABSENT,
            owner: None,
            values: Vec::new(),
        });
        self.ids.push(identity);
        self.related.push(false);
        self.library.push(false);
        Ok(())
    }

    fn resolve(&mut self, value: Site<'_>, expected: Kind) -> Result<Id> {
        let (name, description) = value.described_reference()?;
        let target = match self.find(&name) {
            Some(target) if self.description(target) != description.as_deref() => {
                return Err(value.error(format!("reference {name} is described otherwise")));
            }
            Some(target) => target,
            None => self.enter(value, &name, description)?,
        };
        self.expect(value, target, expected)
    }

    pub(super) fn resolve_id(&mut self, value: Site<'_>, name: &str, expected: Kind) -> Result<Id> {
        let target = match self.find(name) {
            Some(target) => target,
            None => self.enter(value, name, None)?,
        };
        self.expect(value, target, expected)
    }

    fn expect(&mut self, value: Site<'_>, target: Id, expected: Kind) -> Result<Id> {
        if !self.accepts(target, expected) {
            let name = &self.ids[target.0 as usize];
            return Err(value.error(format!("reference {name} requires {}", expected.name())));
        }
        Ok(target)
    }

    /// Whether the reference has this target. If so there is nothing to look up.
    fn leads_to(
        &mut self,
        value: Site<'_>,
        own: impl Fn(&Self) -> Option<Id>,
        expected: Kind,
    ) -> Result<bool> {
        if let Some(own) = own(self).filter(|&own| self.is_record(own)) {
            if value.plain_reference() == Some(&self.ids[own.0 as usize]) {
                return self.expect(value, own, expected).map(|_| true);
            }
        }
        // An element that enters from the library can decide what the own one is.
        let stated = self.resolve(value, expected)?;
        Ok(own(self) == Some(stated))
    }

    fn assign<'a>(
        &mut self,
        id: Id,
        site: Site<'a>,
        spellings: bool,
        checks: &mut Vec<Check<'a>>,
    ) -> Result<()> {
        let kind = self.model[id].kind;
        let object = site.object()?;
        self.note_implied(&object)?;
        let mut texts = None;
        for (key, value) in &object.0 {
            if spellings && key == references::MEMBER {
                texts = Some(*value);
                continue;
            }
            if key != "@type" && key != "@id" && !columns(kind).iter().any(|c| c.name() == key) {
                return Err(value.error(format!("{} has no member {key}", kind.name())));
            }
        }
        for &column in columns(kind) {
            let input = object.get(column.name());
            use Column::*;
            match column {
                Boolean(field, default) => {
                    let given = input.map(Site::parse::<bool>).transpose()?;
                    let flag = given
                        .unwrap_or_else(|| default || redefined_default(kind, field).is_some());
                    if flag || default || given.is_some() && needs_value(column) {
                        self.value(id, field, Value::Flag(flag));
                    }
                }
                Text(field, default) => {
                    let text = input.map(Site::parse::<String>).transpose()?.or_else(|| {
                        let default = default.filter(|_| !needs_value(column));
                        redefined_default(kind, field)
                            .or(default)
                            .map(str::to_owned)
                    });
                    if let Some(text) = text {
                        let choices = literals(kind, field);
                        if !choices.is_empty() && !choices.contains(&text.as_str()) {
                            return Err(input
                                .unwrap_or(site)
                                .error(format!("invalid {} literal", field.name())));
                        }
                        self.assign_text(id, field, text, input.unwrap_or(site))?;
                    }
                }
                Texts(field) => {
                    if let Some(value) = input {
                        let strings = value.parse::<Vec<String>>()?;
                        if strings.len() > 1
                            && strings.iter().collect::<HashSet<_>>().len() != strings.len()
                        {
                            return Err(value.error("repeated value in unique list"));
                        }
                        for s in strings {
                            self.value(id, field, Value::Text(s));
                        }
                    }
                }
                Integer(field) | Real(field) => {
                    if let Some(value) = input {
                        let number = value.number(matches!(column, Integer(_)))?;
                        self.value(id, field, Value::Text(number));
                    }
                }
                Owned(field) | End(field, ..) => {
                    let Some(value) = input else { continue };
                    let expected = reference_type(kind, field)
                        .ok_or_else(|| value.error("unknown reference type"))?;
                    let owned = matches!(column, Owned(_));
                    let stored = owned || stored_end(kind, field);
                    if !stored {
                        checks.push(Check { id, column, value });
                        continue;
                    }
                    let entries = if matches!(column, End(_, _, false)) {
                        vec![value]
                    } else {
                        value.array()?
                    };
                    let mut distinct = HashSet::new();
                    let check_unique = !owned && entries.len() > 1;
                    for entry in entries {
                        let target = self
                            .resolve(entry, expected)
                            .map_err(|e| e.spelled(&object, column.name()))?;
                        if check_unique && !distinct.insert(target) {
                            return Err(entry.error("repeated relationship endpoint"));
                        }
                        if owned && !self.is_record(target) {
                            return Err(
                                entry.error("a record cannot own an element of the library")
                            );
                        }
                        if owned {
                            if self.model[target].owner.replace(id).is_some() {
                                return Err(entry.error("element already owned"));
                            }
                            self.related[target.0 as usize] = field == Field::OwnedRelatedElement;
                        }
                        self.value(id, field, Value::Element(target));
                    }
                }
                _ => {
                    if let Some(value) = input {
                        checks.push(Check { id, column, value });
                    }
                }
            }
        }
        // The strict fields describe the elements of the library.
        match texts {
            Some(texts) => self.assign_references(id, texts),
            None => Ok(()),
        }
    }

    // Either spelling may be absent from a sparse record. Both refer
    // to the same stored short name regardless of the field order.
    fn assign_text(&mut self, id: Id, field: Field, text: String, site: Site<'_>) -> Result<()> {
        let field = match field {
            Field::ReqId => Field::DeclaredShortName,
            _ => field,
        };
        if field == Field::DeclaredShortName {
            if let Some(prior) = self.model[id].text(field) {
                if prior != text {
                    return Err(site.error("reqId disagrees with declaredShortName"));
                }
                return Ok(());
            }
        }
        self.value(id, field, Value::Text(text));
        Ok(())
    }

    fn value(&mut self, id: Id, field: Field, value: Value) {
        self.model[id].values.push(Assignment { field, value });
    }

    // Every non-root already has exactly one incoming containment edge.
    // The remaining unreachable records therefore contain an ownership cycle.
    fn ownership(&mut self, payloads: &[Site<'_>]) -> Result<()> {
        let mut pending = Vec::new();
        for (i, n) in self.model.nodes.iter().enumerate() {
            if n.owner.is_none() {
                pending.push((i, false));
            }
        }
        let mut visited = vec![false; payloads.len()];
        while let Some((i, inherited)) = pending.pop() {
            let n = &self.model.nodes[i];
            visited[i] = true;
            self.library[i] = inherited || n.kind.is_a(Kind::LibraryPackage);
            for child in n
                .elements(Field::OwnedRelationship)
                .chain(n.elements(Field::OwnedRelatedElement))
            {
                pending.push((child.0 as usize, self.library[i]));
            }
        }
        if let Some(i) = visited.iter().position(|v| !*v) {
            return Err(payloads[i].error("containment cycle").on(&self.ids[i]));
        }
        Ok(())
    }

    fn opposite(&self, id: Id, column: Column) -> Option<Id> {
        let node = &self.model[id];
        let related = self.related[id.0 as usize];
        let holder = node.owner.filter(|_| related);
        match column {
            Column::Owner => {
                holder.and_then(|m| self.model[m].owner.filter(|_| !self.related[m.0 as usize]))
            }
            Column::OwningRelationship => holder,
            Column::OwningRelatedElement => node.owner.filter(|_| !related),
            Column::ImportedElement => {
                let t = node.elements(Field::Target).next()?;
                if node.kind.is_a(Kind::MembershipImport) {
                    self.target_of(t)
                } else {
                    Some(t)
                }
            }
            _ => None,
        }
    }

    fn check(&mut self, check: &Check<'_>) -> Result<()> {
        let Check { id, column, value } = *check;
        let at = id.0 as usize;
        let kind = self.model[id].kind;
        let valid = match column {
            Column::Identity => value.text()? == self.ids[at].as_ref(),
            Column::Library => value.parse::<bool>()? == self.library[at],
            Column::End(field, side, many) => {
                let expected = reference_type(kind, field)
                    .ok_or_else(|| value.error("unknown reference type"))?;
                let entries = if many { value.array()? } else { vec![value] };
                // Association and connector endpoints are contextual answers.
                // Keep them for replay, separate from stored model facts.
                if kind.is_a(Kind::Association) || kind.is_a(Kind::Connector) {
                    // Each side is ordered and unique. The same participant
                    // may occur on both sides (KerML Relationship).
                    let mut distinct = HashSet::new();
                    let check_unique = entries.len() > 1;
                    for entry in entries {
                        let target = self.resolve(entry, expected)?;
                        if check_unique && !distinct.insert(target) {
                            return Err(entry.error("repeated relationship endpoint"));
                        }
                        self.value(id, field, Value::Projected(target));
                    }
                    return Ok(());
                }
                let actual: Vec<_> = self.model[id].elements(side.field()).collect();
                let mut actual = actual.into_iter();
                for entry in entries {
                    let own = actual.next();
                    if !self.leads_to(entry, |_| own, expected)? {
                        return Err(entry
                            .error(format!("{} disagrees with stored endpoint", column.name())));
                    }
                }
                actual.next().is_none()
            }
            _ => self.leads_to(value, |graph| graph.opposite(id, column), Kind::Element)?,
        };
        if !valid {
            return Err(value.error(format!(
                "{} disagrees with reconstructed model",
                column.name()
            )));
        }
        Ok(())
    }
}

struct Check<'a> {
    id: Id,
    column: Column,
    value: Site<'a>,
}
