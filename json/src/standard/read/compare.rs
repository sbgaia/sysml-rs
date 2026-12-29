//! Compare what the files say with the answers of this model.
use super::super::{
    identities, properties, Contents, Derived, Multiplicity, Property, Read, Standard, Standing,
    Stop,
};
use super::mount::Places;
use super::*;
use crate::batch::{interchange::Walks, properties::LinkRead};
use crate::Error;
use crate::{invalid, read::wire::whole, Batch};
use serde_json::Value;
use std::collections::HashSet;
use std::io;

pub(super) fn compare(
    batch: &mut Batch,
    graph: &Graph,
    places: &Places,
    reading: &mut Reading,
) -> io::Result<()> {
    let claimed = graph.includes_implied.contains(&true);
    let kernel = batch.standard_target(&["Base", "Anything"]);
    let checks_implied = claimed && matches!(kernel, Ok(Some(_)));
    reading.unchecked = claimed && !checks_implied;
    // Derived values can depend on implied relationships, so each file is
    // compared with the model in the form that it claims to have.
    let mut compare = |batch: &Batch, implied: bool, ids| {
        let derived = Derived::Known;
        let mut standard = Standard::new(batch, Contents { derived, implied }, ids)?;
        // Nothing leaves this model here, so any identity will do.
        standard.standing.fill(Standing::Lasting);
        standard.compare(graph, places, reading)
    };
    if graph.includes_implied.contains(&false) {
        let ids = identities(batch)?;
        batch.without_implied(|batch| compare(batch, false, ids))?;
    }
    if !checks_implied {
        return Ok(());
    }
    batch
        .complete()
        .map_err(|_| invalid("the implied relationships cannot be derived"))?;
    compare(batch, true, identities(batch)?)
}

type Columns = Vec<(&'static Property, Option<&'static LinkRead>)>;

impl Standard<'_> {
    fn compare(&self, graph: &Graph, places: &Places, reading: &mut Reading) -> io::Result<()> {
        let mut same = HashMap::new();
        if self.contents.implied {
            self.match_implied(graph, places, &mut same, reading);
        }
        let mut columns = HashMap::<Kind, Columns>::new();
        let mut text = Vec::new();
        for (r, place) in graph.records.iter().zip(places) {
            let Some(h) = *place else { continue };
            if graph.includes_implied[r.file] != self.contents.implied {
                continue;
            }
            let fields = members(r.site).map_err(io::Error::other)?;
            let columns = columns.entry(r.kind).or_insert_with(|| {
                let read = |p: &'static Property| (p, LinkRead::find(p.owner, p.name));
                properties(r.kind).into_iter().map(read).collect()
            });
            // The implied relationships of an element can depend on a missing one.
            let partial = self.contents.implied && self.open.affects(h);
            let walks = Walks::default();
            for &(property, link) in columns.iter().filter(|c| !partial || c.1.is_none()) {
                let Some(stated) = fields.get(property.name).map(|raw| raw.get()) else {
                    continue;
                };
                text.clear();
                let computed = match self.property(h, property, link, &walks, &mut text) {
                    Ok(()) => Some(std::str::from_utf8(&text).map_err(io::Error::other)?),
                    // The model has no value where the standard wants one.
                    Err(Stop::Unknown(Error::Missing)) => Some("null"),
                    // Nothing contradicts a value that depends on a missing element.
                    Err(Stop::Unknown(_)) if self.open.affects(h) => continue,
                    Err(Stop::Unknown(_)) => None,
                    Err(Stop::Refused(error)) => return Err(error),
                };
                if computed.is_some_and(|computed| agree(property, stated, computed, &same)) {
                    continue;
                }
                reading.differences.push(Difference {
                    element_id: r.id,
                    property: property.name,
                    stated: stated.to_owned(),
                    computed: computed.map(str::to_owned),
                });
            }
        }
        Ok(())
    }

    /// Pair the implied relationships of each element by metaclass and end.
    /// The identities of a pair then count as the same.
    fn match_implied(
        &self,
        graph: &Graph,
        places: &Places,
        same: &mut HashMap<Uuid, Uuid>,
        reading: &mut Reading,
    ) {
        let batch = self.batch;
        let nodes = batch.nodes();
        let explicit = batch.explicit_elements().len();
        let mut used = HashSet::new();
        for (r, place) in graph.records.iter().zip(places) {
            let Some(owner) = place.filter(|&h| !self.open.affects(h)) else {
                continue;
            };
            if !graph.includes_implied[r.file] {
                continue;
            }
            let stated = r.children.iter().flatten().copied();
            let mut unmatched = Vec::new();
            for i in stated.filter(|&i| places[i].is_none()) {
                let record = &graph.records[i];
                let end = graph.end(record);
                let target = end.and_then(|id| {
                    graph
                        .index
                        .get(&id)
                        .map_or(Some(id), |&t| places[t].map(|h| self.ids[h.slot()]))
                });
                let found = nodes[owner.slot()].children.iter().copied().find(|h| {
                    let node = &nodes[h.slot()];
                    h.slot() >= explicit
                        && node.kind == record.kind
                        && !used.contains(h)
                        && (target.is_none() || node.target.map(|t| self.ids[t.slot()]) == target)
                });
                match found {
                    Some(h) => {
                        used.insert(h);
                        self.pair(graph, i, h, same);
                    }
                    None => unmatched.push((record.id, record.kind, end)),
                }
            }
            let owner_id = r.id;
            let report = |(element_id, kind, target_id), in_file| ImpliedDifference {
                element_id,
                owner_id,
                kind,
                target_id,
                in_file,
            };
            reading
                .implied
                .extend(unmatched.into_iter().map(|row| report(row, true)));
            for h in &nodes[owner.slot()].children {
                if h.slot() >= explicit && !used.contains(h) {
                    let node = &nodes[h.slot()];
                    let target = node.target.map(|t| self.ids[t.slot()]);
                    reading
                        .implied
                        .push(report((self.ids[h.slot()], node.kind, target), false));
                }
            }
        }
    }

    fn pair(&self, graph: &Graph, i: usize, h: Handle, same: &mut HashMap<Uuid, Uuid>) {
        let nodes = self.batch.nodes();
        let mut pending = vec![(i, h)];
        while let Some((i, h)) = pending.pop() {
            let record = &graph.records[i];
            same.insert(record.id, self.ids[h.slot()]);
            let stated = record.children.iter().flatten().copied();
            let own = nodes[h.slot()].children.iter().copied();
            pending.extend(
                stated
                    .zip(own)
                    .filter(|&(i, h)| graph.records[i].kind == nodes[h.slot()].kind),
            );
        }
    }
}

fn agree(property: &Property, stated: &str, computed: &str, same: &HashMap<Uuid, Uuid>) -> bool {
    if stated == computed {
        return true;
    }
    if matches!(property.read, Read::Real) {
        // Parsed as JSON the last digit could change.
        let [a, b] = [stated, computed].map(|text| text.parse::<f64>().ok());
        return a.is_some() && a == b;
    }
    if matches!(property.read, Read::Integer) {
        return whole(stated) == computed;
    }
    let [Ok(mut stated), Ok(mut computed)] = [stated, computed].map(serde_json::from_str::<Value>)
    else {
        return false;
    };
    let mut implied = false;
    for item in match &mut stated {
        Value::Array(items) => items.iter_mut(),
        other => std::slice::from_mut(other).iter_mut(),
    } {
        // A reference can carry further members.
        let Some(id) = item.get("@id").and_then(Value::as_str) else {
            continue;
        };
        let Ok(mut id) = Uuid::try_parse(id) else {
            return false;
        };
        if let Some(&own) = same.get(&id) {
            (id, implied) = (own, true);
        }
        *item = serde_json::json!({ "@id": id.to_string() });
    }
    // The order among implied relationships has no meaning.
    if implied || property.multiplicity == Multiplicity::Unordered {
        for value in [&mut stated, &mut computed] {
            if let Value::Array(items) = value {
                items.sort_by_cached_key(Value::to_string);
            }
        }
    }
    stated == computed
}
