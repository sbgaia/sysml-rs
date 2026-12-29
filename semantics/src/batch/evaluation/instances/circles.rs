//! Things that name each other. A search that comes back to itself leaves what it
//! found on the way open until its first step has ended, and is repeated while more
//! names of a thing are found (KerML 7.4.6.3: what is bound is the same thing).
use super::equations::Place;
use super::*;
use crate::batch::operations::closure;

/// The other names of an instance.
pub(super) struct Names {
    found: Rc<[Instance]>,
    state: Search,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Search {
    /// They are being looked for, since this depth. Whether they were read meanwhile.
    Active(usize, bool),
    /// They hold as long as the circle that comes back to this depth is open.
    Open(usize),
    /// Those of the last round. There can be more.
    Again,
    Done,
}

/// What was found inside of a circle that is still open.
pub(super) enum Inside {
    Slot(Place),
    Names(Nth),
}

impl Evaluator<'_> {
    /// The names of an instance that has this place, one set for all who ask.
    pub(super) fn names_of(&mut self, of: Nth) -> Answer<Rc<[Instance]>> {
        let (place, index) = of;
        let mut before = Rc::default();
        if let Some(known) = self.others.get_mut(&of) {
            match &mut known.state {
                Search::Done => return Ok(Rc::clone(&known.found)),
                Search::Again => before = Rc::clone(&known.found),
                Search::Open(depth) | Search::Active(depth, _) => {
                    self.cuts += 1;
                    self.reach = self.reach.max(*depth);
                    if let Search::Active(_, read) = &mut known.state {
                        *read = true;
                    }
                    return Ok(Rc::clone(&known.found));
                }
            }
        }
        let (found, reach) = self.circle(|e| {
            let state = Search::Active(e.depth, false);
            let found = Rc::clone(&before);
            e.others.insert(of, Names { found, state });
            let found = e.nested(|e| e.find_names(place, index));
            let read = e.others.remove(&of).map(|known| known.state);
            let read = matches!(read, Some(Search::Active(_, true)));
            let more = |found: &Vec<Instance>| found.iter().any(|name| !before.contains(name));
            let more = read && found.as_ref().is_ok_and(more);
            if let Ok(found) = &found {
                before = found.as_slice().into();
            }
            e.outdated |= more;
            (found, more)
        });
        found?;
        let mut state = Search::Done;
        if reach > 0 {
            state = Search::Open(reach);
            self.inside.push(Inside::Names(of));
        }
        let found = Rc::clone(&before);
        self.others.insert(of, Names { found, state });
        Ok(before)
    }

    /// Search until nothing that was read on the way is found to be more than it
    /// was then. What is found inside of a circle holds until the outermost search
    /// that it comes back to has ended, at the depth that is returned. The search
    /// says whether it was read before its own answer was known.
    pub(super) fn circle<T>(
        &mut self,
        mut search: impl FnMut(&mut Self) -> (Answer<T>, bool),
    ) -> (Answer<T>, usize) {
        let outer = std::mem::take(&mut self.reach);
        let outdated = std::mem::take(&mut self.outdated);
        let start = self.inside.len();
        let defaults = self.defaults;
        loop {
            // Only what the last round used counts.
            self.defaults = defaults;
            let (answer, early) = search(self);
            if self.reach > self.depth {
                let reach = self.reach;
                self.reach = reach.max(outer);
                self.outdated |= outdated || early;
                self.reopen(start, reach);
                return (answer, reach);
            }
            // Nothing is final after an error: whoever asked can go on without this.
            let failed = matches!(answer, Err(Stop::Error(_)));
            let again = self.outdated && !failed;
            if again || !early {
                let found = self.inside.split_off(start);
                self.close(found, !again && !failed);
            }
            (self.reach, self.outdated) = (0, false);
            if !again {
                (self.reach, self.outdated) = (outer, outdated);
                return (answer, 0);
            }
        }
    }

    // What was found inside of a circle that is itself part of an outer one holds
    // only as long as that one is open.
    fn reopen(&mut self, start: usize, reach: usize) {
        for found in &self.inside[start..] {
            let depth = match found {
                Inside::Slot(place) => match self.slots.get_mut(place) {
                    Some(Slot::Open(depth, _)) => depth,
                    _ => continue,
                },
                Inside::Names(of) => match self.others.get_mut(of) {
                    Some(Names {
                        state: Search::Open(depth),
                        ..
                    }) => depth,
                    _ => continue,
                },
            };
            *depth = reach.max(*depth);
        }
    }

    /// The values that were found since then end with the slots that they are in. The
    /// names stay.
    pub(super) fn forget_values(&mut self, start: usize) {
        let found = self.inside.split_off(start).into_iter();
        let names = found.filter(|found| matches!(found, Inside::Names(_)));
        self.inside.extend(names);
    }

    // The circle in which this was found has ended. It is final, or it is looked for
    // again: these are the names of which there can be more.
    pub(super) fn close(&mut self, found: Vec<Inside>, last: bool) -> Vec<Nth> {
        let mut again = Vec::new();
        for found in found {
            match found {
                Inside::Slot(place) => {
                    if let Some(Slot::Open(..)) = self.slots.get(&place) {
                        self.slots.remove(&place);
                    }
                }
                Inside::Names(of) => match self.others.get_mut(&of) {
                    Some(names) if matches!(names.state, Search::Open(_)) => {
                        names.state = if last { Search::Done } else { Search::Again };
                        again.extend((!last).then_some(of));
                    }
                    _ => (),
                },
            }
        }
        again
    }

    // Whether the way to this name leads through the same instance, as in
    // v.engine.vehicle if that is v.
    fn is_inside_itself(&self, name: Instance) -> bool {
        let mut met = self.objects[name].owner;
        while self.objects[met].feature.is_some() {
            if self.same_object(met, name) {
                return true;
            }
            met = self.objects[met].owner;
        }
        false
    }

    /// Whether the model can say something about this feature that it does not say
    /// about the same one under the other name: the first name has another feature for
    /// it or members of its own, it or what is around it is a kind of something or one
    /// of several, or a statement belongs to a thing that is around this name only.
    /// What a name like v.engine.vehicle has from the types of v is known already.
    pub(super) fn says_more(&mut self, (one, field): Place, other: Place) -> Answer<bool> {
        let b = self.batch;
        let ties = b.ties()?;
        let known = self.roles(other.1)?.0.contains(&field);
        if !(known && self.is_inside_itself(one)) {
            // A feature that is redefined under the other name must share
            // an instance with its redefinition, even without an explicit value.
            if field != other.1 || !self.same_object(one, other.0) {
                return Ok(true);
            }
            let mut object = one;
            while let Some(feature) = self.objects[object].feature {
                let owner = self.objects[object].owner;
                let mut members = b.owned_relationships(feature, Kind::FeatureMembership);
                if object == one && members.next().is_some()
                    || ties.lives.contains_key(&feature)
                    || self.has_general_feature(feature)?
                    || b.kind(feature)?.is_a(Kind::Feature)
                        && self.exact_count(owner, feature)? != Some(1)
                {
                    return Ok(true);
                }
                object = owner;
            }
        }
        // Statements about the feature that are made around this name only.
        let roles = self.roles(field)?;
        let known: Vec<_> = roles.0.iter().filter_map(|h| ties.scopes.get(h)).collect();
        if known.is_empty() {
            return Ok(false);
        }
        for name in self.around(one) {
            // From here on a shorter name says the same: a.n.n for a.n.n.n if a.n is a.
            if name != one && self.same_object(name, one) && self.is_inside_itself(name) {
                break;
            }
            let feature = self.objects[name].feature.ok_or(Stop::Unsupported)?;
            let types = closure(feature, |h| b.session.inheritance_generals(h))?;
            self.budget.spend(1 + types.len() / 16)?;
            for ty in types {
                let said = |scopes: &&HashMap<Handle, bool>| {
                    scopes
                        .get(&ty)
                        .is_some_and(|&through| through || name == one)
                };
                if known.iter().any(said) && !self.has_name_in(name, other.0, ty)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // The object and what it is in.
    fn around(&self, object: Instance) -> Vec<Instance> {
        let outer = |&object: &Instance| Some(self.objects[object].owner);
        let around = std::iter::successors(Some(object), outer);
        around
            .take_while(|&h| self.objects[h].feature.is_some())
            .collect()
    }

    // Whether the thing is of this type under one of the names around the object.
    fn has_name_in(&self, thing: Instance, object: Instance, ty: Handle) -> Answer<bool> {
        for name in self.around(object) {
            let feature = self.objects[name].feature.ok_or(Stop::Unsupported)?;
            if self.same_object(name, thing) && self.batch.specializes(feature, ty)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
