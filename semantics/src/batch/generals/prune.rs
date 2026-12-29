//! Leave out a default that a type already reaches through another general.
use super::{Batch, Handle, HashMap, Kind, Lists, Result};

// The defaults that each type reaches, itself included. Removing a default
// that another path supplies keeps every answer.
struct Reached {
    /// By slot of a visited type, its explicit and inferred generals.
    parents: Lists,
    /// By slot of a default, its place in a mask. Few types are defaults.
    bit: Vec<u8>,
    /// By slot, the number of a visited type in the lists below plus one.
    place: Vec<u32>,
    masks: Vec<u128>,
    /// On a circle, where a path can lead back. Only a walk can tell.
    circular: Vec<bool>,
}

const NONE: u8 = 128;
const DONE: u32 = u32::MAX;

impl Reached {
    // Only the types that the defaults of an open one lead to are visited.
    fn new(
        defaults: &Lists,
        settled: usize,
        generals: impl Fn(usize, &mut Vec<Handle>) -> Result<()>,
    ) -> Result<Self> {
        let mut new = Self {
            parents: Lists::new(defaults.len()),
            bit: vec![NONE; defaults.len()],
            place: vec![0; defaults.len()],
            masks: Vec::new(),
            circular: Vec::new(),
        };
        let mut count = 0;
        for target in (settled..defaults.len()).flat_map(|slot| defaults.at(slot)) {
            let bit = &mut new.bit[target.slot()];
            if *bit == NONE && count < NONE {
                *bit = count;
                count += 1;
            }
        }
        // Tarjan's components: the types of a circle reach the same defaults.
        // The oldest type on the current path that each one reaches.
        let mut oldest = Vec::new();
        let mut found = Vec::new();
        let mut open = Vec::new();
        let mut path: Vec<(usize, usize, usize)> = Vec::new();
        for start in (settled..defaults.len()).filter(|&i| !defaults.at(i).is_empty()) {
            let mut next = (new.place[start] == 0).then_some(start);
            loop {
                if let Some(slot) = next.take() {
                    generals(slot, &mut found)?;
                    new.parents.set(slot, found.drain(..));
                    let at = new.masks.len();
                    let bit = new.bit[slot];
                    new.masks.push(if bit == NONE { 0 } else { 1 << bit });
                    new.circular.push(false);
                    oldest.push(at as u32);
                    new.place[slot] = at as u32 + 1;
                    open.push(at);
                    path.push((slot, at, 0));
                }
                let Some((slot, at, index)) = path.last_mut() else {
                    break;
                };
                let (slot, at) = (*slot, *at);
                let mut above = new.parents.at(slot).iter().chain(defaults.at(slot));
                if let Some(general) = above.nth(*index).map(|h| h.slot()) {
                    *index += 1;
                    let Some(known) = (new.place[general] as usize).checked_sub(1) else {
                        next = Some(general);
                        continue;
                    };
                    if oldest[known] == DONE {
                        new.masks[at] |= new.masks[known];
                    } else {
                        oldest[at] = oldest[at].min(oldest[known]);
                        new.circular[at] |= known == at;
                    }
                    continue;
                }
                path.pop();
                if let Some(&(_, below, _)) = path.last() {
                    new.masks[below] |= new.masks[at];
                    oldest[below] = oldest[below].min(oldest[at]);
                }
                if oldest[at] == at as u32 {
                    let first = open.iter().rposition(|&h| h == at).unwrap();
                    let circle = open.len() > first + 1;
                    for member in open.drain(first..) {
                        new.masks[member] = new.masks[at];
                        new.circular[member] |= circle;
                        oldest[member] = DONE;
                    }
                }
            }
        }
        Ok(new)
    }

    // Whether one of these generals of a type reaches the default.
    fn supplied<'a>(
        &self,
        slot: usize,
        default: Handle,
        mut others: impl Iterator<Item = &'a Handle>,
    ) -> Option<bool> {
        let bit = self.bit[default.slot()];
        let at = |slot: usize| self.place[slot] as usize - 1;
        let reaches = |h: &Handle| self.masks[at(h.slot())] >> bit & 1 != 0;
        (!self.circular[at(slot)] && bit != NONE).then(|| others.any(reaches))
    }
}

impl Batch {
    // Test alternative paths against the currently retained graph. After a
    // redundant default is removed it cannot justify removing another one.
    pub(in crate::batch) fn prune_defaults(
        &self,
        defaults: &mut Lists,
        inferred: &HashMap<Handle, Vec<Handle>>,
    ) -> Result<()> {
        if defaults.is_empty() {
            return Ok(());
        }
        // Every walk uses the same explicit and inferred edges, apart from the
        // defaults being removed.
        let reached = Reached::new(defaults, self.settled, |i, edges| {
            let h = self.session.store.at(i)?;
            if !self.kind(h)?.is_a(Kind::Type) {
                return Ok(());
            }
            // Conjugation replaces the ordinary supertypes. A child can
            // inherit a default through the original type.
            if let Some(id) = self.owned_conjugator(h)? {
                edges.extend(self.session.store.get(id)?.target);
                return Ok(());
            }
            self.explicit_generals(h, edges)?;
            edges.extend(inferred.get(&h).into_iter().flatten());
            Ok(())
        })?;
        let parents = |i: usize| reached.parents.at(i);
        let mut todo: Vec<Handle> = Vec::new();
        // One marker per candidate avoids rehashing every visited edge.
        let mut seen = Vec::new();
        if reached.circular.contains(&true) {
            seen.resize(defaults.len(), 0);
            self.share_cycle_defaults(defaults, parents, &mut seen);
        }
        let mut visit = defaults.len();
        for i in (self.settled..defaults.len()).rev() {
            for index in (0..defaults.at(i).len()).rev() {
                let candidate = defaults.at(i)[index];
                let others = defaults.at(i).iter().filter(|&&other| other != candidate);
                let others = parents(i).iter().chain(others);
                match reached.supplied(i, candidate, others.clone()) {
                    Some(false) => continue,
                    Some(true) => {
                        defaults.remove(i, index);
                        continue;
                    }
                    None => {}
                }
                todo.clear();
                todo.extend(others);
                seen.resize(defaults.len(), 0);
                visit += 1;
                seen[i] = visit;
                while let Some(t) = todo.pop() {
                    if t == candidate {
                        defaults.remove(i, index);
                        break;
                    }
                    if seen[t.slot()] != visit {
                        seen[t.slot()] = visit;
                        todo.extend_from_slice(parents(t.slot()));
                        todo.extend_from_slice(defaults.at(t.slot()));
                    }
                }
            }
        }
        Ok(())
    }
}
