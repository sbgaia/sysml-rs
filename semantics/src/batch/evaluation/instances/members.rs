//! The values of a feature that has none of its own: its own instances, or
//! those of the features that subset it.
use super::equations::Place;
use super::*;
use crate::batch::operations::closure;
use crate::handles::HandleSet;

impl Evaluator<'_> {
    /// A feature without a value stands for its own instances, provided that
    /// the model states how many there are, or for the members of the
    /// collection if the caller says that all are listed. `same` are other
    /// places of the same instances.
    pub(super) fn valueless(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
    ) -> Answer<Values> {
        if self.batch.name(field)? == "pi"
            && self.batch.standard_target(&["TrigFunctions", "pi"])? == Some(field)
        {
            return Ok(vec![Value::Data(super::super::ratios::pi())]);
        }
        if self.varies(field)? {
            return self.open(field, "can be any of several variants");
        }
        if !self.fits((holder, field), &[], false)? {
            return Ok(vec![Value::Unknown(field)]);
        }
        let Some(count) = self.exact_count(holder, field)? else {
            return match self.listed_values(holder, field, same)? {
                Some(values) => {
                    self.unordered.insert((holder, field));
                    Ok(values)
                }
                None => self.open(field, "has no known number of values"),
            };
        };
        if let Some(items) = self.placed_items(holder, field, same, count)? {
            return Ok(items);
        }
        // A subsetting feature can give one of the instances its own values.
        // Use the subsetting features only if they are complete.
        // A step that surely happens is equated with what it subsets. What another
        // one says does not decide.
        let step = count == 1 && self.batch.kind(field)?.is_a(Kind::Step);
        // A usage without a number is read as one thing, but by SysML 7.6.3 it can
        // have more values than what subsets it, unless something says that it is one
        // or the caller says that all are listed.
        let one = count == 1 && self.is_at_most_one((holder, field))?;
        let assumed = count == 1 && !one && !self.listed;
        let mut doubts = Values::new();
        let mut several = false;
        let mut partial = false;
        let (mut values, mut apart) = (Vec::new(), Rc::default());
        match self.subsetting_values(holder, field, same, one)? {
            Some(values) if values.is_empty() => (),
            // SysML 7.6.1. The original part remains unchanged, whatever its specials
            // say and however many there are.
            Some(values) if assumed && values.len() == 1 => doubts = values,
            members if assumed && !self.counting => {
                several = true;
                doubts = members.unwrap_or_default();
            }
            _ if step => (),
            // A variant is one of them then, but it is not known which.
            Some(values)
                if values.len() == count as usize
                    && !self.has_open_variant(holder, field, same, true)? =>
            {
                self.unordered.insert((holder, field));
                return Ok(values);
            }
            // The others are none of the listed things, so a default holds for them
            // (KerML 7.3.4.4, SysML 7.13.4).
            Some(known)
                if known.len() < count as usize
                    && self.is_thing(field)?
                    && !self.has_open_variant(holder, field, same, true)? =>
            {
                match self.listed_apart(holder, field, same)? {
                    Some(members) => (values, apart) = (known, members),
                    None => partial = true,
                }
            }
            // They exist, but it is not known which one a listed member is.
            _ if count > 1 => partial = true,
            _ => return self.open(field, "has no known number of values"),
        }
        // One instance is found under its other names, except as a variant. Of
        // several it is not known which one has what an uncertain member says.
        let vague = if count == 1 {
            self.has_open_variant(holder, field, same, false)?
        } else {
            partial || !self.knows_members(holder, field, same)?
        };
        if self.reasons.wanted {
            // Names what gives a value that need not hold here.
            self.is_said_elsewhere((holder, field), &[], false)?;
        }
        if vague {
            (values, apart) = (Vec::new(), Rc::default());
        } else if !values.is_empty() {
            self.unordered.insert((holder, field));
        }
        for index in values.len() as u32..count {
            let object = self.object(field, holder, Vec::new())?;
            self.objects[object].index = index;
            self.objects[object].vague = vague;
            self.objects[object].apart = Rc::clone(&apart);
            if several {
                self.several.push(object);
            }
            for doubt in &doubts {
                if let &Value::Object(other) = doubt {
                    self.doubts.push((object, other));
                }
            }
            values.push(Value::Object(object));
        }
        Ok(values)
    }

    // The values of a collection whose members all name an item of it, each another
    // one: `part first :> wheels = wheels#(1)`. The unique values of a feature are
    // different (KerML 8.4.3.4), so nothing but its name says more about an item, and
    // there are no other things than these.
    fn placed_items(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
        count: u32,
    ) -> Answer<Option<Values>> {
        if count < 2 || !self.is_thing(field)? || !self.batch.is_unique(field) {
            return Ok(None);
        }
        // Another name of the holder can declare it again. Anything else that is this
        // collection can have the items at other places.
        for &(other, name) in same {
            let again =
                self.roles(field)?.0.contains(&name) || self.roles(name)?.0.contains(&field);
            if !again || !self.same_object(other, holder) {
                return Ok(None);
            }
        }
        let members = self.subsets(&[(holder, field)])?.unwrap_or_default();
        let mut items = HashMap::new();
        for &(_, member) in &members {
            let place = self.item_position(member, field)?;
            // An item is one thing, so what has another number contradicts that.
            let number = self.declared_bounds(holder, member)?;
            if place.is_none_or(|n| n > count as usize || items.insert(n, member).is_some())
                || matches!(number, Some((2.., _) | (_, Some(0))))
            {
                return Ok(None);
            }
        }
        // The thing has the same items under each of its names, or none has them.
        let mut place = (holder, field);
        if let Some(real) = self.objects[holder].same {
            let of = self.objects[real].feature.ok_or(Stop::Unsupported)?;
            place = (real, self.same_role(of, field)?.unwrap_or(field));
        }
        if items.is_empty()
            || !self.knows_members(place.0, place.1, same)?
            || self.has_open_variant(holder, field, same, false)?
        {
            return Ok(None);
        }
        let mut values = Values::new();
        for index in 0..count {
            let member = items.get(&(index as usize + 1)).copied();
            let object = self.object(member.unwrap_or(field), holder, Vec::new())?;
            let mut apart = Vec::new();
            for &(_, other) in members.iter().filter(|&&(_, h)| Some(h) != member) {
                apart.extend(&self.roles(other)?.0);
            }
            let value = match member {
                Some(member) => self
                    .batch
                    .parameter_binding(member)
                    .map_err(binding_error)?,
                None => None,
            };
            let object = &mut self.objects[object];
            object.item = value.map(|value| (value, field));
            object.index = if member.is_some() { 0 } else { index };
            object.apart = apart.into();
            values.push(Value::Object(self.objects.len() - 1));
        }
        Ok(Some(values))
    }

    // The members that have some of the values, with what they redefine. None if one
    // of them is read from a position of the collection: that can be any value.
    fn listed_apart(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
    ) -> Answer<Option<Rc<[Handle]>>> {
        let mut places = vec![(holder, field)];
        places.extend(same.iter().filter(|&&place| place != (holder, field)));
        // What a member without a number says holds for all of them.
        for &(_, other) in same.iter().filter(|place| place.1 != field) {
            let member = self.batch.specializes(other, field)?;
            if (member || self.batch.specializes(field, other)?) && self.declares(other)? {
                return Ok(None);
            }
        }
        let mut members = Vec::new();
        for (_, member) in self.listed_parts(&places)?.unwrap_or_default() {
            if self.item_position(member, field)?.is_some() {
                return Ok(None);
            }
            members.extend(&self.roles(member)?.0);
        }
        Ok(Some(members.into()))
    }

    // The members of a collection whose number the model leaves open.
    fn listed_values(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
    ) -> Answer<Option<Values>> {
        let b = self.batch;
        // Whether a single optional thing exists is no question of a list, and
        // a parameter has what the caller or the calculation gives.
        let mut bounds = match self.declared_bounds(holder, field)? {
            Some(bounds @ (_, None | Some(2..))) if self.listed => bounds,
            _ => return Ok(None),
        };
        // Equal features have the same number of values.
        for &(holder, field) in same {
            let own = match self.declared_bounds(holder, field)? {
                Some(own) => own,
                None if self.single(field)? => (1, Some(1)),
                None => return Ok(None),
            };
            bounds.0 = bounds.0.max(own.0);
            bounds.1 = bounds.1.into_iter().chain(own.1).min();
        }
        if b.scalar_text(field, Field::Direction).is_some()
            || b.in_language_library(field)?
            || self.has_other_members(holder, field, same)?
            || !self.knows_members(holder, field, same)?
        {
            return Ok(None);
        }
        let values = self.subsetting_values(holder, field, same, false)?;
        Ok(values.filter(|values| {
            let count = values.len() as u128;
            count >= bounds.0 && bounds.1.is_none_or(|upper| count <= upper)
        }))
    }

    // Whether the model gives the collection members that are no features of
    // its holder, or that a missing name hides.
    fn has_other_members(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
    ) -> Answer<bool> {
        let b = self.batch;
        let mut places = vec![(holder, field)];
        places.extend(same.iter().filter(|&&place| place != (holder, field)));
        let ties = b.ties()?;
        for &(holder, field) in &places {
            let mut names = vec![holder];
            names.extend(self.other_names(holder)?.iter());
            for name in names {
                let Some(owner) = self.objects[name].feature else {
                    continue;
                };
                if self.has_unknown_general(owner)? {
                    return Ok(true);
                }
                for &member in self.features(owner)?.iter() {
                    if !b.in_language_library(member)? && !self.roles(member)?.1
                        || self.subsets_unknown(member)?
                    {
                        return Ok(true);
                    }
                }
            }
            let (roles, all) = &*self.roles(field)?;
            if !*all {
                return Ok(true);
            }
            for role in roles {
                if ties.inverted.contains(role) || ties.assigned.contains_key(b.name(*role)?) {
                    return Ok(true);
                }
                for &(tie, end) in ties.ends.get(role).into_iter().flatten() {
                    let tie = &ties.ties[tie];
                    if tie.subsetting || tie.ends[end].prefix || tie.value && end == 0 {
                        continue;
                    }
                    // What reads the collection or equals it says nothing new
                    // about it, unless it has members of its own or a number.
                    let reads = tie.value || tie.argument;
                    let other = tie.ends.get(if reads { 0 } else { 1 - end.min(1) });
                    let silent = match other.and_then(|end| end.links.last()) {
                        Some(&other) if reads => !self.has_users(other)?,
                        Some(&other) if tie.equates => {
                            let bounds = self.declared_bounds(holder, other)?;
                            matches!(bounds, Some((0, _))) && !self.has_users(other)?
                        }
                        _ => false,
                    };
                    if !silent && self.concerns(tie, end, (holder, field))? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    // Whether the feature subsets something that is not found.
    fn subsets_unknown(&self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        let mut todo = vec![feature];
        let mut seen = std::collections::HashSet::new();
        while let Some(h) = todo.pop() {
            if !b.kind(h)?.is_a(Kind::Feature) || !seen.insert(h) || b.in_language_library(h)? {
                continue;
            }
            let links = b.owned_relationships(h, Kind::FeatureChaining);
            for edge in b.owned_relationships(h, Kind::Subsetting).chain(links) {
                match b.session.store.get(edge)?.target {
                    Some(target) => todo.push(target),
                    None => return Ok(true),
                }
            }
        }
        Ok(false)
    }

    // The instance is one of the variants, but the model does not say which.
    pub(super) fn varies(&self, field: Handle) -> Answer<bool> {
        let b = self.batch;
        let mut todo = vec![field];
        let mut seen = std::collections::HashSet::new();
        while let Some(h) = todo.pop() {
            if b.member_kind(h)? == Some(Kind::VariantMembership) {
                if h == field {
                    return Ok(false);
                }
            } else if b.flag(h, Field::IsVariation) {
                return Ok(true);
            } else if b.kind(h)?.is_a(Kind::Feature)
                && seen.insert(h)
                && !b.in_language_library(h)?
            {
                // A feature that subsets a variation is one of the variants too.
                todo.extend(b.session.inheritance_generals(h)?);
            }
        }
        let types = b.complete_types(field)?;
        Ok(types.into_iter().any(|ty| b.flag(ty, Field::IsVariation)))
    }

    // None if one of the subsetting features has no known values. Whatever is a value
    // of `one` thing is that thing.
    fn subsetting_values(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
        one: bool,
    ) -> Answer<Option<Values>> {
        let mut places = vec![(holder, field)];
        places.extend(same.iter().filter(|&&place| place != (holder, field)));
        let Some(subsets) = self.listed_parts(&places)? else {
            return Ok(None);
        };
        let mut values: Values = Vec::new();
        let mut needed = 0;
        let mut speaks = false;
        for (holder, member) in subsets {
            let given = match self.member(holder, member) {
                Err(Stop::Unbounded) if one => continue,
                Err(Stop::Unbounded) => {
                    let position = self.item_position(member, field)?;
                    needed = needed.max(position.ok_or(Stop::Unbounded)?);
                    speaks |= self.declares(member)?;
                    continue;
                }
                given => given?,
            };
            let before = values.len();
            for value in given {
                let several = matches!(value, Value::Object(x) if self.several.contains(&x));
                if several || matches!(value, Value::Unknown(_)) {
                    if one {
                        continue;
                    }
                    return Ok(None);
                }
                let mut repeated = false;
                for known in &values[..before] {
                    match self.is_same_member(field, known, &value)? {
                        Some(same) => repeated |= same,
                        None => return Ok(None),
                    }
                }
                if !repeated {
                    values.push(value);
                }
            }
        }
        // An item adds nothing if there are enough things without it, unless what it
        // says makes it another one.
        if (needed > values.len() || speaks) && self.exact_count(holder, field)?.is_none() {
            return Err(Stop::Unbounded);
        }
        Ok(Some(values))
    }

    // The members that list some of the values. One that has all of them and says
    // nothing is the collection under another name (SysML 7.6.3), so its own members
    // stand for it, unless there is no other member.
    fn listed_parts(&mut self, places: &[Place]) -> Answer<Option<Vec<Place>>> {
        let Some(subsets) = self.subsets(places)? else {
            return Ok(None);
        };
        let (holder, field) = places[0];
        let count = self.exact_count(holder, field)?.filter(|&count| count > 1);
        if count.is_none() || subsets.len() < 2 {
            return Ok(Some(subsets));
        }
        let mut parts = subsets.clone();
        let mut at = 0;
        while let Some(&(holder, member)) = parts.get(at) {
            self.budget.spend(1)?;
            let value = self.batch.parameter_binding(member);
            if value.map_err(binding_error)?.is_some()
                || self.declares(member)?
                || self.exact_count(holder, member)? != count
            {
                at += 1;
                continue;
            }
            let Some(inside) = self.subsets(&[(holder, member)])? else {
                return Ok(None);
            };
            parts.splice(at..=at, inside);
        }
        Ok(Some(if parts.is_empty() { subsets } else { parts }))
    }

    /// The members that subset the feature at one of these places, without
    /// those that subset another one of them. None if that is not clear.
    pub(super) fn subsets(&mut self, places: &[Place]) -> Answer<Option<Vec<Place>>> {
        let b = self.batch;
        let mut subsets: Vec<Place> = Vec::new();
        // What a step has under another name is a member as well.
        let mut named = places.to_vec();
        for &(holder, field) in places {
            if self.is_step(holder)? {
                let names = self.other_names(holder)?;
                named.extend(names.iter().map(|&name| (name, field)));
            }
        }
        for (holder, field) in named {
            let users: std::collections::HashSet<_> = self.users_of(field)?.into_iter().collect();
            let library = b.in_language_library(field)?;
            if users.is_empty() && !library {
                continue;
            }
            let members = match self.objects[holder].feature {
                Some(owner) => self.features(owner)?.to_vec(),
                None => self.package_members(field)?,
            };
            let mut apart = HandleSet::default();
            for member in members {
                self.budget.spend(1)?;
                // A package also has members that are not features.
                if !b.kind(member)?.is_a(Kind::Feature)
                    || member == field
                    || b.is_variant(member)?
                    || !users.contains(&(member, true))
                        && !(library && b.specializes_apart(member, field, &mut apart)?)
                    || subsets
                        .iter()
                        .any(|&(h, m)| m == member && self.same_object(h, holder))
                {
                    continue;
                }
                if places.contains(&(holder, member)) {
                    // A reference to one member does not make the other
                    // members of an unbounded collection that same thing.
                    let count = self.exact_count(holder, field)?;
                    if (count.is_none()
                        || count == Some(1) && !self.is_at_most_one((holder, field))?)
                        && !b.redefines_role(member, field).map_err(binding_error)?
                    {
                        return Ok(None);
                    }
                    continue;
                }
                subsets.push((holder, member));
            }
        }
        let listed: HandleSet = subsets.iter().map(|&(_, member)| member).collect();
        let mut outer = Vec::new();
        for (holder, member) in subsets {
            // The values of a feature include those of what subsets it.
            let mut included = false;
            let generals = closure(member, |h| b.session.inheritance_generals(h))?;
            self.budget.spend(generals.len())?;
            for general in generals.into_iter().skip(1).filter(|h| listed.contains(h)) {
                if b.specializes(general, member)? {
                    return Ok(None);
                }
                included = true;
            }
            if !included {
                outer.push((holder, member));
            }
        }
        Ok(Some(outer))
    }

    /// An item of a collection, such as wheels#(1), under the name of a feature that
    /// says more about it. What else is said about the item can hold here as well.
    pub(super) fn named_item(&mut self, place: Place, values: Values) -> Answer<Values> {
        let b = self.batch;
        let [Value::Object(real)] = values[..] else {
            return Ok(values);
        };
        let edge = b.parameter_binding(place.1).map_err(binding_error)?;
        let (Some(edge), Some(of)) = (edge, self.objects[real].feature) else {
            return Ok(values);
        };
        let value = b.value_of(edge)?;
        if b.kind(value)? != Kind::IndexExpression || !self.declares(place.1)? {
            return Ok(values);
        }
        let path = match b.immediate_arguments(value)?.first() {
            Some(&source) => b.named_path(source)?.links,
            None => Vec::new(),
        };
        // Which name of a bound collection leads here depends on where one starts.
        let (holder, own) = (self.objects[real].owner, self.roles(of)?);
        if !path.last().is_some_and(|h| own.0.contains(h))
            || self.nested(|e| e.equated(holder, of))?.places.len() > 1
        {
            return Ok(values);
        }
        let name = self.named_as(place, real)?;
        self.objects[name].vague |= name != real;
        Ok(vec![Value::Object(name)])
    }

    /// Whether only this name of an item has the feature, so nothing else says
    /// something about it.
    pub(super) fn is_new_here(&mut self, (holder, field): Place) -> Answer<bool> {
        Ok(self.objects[holder].same.is_some()
            && self.batch.owning_type(field)? == self.objects[holder].feature
            && self.roles(field)?.0.len() < 2)
    }

    // The position of a member that is only an item of the collection itself,
    // such as wheels#(1). Any other member that leads back here can be a thing of its
    // own. A position that is not written as a number can be any.
    pub(super) fn item_position(
        &mut self,
        member: Handle,
        collection: Handle,
    ) -> Answer<Option<usize>> {
        let b = self.batch;
        let Some(edge) = b.parameter_binding(member).map_err(binding_error)? else {
            return Ok(None);
        };
        let value = b.value_of(edge)?;
        if b.kind(value)? != Kind::IndexExpression {
            return Ok(None);
        }
        let arguments = b.immediate_arguments(value)?;
        let &[source, position] = arguments.as_slice() else {
            return Ok(None);
        };
        let path = b.named_path(source)?;
        if !matches!(path.links.as_slice(), [link] if self.roles(collection)?.0.contains(link)) {
            return Ok(None);
        }
        // What it subsets besides the collection can be a thing of its own.
        let ties = b.ties()?;
        let own = Rc::clone(&self.roles(collection)?);
        for role in &self.roles(member)?.0 {
            for &(tie, end) in ties.ends.get(role).into_iter().flatten() {
                let tie = &ties.ties[tie];
                let general = tie.ends.last().map(|path| path.links.as_slice());
                if tie.subsetting
                    && end == 0
                    && !matches!(general, Some([link]) if own.0.contains(link))
                {
                    return Ok(None);
                }
            }
        }
        let written = match b.kind(position)? {
            Kind::LiteralInteger => b.scalar_text(position, Field::Value),
            _ => None,
        };
        let position = written
            .and_then(|text| text.parse().ok())
            .filter(|&n| n > 0);
        Ok(Some(position.unwrap_or(usize::MAX)))
    }

    // The features of all packages that can subset a feature of a package.
    fn package_members(&mut self, field: Handle) -> Answer<Vec<Handle>> {
        let b = self.batch;
        let mut members = match b.structural_owner(field) {
            Some(owner) => self.features(owner)?.to_vec(),
            None => Vec::new(),
        };
        let ties = b.ties()?;
        for &(tie, end) in ties.ends.get(&field).into_iter().flatten() {
            let tie = &ties.ties[tie];
            if tie.subsetting && end == 1 && tie.ends[1].links.len() == 1 {
                let member = tie.ends[0].links[0];
                if b.owning_type(member)?.is_none() && !members.contains(&member) {
                    members.push(member);
                }
            }
        }
        Ok(members)
    }

    /// Whether the collections that have the holder of a place as a member say
    /// nothing else about it. KerML 7.3.4.4: the values of a subsetting feature
    /// are values of the subsetted one, which this instance can redefine. A
    /// default gives way to every value that is stated there.
    pub(super) fn agrees_with_collections(
        &mut self,
        places: &[Place],
        values: &Values,
        default: bool,
    ) -> Answer<bool> {
        // A supplied value stands in place of statements that contradict each other.
        let stated = |&(_, field): &Place| self.batch.parameter_binding(field).ok().flatten();
        let read: Vec<_> = places.iter().filter_map(stated).collect();
        for &(object, field) in places {
            for other in self.said_of(object, field, &read)? {
                // Its own generals have been read with the feature.
                if self.batch.specializes(field, other)? {
                    continue;
                }
                let edge = self.batch.parameter_binding(other).map_err(binding_error)?;
                let Some(edge) = edge.filter(|edge| !read.contains(edge)) else {
                    continue;
                };
                if self.batch.flag(edge, Field::IsDefault) {
                    if default {
                        return Ok(false);
                    }
                    continue;
                }
                let stated = self.batch.value_of(edge)?;
                // It is read with the features of this member.
                let stated = match self.nested(|e| e.eval(stated, object)) {
                    Ok(stated) if !stated.iter().any(|v| matches!(v, Value::Unknown(_))) => stated,
                    Err(stop @ Stop::Error(Error::Limit)) => return Err(stop),
                    // Nobody knows whether it agrees. A fixed value stands.
                    stated => {
                        self.cuts += usize::from(matches!(stated, Err(Stop::Unbounded)));
                        if default {
                            return Ok(false);
                        }
                        continue;
                    }
                };
                if !self.agree(values, &stated)? {
                    self.contradicts(field, other);
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    // What the collections with this instance, or with one around it, have for
    // the feature. Nothing if the values that are read are the only ones.
    fn said_of(
        &mut self,
        mut object: Instance,
        field: Handle,
        read: &[Handle],
    ) -> Answer<Vec<Handle>> {
        let ties = self.batch.ties()?;
        let mut said = Vec::new();
        let mut path = vec![field];
        let roles = self.roles(field)?;
        let mut edges = roles.0.iter().filter_map(|h| ties.values.get(h)).flatten();
        if edges.all(|edge| read.contains(edge)) {
            return Ok(said);
        }
        while let Some(feature) = self.objects[object].feature {
            // A call performs the function itself, which is no feature.
            if !self.batch.kind(feature)?.is_a(Kind::Feature) {
                break;
            }
            let collections = self.collections_of(object)?;
            for collection in collections {
                said.extend(self.same_inside(collection, &path)?);
            }
            path.push(feature);
            object = self.objects[object].owner;
        }
        Ok(said)
    }

    /// The members that surely exist and how many each has, also inside of members that
    /// can be missing: what is a value of those is one of the collection too.
    pub(super) fn members_inside(&mut self, place: Place) -> Answer<Vec<(Place, u128)>> {
        let mut places = vec![place];
        let mut seen = std::collections::HashSet::new();
        let mut found = Vec::new();
        while !places.is_empty() {
            let mut next = Vec::new();
            for member in self.subsets(&places)?.unwrap_or_default() {
                if seen.insert(member) {
                    next.push(member);
                    if let Some((count @ 1.., _)) = self.bounds(member.0, member.1)? {
                        found.push((member, count));
                    }
                }
            }
            places = next;
        }
        Ok(found)
    }

    // Features that have this instance among their values: the one that it is
    // read from, those that this one subsets, and all that are equal to them.
    fn collections_of(&mut self, object: Instance) -> Answer<Vec<Handle>> {
        // A constructed instance is only in the features that name it.
        let names = match self.objects[object].constructed {
            true => self.objects[object].named.clone(),
            false => vec![object],
        };
        let mut todo: Vec<Place> = Vec::new();
        for name in names {
            if let Some(feature) = self.objects[name].feature {
                todo.push((self.objects[name].owner, feature));
            }
        }
        let all = self.containing(todo)?;
        Ok(all.into_iter().map(|(_, field)| field).collect())
    }

    /// These places, those that they subset, and all that are equal to them.
    pub(super) fn containing(&mut self, mut todo: Vec<Place>) -> Answer<Vec<Place>> {
        let ties = self.batch.ties()?;
        let mut next = 0;
        while let Some(&(holder, from)) = todo.get(next) {
            next += 1;
            let mut found = self.nested(|e| e.equated(holder, from))?.places.clone();
            for &role in &self.roles(from)?.0 {
                for &(tie, end) in ties.ends.get(&role).into_iter().flatten() {
                    let tie = &ties.ties[tie];
                    if tie.subsetting && end == 0 {
                        self.budget.spend(1)?;
                        let general = &tie.ends[tie.ends.len() - 1].links;
                        found.extend(self.place(general, holder)?);
                    }
                }
            }
            for (holder, field) in found {
                let known = |p: &Place| p.1 == field && self.same_object(p.0, holder);
                if !todo.iter().any(known) {
                    todo.push((holder, field));
                }
            }
        }
        Ok(todo)
    }

    // Whether two features have the same member. Things are different unless
    // the model identifies them. Equal data is one value of a feature with
    // unique values, but the model can also mean two, so nothing is concluded.
    fn is_same_member(&mut self, field: Handle, a: &Value, b: &Value) -> Answer<Option<bool>> {
        if let (Value::Object(x), Value::Object(y)) = (a, b) {
            if self.same_object(*x, *y) {
                return Ok(Some(true));
            }
            let thing = |object: Instance| {
                let feature = self.objects[object].feature.ok_or(Stop::Unsupported)?;
                self.is_thing(feature)
            };
            if thing(*x)? && thing(*y)? {
                return Ok(if self.shares_life(*x, *y)? {
                    None
                } else {
                    Some(false)
                });
            }
            // Two steps are different too, unless one can be a name of the other.
            if let (true, Some(one), Some(other)) = (
                self.is_step(*x)? && self.is_step(*y)?,
                self.objects[*x].feature,
                self.objects[*y].feature,
            ) {
                let named = self.names(*x)?.contains(&other) || self.names(*y)?.contains(&one);
                return Ok(if named { None } else { Some(false) });
            }
        }
        // Uniqueness is the default.
        if !self.batch.is_unique(field) {
            return Ok(Some(false));
        }
        let equal = self.sequences_equal(std::slice::from_ref(a), std::slice::from_ref(b))?;
        Ok(equal.filter(|equal| !equal))
    }

    pub(super) fn declares(&self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        for &edge in b.children(feature)? {
            let kind = b.kind(edge)?;
            if (kind.is_a(Kind::FeatureMembership) || kind.is_a(Kind::FeatureTyping))
                && !b.is_implied(edge)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
