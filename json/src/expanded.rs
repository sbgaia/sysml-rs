//! Reopen a completed export. The array does not mark generated records, but
//! its layout does. Explicit records come first, in their original order, and
//! decide the model. Completion runs again on them. What the file has beyond
//! that is compared with the result, and the differences are kept to report.
use super::references::{end_list, pending};
use super::restore::{mount, Fault};
use super::standard::{Difference, ImpliedDifference};
use super::{
    invalid, Batch, Field, Interchange, Kind, Layout, OpenReferences, Projection, RestoreError,
};
use crate::builder::{Assignment, Id, Value};
use crate::Side;
use crate::{Error, Reopened};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::Arc;
use uuid::Uuid;

/// A generated record of a file.
struct Generated {
    id: Uuid,
    owner: Uuid,
    kind: Kind,
    target: Option<Uuid>,
    hash: u64,
}

/// Whether the related elements follow from the ends that the element owns.
fn has_ends(kind: Kind) -> bool {
    kind.is_a(Kind::Association) || kind.is_a(Kind::Connector)
}

/// The related elements that a record names, by the side of the relationship.
type StatedEnds = Vec<(usize, Side, Vec<Arc<str>>)>;

/// The hash of a written record. It leaves out isImpliedIncluded, which
/// describes the completion that wrote the record.
fn hash(record: &[u8]) -> u64 {
    const FLAG: &[u8] = b"\"isImpliedIncluded\":";
    let flag = record.windows(FLAG.len()).position(|w| w == FLAG);
    let (start, rest) = record.split_at(flag.unwrap_or(record.len()));
    let end = rest.iter().position(|&b| b == b',').unwrap_or(rest.len());
    let mut hasher = DefaultHasher::new();
    (start, &rest[end..]).hash(&mut hasher);
    hasher.finish()
}

/// Compare the generated records of a file with those of this model.
/// Without its library, a file has no generated records for that either.
fn compare_generated(
    batch: &Batch,
    first: usize,
    file: Vec<Generated>,
    spelled: bool,
) -> io::Result<Reopened> {
    // A deleted part can leave a flag open without an open name.
    let open = match spelled {
        true => OpenReferences::Kept,
        false => OpenReferences::Dropped,
    };
    let left_out = match first {
        0 => Vec::new(),
        _ => batch.library_slots(),
    };
    let own = Projection::new(batch, open, &left_out)?;
    let nodes = batch.nodes();
    let id = |h: crate::Handle| own.ids[h.slot()];
    let index: HashMap<_, _> = file.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
    let mut kept = vec![None; file.len()];
    let mut added = Vec::new();
    let written = |slot: &usize| left_out.get(*slot) != Some(&true);
    let explicit = batch.explicit_elements().len();
    let slots = batch.export_slots().filter(written);
    let mut text = Vec::new();
    for slot in slots.filter(|&slot| slot >= explicit) {
        let h = batch.element_at(slot);
        let h = h.map_err(|_| invalid("invalid source handle"))?;
        text.clear();
        own.payload(&mut text, h, &mut Vec::new())?;
        let node = &nodes[slot];
        let row = Generated {
            id: id(h),
            owner: node.parent.map_or(Uuid::nil(), id),
            kind: node.kind,
            target: node.target.filter(|_| !has_ends(node.kind)).map(id),
            hash: hash(&text),
        };
        let same = index.get(&row.id).copied().filter(|&i| {
            let r = &file[i];
            (r.owner, r.kind, r.target) == (row.owner, row.kind, row.target)
        });
        match same {
            Some(i) => kept[i] = Some(row.hash),
            None => added.push(row),
        }
    }
    // A different list of children explains a different record.
    let gone = file.iter().zip(&kept).filter(|(_, own)| own.is_none());
    let changed: HashSet<_> = gone
        .map(|(r, _)| r.owner)
        .chain(added.iter().map(|r| r.owner))
        .collect();
    let report = |r: &Generated, in_file| ImpliedDifference {
        element_id: r.id,
        owner_id: r.owner,
        kind: r.kind,
        target_id: r.target,
        in_file,
    };
    let mut implied = Vec::new();
    for (row, own) in file.iter().zip(&kept) {
        match own {
            None => implied.push(report(row, true)),
            Some(own) if *own != row.hash && !changed.contains(&row.id) => {
                implied.extend([true, false].map(|in_file| report(row, in_file)));
            }
            Some(_) => {}
        }
    }
    implied.extend(added.iter().map(|row| report(row, false)));
    Ok(Reopened {
        implied,
        ends: Vec::new(),
    })
}

/// The ends of a relationship can follow from generated elements.
fn compare_ends(
    batch: &Batch,
    first: usize,
    stated: StatedEnds,
    spelled: bool,
) -> crate::Result<Vec<Difference>> {
    let mut found = Vec::new();
    if stated.is_empty() {
        return Ok(found);
    }
    let shorthand = batch.succession_references()?.into_iter().collect();
    for (index, side, stated) in stated {
        let h = batch.element_at(first + index)?;
        let own = pending(batch.participants(h, &shorthand, spelled))?;
        // Beside spelled references an empty list can be a withheld answer.
        if spelled && stated.is_empty() {
            continue;
        }
        let own = own.map(|own| {
            let ends = end_list(&own, side).iter().flatten();
            ends.map(|&h| Ok(batch.element_id(h)?.to_string()))
                .collect::<crate::Result<Vec<_>>>()
        });
        let own = own.transpose()?;
        let same = own.as_ref().is_some_and(|own| {
            own.iter()
                .map(String::as_str)
                .eq(stated.iter().map(AsRef::as_ref))
        });
        if !same {
            let list = |ids: &mut dyn Iterator<Item = &str>| {
                let items = ids.map(|id| format!("{{\"@id\":\"{id}\"}}"));
                format!("[{}]", items.collect::<Vec<_>>().join(","))
            };
            found.push(Difference {
                element_id: batch.element_id(h)?,
                property: side.field().name(),
                stated: list(&mut stated.iter().map(AsRef::as_ref)),
                computed: own.map(|own| list(&mut own.iter().map(String::as_str))),
            });
        }
    }
    Ok(found)
}
impl Interchange {
    /// See [Interchange::restore].
    pub(super) fn reopen(self, layout: Layout) -> std::result::Result<Batch, RestoreError> {
        let mut counts = layout.sources.iter().map(|(_, count, _)| *count);
        let explicit = counts
            .try_fold(layout.created, usize::checked_add)
            .filter(|&count| count <= self.records().len());
        let Some(explicit) = explicit else {
            let reason = "the layout counts more records than the export";
            return Err(Fault::at(None, reason).named(|_| None));
        };
        let ids = self.ids.clone();
        self.recomplete(layout, explicit)
            .map_err(|fault| fault.named(|i| ids.get(i).map(|id| id.to_string())))
    }

    fn recomplete(self, mut layout: Layout, explicit: usize) -> std::result::Result<Batch, Fault> {
        let spelled = !self.model.references.is_empty();
        let library = self.outside.as_ref().map(|outside| outside.library.clone());
        let generated = self.generated(explicit)?;
        let ends = self.stated_ends(explicit);
        // Completion infers the direction of a flow end's feature, but an
        // edit can also assign one. An assigned direction shows up as a
        // difference, since completion leaves the feature undirected or
        // chooses another value.
        let (graph, mut directions) = self.explicit_prefix(explicit)?;
        let mut again = Vec::new();
        if !directions.is_empty() {
            graph
                .write_source_json(&mut again)
                .map_err(|_| Error::Unsupported)?;
        }
        let mut input = Some(graph);
        loop {
            let mut graph = match input.take() {
                Some(graph) => graph,
                None => match &library {
                    Some(library) => Self::read_over(&again, library),
                    None => Self::read_with_references(&again),
                }
                .map_err(|_| Error::Unsupported)?,
            };
            for (at, _) in &directions {
                let values = &mut graph.model.nodes[*at].values;
                values.retain(|a| a.field != Field::Direction);
            }
            // Only a direction mismatch can require another mount.
            let layout = if directions.is_empty() {
                std::mem::take(&mut layout)
            } else {
                layout.clone()
            };
            let Self {
                model,
                ids,
                related,
                places,
                outside,
                ..
            } = graph;
            let mut mounted = mount(
                model,
                &ids,
                &related,
                &places,
                outside.as_ref().map(|o| (&o.library, o.handles())),
                layout,
            )?;
            let first = mounted.first();
            let batch = mounted.complete()?;
            let count = directions.len();
            let mut inferred = Vec::with_capacity(count);
            for (index, direction) in std::mem::take(&mut directions) {
                let h = batch.element_at(first + index)?;
                if batch.scalar_text(h, Field::Direction) == Some(&direction) {
                    inferred.push((index, direction));
                }
            }
            directions = inferred;
            if directions.len() < count {
                continue;
            }
            return mounted.checked_with(|batch| {
                let failed = |_| Fault::at(None, "the completed graph cannot be exported");
                let mut found =
                    compare_generated(batch, first, generated, spelled).map_err(failed)?;
                found.ends = compare_ends(batch, first, ends, spelled)?;
                Ok(found)
            });
        }
    }

    fn generated(&self, explicit: usize) -> std::result::Result<Vec<Generated>, Fault> {
        let mut text = Vec::new();
        let nodes = self.model.nodes.iter().enumerate();
        nodes
            .skip(explicit)
            .map(|(index, node)| {
                text.clear();
                self.write_record(&mut text, index)
                    .map_err(|_| Error::Unsupported)?;
                let id = |id: Id| {
                    let text = &self.ids[id.0 as usize];
                    Uuid::parse_str(text).map_err(|_| Fault::at(index, "an identity is not a UUID"))
                };
                let owner = node
                    .owner
                    .ok_or(Fault::at(index, "a generated record has no owner"))?;
                let mut targets = node.elements(Field::Target);
                let target = targets.next().filter(|_| !has_ends(node.kind));
                Ok(Generated {
                    id: id(Id(index as u32))?,
                    owner: id(owner)?,
                    kind: node.kind,
                    target: target.map(id).transpose()?,
                    hash: hash(&text),
                })
            })
            .collect()
    }

    fn stated_ends(&self, explicit: usize) -> StatedEnds {
        let mut found = Vec::new();
        for (index, node) in self.model.nodes[..explicit].iter().enumerate() {
            if !has_ends(node.kind) {
                continue;
            }
            for side in [Side::Source, Side::Target] {
                let ids = node
                    .elements(side.field())
                    .map(|id| self.ids[id.0 as usize].clone());
                found.push((index, side, ids.collect()));
            }
        }
        found
    }

    // Undo what completion adds to explicit records. The contextual ends are
    // answers about the completed graph and compared with it later.
    fn explicit_prefix(
        mut self,
        count: usize,
    ) -> std::result::Result<(Self, Vec<(usize, String)>), Fault> {
        let explicit = |id: Id| (id.0 as usize) < count;
        let records = self.model.nodes.len();
        let generated =
            |id: Id| (count..records).contains(&(id.0 as usize)) || self.library_lacks(id);
        let mut directions = Vec::new();
        for index in 0..count {
            let node = &self.model.nodes[index];
            if node.owner.is_some_and(|id| !explicit(id)) {
                return Err(Fault::at(index, "an explicit record has a generated owner"));
            }
            let lost = |a: &&Assignment| match a.value {
                Value::Element(id) => {
                    let list = matches!(
                        a.field,
                        Field::OwnedRelationship | Field::OwnedRelatedElement
                    );
                    generated(id) && !list
                }
                _ => false,
            };
            if node.values.iter().any(|a| lost(&a)) {
                let reason = "an explicit record refers to a generated one";
                return Err(Fault::at(index, reason));
            }
            if node.kind == Kind::FlowEnd {
                let member = node
                    .elements(Field::OwnedRelationship)
                    .find(|&id| self.model[id].kind.is_a(Kind::FeatureMembership));
                let feature = member
                    .and_then(|id| self.model[id].elements(Field::OwnedRelatedElement).next());
                if let Some(feature) = feature.filter(|&id| explicit(id)) {
                    let at = feature.0 as usize;
                    if let Some(text) = self.model[feature].text(Field::Direction) {
                        directions.push((at, text.to_owned()));
                    }
                }
            }
        }
        for node in &mut self.model.nodes[..count] {
            let ends = has_ends(node.kind);
            node.values.retain(|a| match a.value {
                Value::Projected(_) => !ends,
                _ => a.field != Field::IsImpliedIncluded,
            });
        }
        self.truncate(count);
        Ok((self, directions))
    }
}
