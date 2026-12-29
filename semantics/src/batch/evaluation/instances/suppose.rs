//! Whether a default can hold. It gives way to every fixed value (KerML
//! 7.4.11), also to one that it contradicts only through what follows from it:
//! it can choose which part a reference names, and that part then has to agree
//! with everything that is said about it under this name.
use super::equations::Place;
use super::*;
use std::collections::HashSet;

/// Two places that have the same instance as long as a default is supposed to
/// hold. The first one only names it.
pub(super) type Supposed = (Place, Place);

impl Evaluator<'_> {
    /// Whether the default can have these values at the places. `things` are the
    /// features of parts whose value can depend on it. The places themselves
    /// count as well if they have features, also those of data.
    pub(super) fn is_tenable(
        &mut self,
        places: &[Place],
        values: &Values,
        things: &[Place],
    ) -> Answer<bool> {
        let mut things = things.to_vec();
        if values.iter().any(|v| matches!(v, Value::Object(_))) {
            things.retain(|thing| !places.contains(thing));
            things.extend(places);
        }
        // Defaults that are read on the way are supposed to hold as well. Of
        // several that cannot hold together none is certain.
        if things.is_empty() || self.supposing {
            return Ok(true);
        }
        // Whoever asks for the default can itself follow from it, so what is
        // being computed now is computed again.
        let done = |&place: &Place| (place, Slot::Done(values.clone(), false));
        let given: HashMap<_, _> = places.iter().map(done).collect();
        let slots = std::mem::replace(&mut self.slots, given);
        let clashes = std::mem::take(&mut self.clashes);
        let others = std::mem::take(&mut self.others);
        // Names that follow from the default end with it.
        let frames = std::mem::take(&mut self.frames);
        let names = std::mem::take(&mut self.names);
        let elsewhere = std::mem::take(&mut self.elsewhere);
        let before = self.objects.len();
        let built = self.built.clone();
        let inside = std::mem::take(&mut self.inside);
        let outdated = self.outdated;
        let bound = std::mem::take(&mut self.bound);
        self.supposing = true;
        let answer = self.nested(|e| e.agrees(&things, places));
        self.supposing = false;
        self.supposed.clear();
        self.inside = inside;
        self.outdated = outdated;
        self.bound = bound;
        self.slots = slots;
        self.clashes = clashes;
        self.others = others;
        self.frames = frames;
        self.names = names;
        self.elsewhere = elsewhere;
        for object in &mut self.objects[..before] {
            object.named.retain(|&name| name < before);
        }
        self.built = built;
        answer
    }

    fn agrees(&mut self, things: &[Place], given: &[Place]) -> Answer<bool> {
        let mut objects = Vec::new();
        for &thing in things {
            let Some(real) = self.instance_at(thing)? else {
                continue;
            };
            let object = &self.objects[real];
            let origin = (object.owner, object.feature.ok_or(Stop::Unsupported)?);
            if object.constructed {
                self.named_as(thing, real)?;
            } else if !self.same_place(origin, thing)? {
                self.supposed.push((thing, origin));
            }
            objects.push(real);
        }
        // What was read so far did not know that these are the same parts.
        self.slots.retain(|place, _| given.contains(place));
        self.others.clear();
        let mut seen = HashSet::new();
        for object in objects {
            if !self.is_consistent(object, &mut seen)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Whether no feature of the instance has two fixed values that differ,
    // under all its names and also inside its parts.
    fn is_consistent(&mut self, object: Instance, seen: &mut HashSet<Instance>) -> Answer<bool> {
        if !seen.insert(object) {
            return Ok(true);
        }
        let b = self.batch;
        let mut names = vec![object];
        names.extend(self.other_names(object)?.iter());
        if self.goes_round(&names)? {
            return Ok(true);
        }
        for name in names {
            let Some(feature) = self.objects[name].feature else {
                continue;
            };
            for &field in self.features(feature)?.iter() {
                self.budget.spend(1)?;
                let kind = b.kind(field)?;
                if b.in_language_library(field)?
                    || kind.is_a(Kind::Step)
                    || kind.is_a(Kind::Connector)
                {
                    continue;
                }
                let conflicts = self.conflicts;
                let values = answered(self.nested(|e| e.member(name, field)))?;
                if self.conflicts != conflicts {
                    return Ok(false);
                }
                for value in values.into_iter().flatten() {
                    let Value::Object(part) = value else { continue };
                    if !self.nested(|e| e.is_consistent(part, seen))? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    // Whether the way to the thing passes the same feature before, whatever name it
    // has: the parent of a parent. Things of one kind can go on like this without an
    // end, and the model says nothing new about them, unless a path does so.
    fn goes_round(&mut self, names: &[Instance]) -> Answer<bool> {
        let ties = self.batch.ties()?;
        for &name in names {
            let Some(feature) = self.objects[name].feature else {
                return Ok(false);
            };
            let mut count = 1;
            let mut around = self.objects[name].owner;
            while let Some(h) = self.objects[around].feature {
                count += usize::from(h == feature);
                around = self.objects[around].owner;
            }
            if count == 1 {
                return Ok(false);
            }
            // A path through the same feature twice can constrain the second
            // occurrence. It does not constrain every repetition after that.
            self.budget.spend(ties.ties.len())?;
            let mut paths = ties.ties.iter().flat_map(|tie| &tie.ends);
            if paths.any(|path| path.links.iter().filter(|&&h| h == feature).count() >= count) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The places that a supposed default makes the same as this one, each with
    /// whether the given place is the one that only names the other.
    pub(super) fn supposed_places(&mut self, place: Place) -> Answer<Vec<(Place, bool)>> {
        let mut found = Vec::new();
        for (name, origin) in self.supposed.clone() {
            if self.same_place(name, place)? {
                found.push((origin, true));
            } else if self.same_place(origin, place)? {
                found.push((name, false));
            }
        }
        Ok(found)
    }
}
