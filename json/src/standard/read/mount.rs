//! Add the elements of the files to the store of a model.
use super::*;
use crate::batch::interchange::prepare_records;
use crate::builder::{
    reference_route, Assignment, Build, BuildRecord, Id, Reference, SourceSpan, Value,
};
use crate::fields::{literals, reference_type, stored_end};
use crate::{needs_value, redefined_default, Batch, Column, Error};
use std::collections::HashSet;

fn failed(error: impl std::fmt::Display) -> ReadError {
    ReadError {
        offset: 0,
        element_id: None,
        reason: format!("the model cannot be assembled, {error}"),
    }
}

/// Where each record of the files went. None for those derived again.
pub(super) type Places = Vec<Option<Handle>>;

/// Add files in the standard JSON form to a model loaded from text, or to
/// an empty one. A file can refer to the elements of this model and of
/// the other files. A reference to any other element stays open, with its
/// identity in the place of a name. Names in the text of the model are
/// resolved again.
///
/// The implied relationships in a file are derived again. If one has
/// them, the model is completed.
pub fn read_standard(
    batch: Batch,
    files: Vec<StandardFile>,
) -> std::result::Result<(Batch, Reading), FileError> {
    let mut graph = Graph::default();
    for (i, file) in files.iter().enumerate() {
        graph
            .declare(i, file.data)
            .map_err(|e| FileError::new(file, e))?;
    }
    let mut reading = Reading::default();
    let (mut batch, places) = mount(batch, &graph, &files, &mut reading)
        .map_err(|(file, error)| FileError::new(&files[file], error))?;
    match compare::compare(&mut batch, &graph, &places, &mut reading) {
        Ok(()) => Ok((batch, reading)),
        Err(e) => Err(FileError::new(&files[0], failed(e))),
    }
}

fn mount(
    batch: Batch,
    graph: &Graph,
    files: &[StandardFile],
    reading: &mut Reading,
) -> std::result::Result<(Batch, Places), (usize, ReadError)> {
    let failed = |error: Error| (0, failed(error));
    let dropped = graph.derived_again();
    let (order, position) = graph.order(files.len(), &dropped);
    let ids = settled_ids(&batch, graph)?;
    let mut assembly = Assembly {
        graph,
        position: &position,
        used: ids.iter().copied().zip(batch.elements()).collect(),
        records: order.len(),
        outside: Vec::new(),
        outside_kinds: Vec::new(),
        ends: Vec::new(),
        foreign: Vec::new(),
        batch: &batch,
        build: Build::default(),
    };
    for &i in &order {
        let r = &graph.records[i];
        assembly
            .assign(r, reading)
            .map_err(|e| (r.file, e.on(&r.id.to_string())))?;
    }
    let Assembly {
        outside,
        outside_kinds,
        ends,
        foreign,
        mut build,
        ..
    } = assembly;
    build.project_endpoints(&outside_kinds);

    let related: Vec<_> = order.iter().map(|&i| graph.records[i].related).collect();

    prepare_records(&mut build, &related).map_err(|fault| {
        let record = fault.record().map(|at| &graph.records[order[at]]);
        let error = fault.named(|_| None);
        match record {
            Some(r) => (
                r.file,
                r.site.error(error.to_string()).on(&r.id.to_string()),
            ),
            None => failed(error.error),
        }
    })?;

    let mut start = 0;
    let sources = files.iter().enumerate().map(|(i, file)| {
        let count = order[start..]
            .iter()
            .take_while(|&&r| graph.records[r].file == i)
            .count();
        let mut kinds = order[start..start + count]
            .iter()
            .map(|&r| graph.records[r].kind);
        let source = Source {
            path: file.source.path.clone(),
            // Some rules depend on the language. A model in SysML has
            // definitions or usages of its own.
            entry: match kinds.any(|k| k.is_a(Kind::Definition) || k.is_a(Kind::Usage)) {
                true => "sysml",
                false => "kerml",
            },
            role: file.source.role,
        };

        start += count;
        (source, count)
    });
    let new_ids = order.iter().map(|&i| graph.records[i].id);
    let (batch, handles) = batch
        .append_documents(build, ids, new_ids, &outside, ends, sources)
        .map_err(failed)?;
    let target = |id: Id| match (id.0 as usize).checked_sub(handles.len()) {
        Some(i) => outside[i],
        None => handles[id.0 as usize],
    };
    for (element_id, property, target_id, id) in foreign {
        let h = target(id);
        if !batch.in_standard_library(h).map_err(failed)? {
            continue;
        }
        let found = batch.description(h).map_err(failed)?;
        reading
            .positional
            .extend(found.map(|found| PositionalReference {
                element_id,
                property,
                target_id,
                found,
            }));
    }
    Ok((
        batch,
        position
            .iter()
            .map(|p| p.map(|id| handles[id.0 as usize]))
            .collect(),
    ))
}

/// The identities of the elements loaded so far, none of which can be in
/// a file as well.
fn settled_ids(batch: &Batch, graph: &Graph) -> std::result::Result<Vec<Uuid>, (usize, ReadError)> {
    let failed = |error: Error| (0, failed(error));
    let mut ids = Vec::with_capacity(batch.explicit_elements().len());
    for h in batch.explicit_elements() {
        let id = batch.settled_id(h).map_err(failed)?;
        if let Some(&claim) = graph.index.get(&id) {
            let (file, _) = batch.location(h).map_err(failed)?;
            let claim = &graph.records[claim];
            let place = batch.documents()[file].source.path.display();
            let error = claim.site.error(format!("this element is also in {place}"));
            return Err((claim.file, error.on(&claim.id.to_string())));
        }
        ids.push(id);
    }
    Ok(ids)
}
impl Graph<'_> {
    /// Owners before their elements, file by file, so that the order of a
    /// file does not matter.
    fn order(&self, files: usize, dropped: &[bool]) -> (Vec<usize>, Vec<Option<Id>>) {
        let mut roots = vec![0; files];
        for (i, r) in self.records.iter().enumerate() {
            if r.owner.is_none() {
                roots[r.file] = i;
            }
        }
        let mut order = Vec::with_capacity(self.records.len());
        let mut position = vec![None; self.records.len()];
        for root in roots {
            let mut pending = vec![root];
            while let Some(i) = pending.pop() {
                if dropped[i] {
                    continue;
                }
                position[i] = Some(Id(order.len() as u32));
                order.push(i);
                let start = pending.len();
                pending.extend(self.records[i].children.iter().flatten());
                pending[start..].reverse();
            }
        }
        (order, position)
    }
}

struct Assembly<'a> {
    graph: &'a Graph<'a>,
    position: &'a [Option<Id>],
    used: HashMap<Uuid, Handle>,
    // Elements of the model that records refer to. Their Ids follow those of
    // all the records.
    records: usize,
    outside: Vec<Handle>,
    outside_kinds: Vec<Kind>,
    // The known elements among those that the references name.
    ends: Vec<Option<Id>>,
    // The references that leave their file: element, property and target.
    foreign: Vec<(Uuid, &'static str, Uuid, Id)>,
    batch: &'a Batch,
    build: Build,
}

impl Assembly<'_> {
    /// None if no file and no used project has the element.
    fn target(&mut self, site: Site<'_>, id: Uuid, expected: Kind) -> Result<Option<Id>> {
        let (target, kind) = if let Some(&i) = self.graph.index.get(&id) {
            let target = self.position[i].ok_or_else(|| {
                site.error(format!(
                    "the element {id} belongs to an implied relationship"
                ))
            })?;
            (target, self.graph.records[i].kind)
        } else if let Some(&h) = self.used.get(&id) {
            let kind = self.batch.nodes()[h.slot()].kind;
            let id = Id((self.records + self.outside.len()) as u32);
            self.outside.push(h);
            self.outside_kinds.push(kind);
            (id, kind)
        } else {
            return Ok(None);
        };
        if !kind.is_a(expected) {
            let reason = format!(
                "the element {id} is a {}, not a {}",
                kind.name(),
                expected.name()
            );
            return Err(site.error(reason));
        }
        Ok(Some(target))
    }

    /// Whether an alias of the standard library is one for this element. None
    /// for any other element, whose identity is reliable.
    fn alias_leads_to(&self, alias: Uuid, element: Uuid) -> Option<bool> {
        let h = *self.used.get(&alias)?;
        let node = &self.batch.nodes()[h.slot()];
        let positional =
            node.kind == Kind::Membership && self.batch.in_standard_library(h) == Ok(true);
        positional.then(|| self.used.get(&element).copied() == node.target)
    }

    /// Only stored properties enter the record. The comparison covers what
    /// else the file says, also about these.
    fn assign(&mut self, r: &Record<'_>, reading: &mut Reading) -> Result<()> {
        let kind = r.kind;
        let fields = members(r.site)?;
        let known = super::super::properties(kind);
        for key in fields.keys() {
            let known = known.binary_search_by(|p| p.name.cmp(key)).is_ok();
            if !known && !key.starts_with('@') {
                reading.unknown_members.push((r.id, key.clone()));
            }
        }
        let mut values = Vec::new();
        for (side, field) in [Field::OwnedRelationship, Field::OwnedRelatedElement]
            .into_iter()
            .enumerate()
        {
            for id in r.children[side].iter().filter_map(|&c| self.position[c]) {
                values.push((field, Value::Element(id)));
            }
        }
        // An owning membership derives its names from its element.
        let owning = kind.is_a(Kind::OwningMembership);
        for &column in columns(kind) {
            let input = optional(&fields, r.site, column.name());
            // Another tool can leave out a kind. It stays unset, and validation says so.
            let open = matches!(column, Column::Text(Field::Kind, _));
            if input.is_none() && needs_value(column) && !open {
                return Err(r.site.error(format!("it has no {}", column.name())));
            }
            match column {
                Column::Boolean(Field::IsImplied | Field::IsImpliedIncluded, _) => {}
                Column::Boolean(field, default) => {
                    let flag = input.map(Site::parse).transpose()?.unwrap_or(default);
                    if flag || default || needs_value(column) {
                        values.push((field, Value::Flag(flag)));
                    }
                }
                Column::Text(Field::MemberName | Field::MemberShortName, _) if owning => {}
                Column::Text(field, default) => {
                    let text = input.map(Site::parse::<String>).transpose()?;
                    let default =
                        redefined_default(kind, field).or(default.filter(|_| !needs_value(column)));
                    let Some(text) = text.or_else(|| default.map(str::to_owned)) else {
                        continue;
                    };
                    let choices = literals(kind, field);
                    if !choices.is_empty() && !choices.contains(&text.as_str()) {
                        let reason = format!("invalid {} literal", field.name());
                        return Err(input.unwrap_or(r.site).error(reason));
                    }
                    // The identifier of a requirement is its short name.
                    let field = match field {
                        Field::ReqId => Field::DeclaredShortName,
                        _ => field,
                    };
                    let given = |(f, v): &(Field, Value)| {
                        *f == field && !matches!(v, Value::Text(t) if *t == text)
                    };
                    if values.iter().any(given) {
                        let reason = "reqId disagrees with declaredShortName";
                        return Err(input.unwrap_or(r.site).error(reason));
                    }
                    if !values.iter().any(|(f, _)| *f == field) {
                        values.push((field, Value::Text(text)));
                    }
                }
                Column::Texts(field) => {
                    let texts = input.map(Site::parse::<Vec<String>>).transpose()?;
                    let mut distinct = HashSet::new();
                    for text in texts.into_iter().flatten() {
                        if distinct.insert(text.clone()) {
                            values.push((field, Value::Text(text)));
                        }
                    }
                }
                Column::Integer(field) | Column::Real(field) => {
                    let integer = matches!(column, Column::Integer(_));
                    let Some(input) = input else { continue };
                    let input = if integer { input.whole() } else { input };
                    values.push((field, Value::Text(input.number(integer)?)));
                }
                Column::End(field, _, many) if stored_end(kind, field) => {
                    let Some(input) = input else { continue };
                    let expected = reference_type(kind, field).unwrap_or(Kind::Element);
                    // What a file derives for the import of an alias.
                    let behind = optional(&fields, r.site, "importedElement")
                        .filter(|_| field == Field::ImportedMembership)
                        .and_then(|element| reference(element).ok());
                    let entries = if many { input.array()? } else { vec![input] };
                    let mut distinct = HashSet::new();
                    let mut targets = Vec::with_capacity(entries.len());
                    for entry in entries {
                        let id = reference(entry)?;
                        if !distinct.insert(id) {
                            return Err(entry.error("the relationship names an end twice"));
                        }
                        let mut target = self.target(entry, id, expected)?;
                        let own = self.graph.index.get(&id);
                        let meant = behind.and_then(|behind| self.alias_leads_to(id, behind));
                        if own.is_none_or(|&i| self.graph.records[i].file != r.file)
                            && meant != Some(true)
                        {
                            let row = target.map(|target| (r.id, column.name(), id, target));
                            self.foreign.extend(row);
                        }
                        if meant == Some(false) {
                            target = None;
                        }
                        targets.push((id, target));
                    }
                    if let Some(targets) = targets.iter().map(|t| t.1).collect::<Option<Vec<_>>>() {
                        values.extend(targets.into_iter().map(|t| (field, Value::Element(t))));
                        continue;
                    }
                    // The identity stands for the name of the missing element.
                    // A list keeps the positions of all its elements.
                    let route = reference_route(kind, field)
                        .ok_or_else(|| input.error("no given file has this element"))?;
                    for (id, target) in targets {
                        self.build.references.push(Reference {
                            owner: Id(self.build.nodes.len() as u32),
                            field,
                            expected: route.expected,
                            span: SourceSpan::ABSENT,
                            text: format!("'{id}'"),
                        });
                        self.ends.push(target);
                    }
                }
                _ => {}
            }
        }
        if owning {
            if let Some(&member) = r.children[1].first() {
                let site = self.graph.records[member].site;
                let fields = members(site)?;
                for (key, field) in [
                    ("declaredName", Field::MemberName),
                    ("declaredShortName", Field::MemberShortName),
                ] {
                    if let Some(name) = optional(&fields, site, key) {
                        values.push((field, Value::Text(name.parse()?)));
                    }
                }
            }
        }
        self.build.nodes.push(BuildRecord {
            kind,
            span: SourceSpan::ABSENT,
            owner: r.owner.and_then(|o| self.position[o]),
            values: values
                .into_iter()
                .map(|(field, value)| Assignment { field, value })
                .collect(),
        });
        Ok(())
    }
}
