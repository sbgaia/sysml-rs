//! Whether what several places state about one value agrees.
use super::*;

/// A collection, the way from the feature of a member out to the member, the
/// position if only the names of one item count, and whether what rests on a default
/// counts, plus the member itself when it belongs to another instance.
pub(in crate::batch::evaluation::instances) type Asked =
    (Place, Vec<Handle>, Option<usize>, bool, Option<Place>);
/// Two features that say what cannot hold together.
pub(in crate::batch::evaluation::instances) type Clash = Option<(Handle, Handle)>;

impl Evaluator<'_> {
    pub(in crate::batch::evaluation::instances) fn is_product(
        &self,
        values: &[Value],
    ) -> Answer<bool> {
        Ok(match values {
            [Value::Unknown(h)] => self.batch.unit_operation(*h)?.is_some(),
            _ => false,
        })
    }

    pub(super) fn contradicts_case(&mut self, places: &[Place], values: &Values) -> Answer<bool> {
        for &(holder, field) in places {
            if self.contradicts_analysis(holder, field, values)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Whether nothing else gives the feature a value, and what follows from
    // the default contradicts nothing.
    pub(super) fn default_holds(&mut self, equated: &Equated, values: &Values) -> Answer<bool> {
        let mut things = Vec::new();
        Ok(!self.reachable(equated, &mut things)?
            && self.is_tenable(&equated.places, values, &things)?)
    }

    // `things` are the features of parts whose value can depend on this one.
    pub(super) fn reachable(&mut self, equated: &Equated, things: &mut Vec<Place>) -> Answer<bool> {
        for &place in &equated.places {
            if equated.general.contains(&place) {
                continue;
            }
            if equated.places.len() > 1 && self.is_read_elsewhere(place)? {
                return Ok(true);
            }
            let settled = equated.settled.iter().filter(|(p, _)| *p == place);
            let settled: Vec<_> = settled.map(|&(_, site)| site).collect();
            if self.nested(|e| e.reached(place, &settled, &equated.places, things))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // The common value, or None if there is no side or two of them differ. Two
    // numbers that are written in the model have no rounding, so they must be
    // equal exactly.
    pub(in crate::batch::evaluation::instances) fn common(
        &mut self,
        sides: Vec<(Place, Values)>,
    ) -> Answer<Option<Values>> {
        let mut written = Vec::new();
        for (place, values) in &sides {
            if let [Value::Data(number)] = values.as_slice() {
                if sides.len() > 1 && self.nested(|e| e.is_written(*place))? {
                    written.push((place.1, number.clone()));
                }
            }
        }
        for two in written.windows(2) {
            if !operators::equal(&two[0].1, &two[1].1) {
                self.contradicts(two[0].0, two[1].0);
                return Ok(None);
            }
        }
        let mut sides = sides.into_iter();
        let Some((place, first)) = sides.next() else {
            return Ok(None);
        };
        for (other, values) in sides {
            if !self.agree(&first, &values)? {
                self.contradicts(place.1, other.1);
                return Ok(None);
            }
        }
        Ok(Some(first))
    }

    // Whether the value is a literal of the model, however many names lead to it.
    pub(super) fn is_written(&mut self, (holder, field): Place) -> Answer<bool> {
        let b = self.batch;
        if self.supplied(holder, field).is_some() {
            return Ok(false);
        }
        let Some(edge) = b.parameter_binding(field).map_err(binding_error)? else {
            return Ok(false);
        };
        let Some(mut value) = b.session.store.get(edge)?.target else {
            return Ok(false);
        };
        while b.kind(value)? == Kind::OperatorExpression
            && matches!(b.scalar_text(value, Field::Operator), Some("+" | "-"))
        {
            let &[operand] = b.immediate_arguments(value)?.as_slice() else {
                return Ok(false);
            };
            value = operand;
        }
        if b.kind(value)?.is_a(Kind::LiteralExpression) {
            return Ok(true);
        }
        let path = b.named_path(value)?;
        if !path.named {
            return Ok(false);
        }
        let context = self.scope(holder, value)?;
        match self.place(&path.links, context)? {
            Some(place) if place != (holder, field) => self.nested(|e| e.is_written(place)),
            _ => Ok(false),
        }
    }

    // Whether the sides that are computed from the value itself, or hold only
    // at the start, agree with it. A side that stays open says nothing.
    pub(super) fn confirmed(
        &mut self,
        equated: &Equated,
        sides: &[Place],
        values: &Values,
    ) -> Answer<bool> {
        if sides.is_empty() && equated.several.is_empty() || self.checking {
            return Ok(true);
        }
        let places = &equated.places;
        // What was read before did not know the value yet, and what is read
        // now holds only if the value does.
        let active = |(&place, slot): (&Place, &Slot)| match slot {
            &Slot::Active(depth, read) => Some((place, Slot::Active(depth, read))),
            Slot::Open(..) | Slot::Done(..) => None,
        };
        let mut slots: HashMap<_, _> = self.slots.iter().filter_map(active).collect();
        slots.extend(
            places
                .iter()
                .map(|&p| (p, Slot::Done(values.clone(), false))),
        );
        let slots = std::mem::replace(&mut self.slots, slots);
        let clashes = std::mem::take(&mut self.clashes);
        let (inside, outdated) = (self.inside.len(), self.outdated);
        self.checking = true;
        let mut answer = Ok(true);
        for &(holder, field) in sides {
            let side = match self.nested(|e| e.given(holder, field)) {
                Ok(Given::Fixed(side)) => side,
                Err(stop @ Stop::Error(Error::Limit)) => {
                    answer = Err(stop);
                    break;
                }
                _ => continue,
            };
            match self.sequences_equal(values, &side) {
                Ok(Some(false)) => answer = Ok(false),
                Err(stop @ Stop::Error(_)) => answer = Err(stop),
                // Two values that cannot be compared are not the same.
                Err(_) => answer = Ok(false),
                Ok(_) => continue,
            }
            break;
        }
        for (paths, context) in &equated.several {
            match self.nested(|e| e.can_be_equal(paths, *context)) {
                Ok(false) => answer = Ok(false),
                Err(stop @ Stop::Error(Error::Limit)) => answer = Err(stop),
                _ => {}
            }
        }
        self.checking = false;
        self.forget_values(inside);
        self.outdated = outdated;
        self.slots = slots;
        self.clashes = clashes;
        answer
    }

    /// Whether the collections with this value, or with an instance around it, have
    /// room for all that is fixed for their members. KerML 7.3.4.4: the values of a
    /// member are values of the collection, which has no more than its number
    /// allows (8.3.3.1.9). Things that differ in a feature are not the same. A value
    /// that `rests` on a default gives way to the others, but not they to it (7.4.11).
    pub(super) fn has_room(&mut self, places: &[Place], rests: bool) -> Answer<bool> {
        let b = self.batch;
        let ties = b.ties()?;
        for &place in places {
            if !self.fits(place, &[], rests)? {
                return Ok(false);
            }
            // Something else has to say anything about a feature of the members.
            let several = |h| ties.values.get(h).is_some_and(|edges| edges.len() > 1);
            let roles = self.roles(place.1)?;
            let mut roles = roles.0.iter();
            if !roles.any(|h| several(h) || ties.equations.contains_key(h)) {
                continue;
            }
            let (mut object, mut path) = (place.0, vec![place.1]);
            while let Some(feature) = self.objects[object].feature {
                object = self.objects[object].owner;
                if !b.kind(feature)?.is_a(Kind::Feature) {
                    break;
                }
                if !self.fits((object, feature), &path, rests)? {
                    return Ok(false);
                }
                path.push(feature);
            }
        }
        Ok(true)
    }

    /// The same for the collections of one place and what is at the end of the path
    /// in their members.
    pub(in crate::batch::evaluation::instances) fn fits(
        &mut self,
        place: Place,
        path: &[Handle],
        rests: bool,
    ) -> Answer<bool> {
        let ties = self.batch.ties()?;
        let roles = self.roles(place.1)?;
        let mut ends = roles.0.iter().filter_map(|h| ties.ends.get(h)).flatten();
        if !ends.any(|&(tie, _)| ties.ties[tie].subsetting) {
            return Ok(true);
        }
        let path = path
            .iter()
            .map(|&h| self.root(h))
            .collect::<Answer<Vec<_>>>()?;
        for all in self.containing(vec![place])? {
            if self.batch.in_language_library(all.1)? {
                continue;
            }
            let position = self.item_position(place.1, all.1)?;
            let position = position.filter(|&n| n < usize::MAX).map(Some);
            for position in [None].into_iter().chain(position) {
                let inner = (all.0 != place.0).then_some(place);
                let asked = (all, path.clone(), position, rests, inner);
                if let Some((one, other)) = self.clash_in(asked)? {
                    self.contradicts(one, other);
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    // What all members mean by their own feature, so that one answer is for all.
    fn root(&mut self, field: Handle) -> Answer<Handle> {
        let mut roots = Vec::new();
        for &role in &self.roles(field)?.0 {
            if self.roles(role)?.0.len() == 1 {
                roots.push(role);
            }
        }
        Ok(if let [root] = roots[..] { root } else { field })
    }

    fn clash_in(&mut self, asked: Asked) -> Answer<Clash> {
        if let Some(&known) = self.clashes.get(&asked) {
            // Whoever asks while it is looked for is one of the members.
            self.cuts += usize::from(known.is_none());
            return Ok(known.flatten());
        }
        self.clashes.insert(asked.clone(), None);
        let cuts = self.cuts;
        let spare = self.spare.take();
        let budget = spare.map(|spare| std::mem::replace(&mut self.budget, spare));
        let mut found = self.nested(|e| e.find_clash(&asked));
        if let Some(budget) = budget {
            self.spare = Some(std::mem::replace(&mut self.budget, budget));
            if matches!(found, Err(Stop::Error(Error::Limit))) {
                found = Ok(None);
            }
        }
        match found {
            Ok(clash) if clash.is_some() || self.cuts == cuts => {
                self.clashes.insert(asked, Some(clash))
            }
            _ => self.clashes.remove(&asked),
        };
        found
    }

    fn find_clash(&mut self, (all, path, position, rests, inner): &Asked) -> Answer<Clash> {
        // Who lists members means that many, unless a number is written.
        let mut room = match self.stated_bounds(all.0, all.1, None)? {
            Some(_) => self.bounds(all.0, all.1)?.and_then(|bounds| bounds.1),
            None => None,
        };
        let mut members = self.members_inside(*all)?;
        // The member being read may belong to a nested instance, outside
        // the collection's own namespace.
        if let Some(member) = *inner {
            if !members.iter().any(|&(p, _)| p == member) {
                if let Some((count @ 1.., _)) = self.bounds(member.0, member.1)? {
                    members.push((member, count));
                }
            }
        }
        let mut said: Vec<(Value, Handle)> = Vec::new();
        if position.is_some() {
            room = Some(1);
            let at = |(member, _): &(Place, u128)| self.item_position(member.1, all.1);
            let same: Vec<_> = members.iter().map(at).collect::<Answer<_>>()?;
            let mut same = same.iter();
            members.retain(|_| same.next() == Some(position));
        } else if let Some((member, _)) = members
            .iter()
            .find(|(_, count)| room.is_some_and(|room| room < *count))
        {
            return Ok(Some((member.1, all.1)));
        } else if !members.is_empty() && self.fixes(all.1)? {
            // What the collection has as its values, as in `= (p, q)`, are all of them.
            let values = self.fixed_inside(*all, path, *rests);
            let values = self.unless_cut(values)?.unwrap_or_default();
            // One that does not know its values says nothing.
            if !values.is_empty() && !values.iter().any(|v| matches!(v, Value::Unknown(_))) {
                room = Some(values.len() as u128);
                said.extend(values.into_iter().map(|value| (value, all.1)));
            }
        }
        let add = |sum: u128, (_, count): &(Place, u128)| sum.saturating_add(*count);
        let needed = members.iter().fold(0, add);
        let Some(room) = room.filter(|&room| !said.is_empty() || room < needed) else {
            return Ok(None);
        };
        for &(member, _) in &members {
            let values = self.nested(|e| e.fixed_inside(member, path, *rests));
            let mut values = self.unless_cut(values)?.unwrap_or_default();
            if values.is_empty() {
                values = self.written_inside(member, path)?;
            }
            // A list filling the collection leaves no other choice for a
            // required member. Its fixed features must fit at least one item.
            if path.is_empty()
                && values.len() as u128 == room
                && matches!(values.first(), Some(Value::Object(_)))
            {
                for &(other, _) in &members {
                    if other != member && !self.can_include(&values, other)? {
                        return Ok(Some((member.1, other.1)));
                    }
                }
            }
            // Each known value counts once. What only may be one of them says nothing.
            let mut free: Vec<usize> = (0..said.len()).collect();
            for value in values {
                let mut new = true;
                for i in 0..free.len() {
                    match self.same_value(&value, &said[free[i]].0)? {
                        Some(true) => {
                            free.remove(i);
                            new = false;
                            break;
                        }
                        None => new = false,
                        Some(false) => (),
                    }
                }
                if new {
                    said.push((value, member.1));
                }
            }
            if said.len() as u128 > room {
                let other = said.iter().find(|(_, other)| *other != member.1);
                return Ok(Some((member.1, other.map_or(all.1, |(_, other)| *other))));
            }
        }
        Ok(None)
    }

    fn can_include(&mut self, values: &Values, member: Place) -> Answer<bool> {
        let mut fixed = Vec::new();
        for &field in self.features(member.1)?.iter() {
            if self.batch.in_language_library(field)? || !self.fixes(field)? {
                continue;
            }
            let path = [self.root(field)?];
            if let Some(written) = one(self.written_inside(member, &path)?) {
                fixed.push((path, written));
            }
        }
        'items: for value in values {
            let Value::Object(object) = *value else {
                return Ok(true);
            };
            let Some(feature) = self.objects[object].feature else {
                return Ok(true);
            };
            let item = (self.objects[object].owner, feature);
            for (path, written) in &fixed {
                if let Some(actual) = one(self.written_inside(item, path)?) {
                    if self.same_value(&actual, written)? == Some(false) {
                        continue 'items;
                    }
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    // Whether it has a value that is no default.
    fn fixes(&self, feature: Handle) -> Answer<bool> {
        let edge = self
            .batch
            .parameter_binding(feature)
            .map_err(binding_error)?;
        Ok(edge.is_some_and(|edge| !self.batch.flag(edge, Field::IsDefault)))
    }

    // A number that is written there holds for each thing, also if none is known.
    fn written_inside(&mut self, member: Place, path: &[Handle]) -> Answer<Values> {
        let b = self.batch;
        for feature in self.same_inside(member.1, path)? {
            let edge = b.parameter_binding(feature).map_err(binding_error)?;
            if let Some(edge) = edge
                .filter(|&edge| !b.flag(edge, Field::IsDefault) && !b.flag(edge, Field::IsInitial))
            {
                let written = b.value_of(edge)?;
                if b.kind(written)?.is_a(Kind::LiteralExpression) {
                    return self.eval(written, member.0);
                }
            }
        }
        Ok(Vec::new())
    }

    // Whether they are one value. What contradicts itself is none of the others. Two
    // names do not make two things (KerML 7.3.4.4), two items of one feature are two.
    fn same_value(&mut self, a: &Value, b: &Value) -> Answer<Option<bool>> {
        use std::slice::from_ref;
        match (a, b) {
            (Value::Unknown(_), _) | (_, Value::Unknown(_)) => return Ok(Some(false)),
            (&Value::Object(a), &Value::Object(b)) if !self.same_object(a, b) => {
                let (a, b) = (&self.objects[a], &self.objects[b]);
                if (a.owner, a.feature) == (b.owner, b.feature) {
                    return Ok(Some(false));
                }
            }
            _ => (),
        }
        match self.sequences_equal(from_ref(a), from_ref(b)) {
            // Two values that cannot be compared are not the same.
            Err(Stop::Quantity(QuantityError::Incompatible(QuantityIssue::Dimension))) => {
                Ok(Some(false))
            }
            Err(Stop::Quantity(_)) => Ok(None),
            same => same,
        }
    }

    // What is fixed at the end of the path, for each value of the place. Nothing if
    // one of them has nothing there, or nothing that is known. Unknown is only what
    // contradicts itself.
    fn fixed_inside(&mut self, place: Place, path: &[Handle], rests: bool) -> Answer<Values> {
        let Some((&link, rest)) = path.split_last() else {
            let equated = self.equated(place.0, place.1)?;
            let open = vec![Value::Unknown(place.1)];
            let known = |values: &Values| !values.iter().any(|v| matches!(v, Value::Unknown(_)));
            let mut fixed: Option<Values> = None;
            // What only names another place says nothing itself.
            for place in equated
                .places
                .iter()
                .filter(|p| !equated.follows.contains(p))
            {
                let defaults = self.defaults;
                match self.nested(|e| e.given(place.0, place.1)) {
                    Ok(Given::Fixed(values))
                        if !rests && self.defaults != defaults || !known(&values) => {}
                    Ok(Given::Fixed(values)) => match &fixed {
                        Some(known) if !self.agree(known, &values)? => return Ok(open),
                        Some(_) => (),
                        None => fixed = Some(values),
                    },
                    Ok(_) => (),
                    Err(Stop::Unbounded) => self.cuts += 1,
                    Err(stop @ Stop::Error(Error::Limit)) => return Err(stop),
                    // It is fixed again, or this says nothing about it.
                    Err(_) => {
                        let mut all = Vec::new();
                        for &role in &self.roles(place.1)?.0 {
                            let edge = self.batch.owned_feature_value(role);
                            let edge = edge.map_err(binding_error)?;
                            let fixed = edge.filter(|&e| !self.batch.flag(e, Field::IsDefault));
                            if let Some(edge) = fixed {
                                let written = self.batch.value_of(edge)?;
                                let context = self.scope(place.0, written)?;
                                let values = self.nested(|e| e.eval(written, context));
                                all.extend(self.unless_cut(values)?);
                            }
                        }
                        all.retain(|values| known(values));
                        for two in all.windows(2) {
                            if !self.agree(&two[0], &two[1])? {
                                return Ok(open);
                            }
                        }
                        if rests || self.defaults == defaults {
                            fixed = fixed.or(all.pop());
                        }
                    }
                }
            }
            return Ok(fixed.unwrap_or_default());
        };
        let mut found = Vec::new();
        for value in self.member(place.0, place.1)? {
            let Value::Object(object) = value else {
                return Ok(Vec::new());
            };
            let next = self.same_features(place.1, link)?.first().copied();
            let next =
                next.map(|field| self.nested(|e| e.fixed_inside((object, field), rest, rests)));
            match next.transpose()?.and_then(one) {
                Some(value) => found.push(value),
                None => return Ok(Vec::new()),
            }
        }
        Ok(found)
    }

    // Whether they are the same values. Two numbers can differ by their rounding alone.
    pub(in crate::batch::evaluation::instances) fn agree(
        &mut self,
        a: &Values,
        b: &Values,
    ) -> Answer<bool> {
        let same = self.sequences_equal(a, b)?;
        Ok(same.unwrap_or(!a.iter().any(|v| matches!(v, Value::Object(_)))))
    }
}
