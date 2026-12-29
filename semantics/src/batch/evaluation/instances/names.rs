//! The other features that can have an instance as their value. They are an
//! overestimate: what one of them says can be about the instance, but need not.
use super::checks::least;
use super::equations::Place;
use super::ties::{Tie, Ties};
use super::*;
use crate::batch::operations::closure;
use crate::handles::HandleSet;
use std::collections::{hash_map::Entry, HashSet};

/// A feature that can have an instance as its value, and the way to it.
#[derive(Clone)]
struct Name {
    feature: Handle,
    /// It is a feature of the same holder.
    local: bool,
    /// It can have other values besides this instance.
    shared: bool,
    /// The computed values on the way.
    by: Vec<usize>,
    /// It is a parameter of the function in this call.
    call: Option<Handle>,
    /// It is a feature of this usage, which refers to an action.
    usage: Option<Handle>,
}

impl Name {
    fn at(&self, feature: Handle) -> Self {
        Self {
            feature,
            ..self.clone()
        }
    }

    fn leads_as_far(&self, other: &Self) -> bool {
        self.feature == other.feature
            && self.local == other.local
            && self.call == other.call
            && (self.usage.is_none() || self.usage == other.usage)
            && self.shared <= other.shared
            && self.by.iter().all(|by| other.by.contains(by))
    }
}

impl Evaluator<'_> {
    // Another name of the holder can have a declaration of its own for the
    // feature: p.inner is also q::inner if p is q.
    pub(super) fn inner_names(&mut self, object: Instance) -> Answer<Vec<Handle>> {
        match self.objects[object].feature {
            Some(feature) => self.named_features(self.objects[object].owner, feature),
            None => Ok(Vec::new()),
        }
    }

    pub(super) fn named_features(
        &mut self,
        holder: Instance,
        feature: Handle,
    ) -> Answer<Vec<Handle>> {
        let mut found = Vec::new();
        for &name in self.names(holder)?.iter() {
            for &inner in self.same_features(name, feature)?.iter() {
                if !self.batch.specializes(feature, inner)? && !found.contains(&inner) {
                    found.push(inner);
                }
            }
        }
        Ok(found)
    }

    pub(super) fn general_roles(&mut self, feature: Handle) -> Answer<Vec<Handle>> {
        Ok(if self.batch.kind(feature)?.is_a(Kind::Feature) {
            self.roles(feature)?.0.clone()
        } else {
            Vec::new()
        })
    }

    // Other features that can have this instance as their value.
    pub(super) fn names(&mut self, object: Instance) -> Answer<Rc<[Handle]>> {
        let Some(real) = self.objects[object].same else {
            return self.reached_names(object);
        };
        if let Some(known) = self.shared_names.get(&(object, real)) {
            return Ok(Rc::clone(known));
        }
        let own = self.reached_names(object)?;
        // Another name of a thing, such as an end that is a.port. Followed from here
        // that would be the port of any instance, so what neither the thing has as a
        // name nor its holder as a feature is about another one.
        let known = self.names(real)?;
        let source = &self.objects[real];
        let (holder, thing) = (source.owner, source.feature);
        let mut names = Vec::new();
        for &name in own.iter() {
            if known.contains(&name) || Some(name) == thing || self.holds(holder, name)? {
                names.push(name);
            }
        }
        let names: Rc<[Handle]> = names.into();
        self.shared_names.insert((object, real), Rc::clone(&names));
        Ok(names)
    }

    fn reached_names(&mut self, object: Instance) -> Answer<Rc<[Handle]>> {
        let Some(feature) = self.objects[object].feature else {
            return Ok(Vec::new().into());
        };
        let holder = self.objects[object].owner;
        let apart = Rc::clone(&self.objects[object].apart);
        let item = self.objects[object].item.is_some();
        let place = (holder, feature, Rc::clone(&apart), item);
        if let Some(known) = self.names.get(&place) {
            return Ok(Rc::clone(known));
        }
        let b = self.batch;
        let ties = self.batch.ties()?;
        let mut kin = HashMap::new();
        let mut found: Vec<Name> = Vec::new();
        let mut usage = None;
        let mut around = object;
        while let Some(h) = self.objects[around].feature.filter(|_| usage.is_none()) {
            usage = ties.performed.contains_key(&h).then_some(h);
            around = self.objects[around].owner;
        }
        let mut todo = vec![Name {
            feature,
            local: true,
            shared: false,
            by: Vec::new(),
            call: None,
            usage,
        }];
        let inner = self.inner_names(object)?;
        for &h in &inner {
            let name = Name {
                local: false,
                shared: self.is_repeated(h)?,
                ..todo[0].at(h)
            };
            found.push(name.clone());
            todo.push(name);
        }
        let general = self.general_roles(feature)?;
        while let Some(from) = todo.pop() {
            let h = from.feature;
            let mut next = Vec::new();
            // Another name can have its value in a type that redefines it. A
            // call performs the function itself.
            let usage = match from.usage {
                None => self.usage_around(h)?,
                usage => usage,
            };
            let repeated = from.shared && self.is_repeated(h)?;
            let descends = h != feature && from.call.is_none();
            if descends {
                let redefined = ties.redefined.get(&h).into_iter().flatten();
                next.extend(redefined.map(|&feature| from.at(feature)));
            }
            // The other usages of an individual have the same life, or a part of it.
            next.extend(ties.usages_of_life(h).map(|usage| Name {
                local: false,
                ..from.at(usage)
            }));
            let mut own = None;
            let mut roles = None;
            if b.kind(h)?.is_a(Kind::Feature) {
                own = b.parameter_binding(h).map_err(binding_error)?;
                roles = Some(self.roles(h)?);
            }
            let single = !from.shared || !repeated && self.has_room_for_one(ties, h)?;
            let (sharing, full) = if single {
                (Vec::new(), false)
            } else {
                self.sharing((holder, feature), h, from.local)?
            };
            let types = if ties.operands {
                b.complete_types(h)?
            } else {
                Vec::new()
            };
            for &role in roles.iter().flat_map(|roles| &roles.0).chain(&types) {
                self.budget.spend(1)?;
                // What is said about the feature itself is followed from there.
                if inner.contains(&h) && general.contains(&role) {
                    continue;
                }
                // Two features of one type can redefine the same one.
                if descends && role != h {
                    for &other in ties.redefined.get(&role).into_iter().flatten() {
                        // What it redefines leads on to the same feature of all
                        // other usages of the type.
                        let general = roles.as_ref().is_some_and(|r| r.0.contains(&other));
                        if general && !self.has_named_owner(ties, h)? {
                            continue;
                        }
                        if self.belong_together(h, other, &mut kin)? {
                            next.push(from.at(other));
                        }
                    }
                }
                for &(index, end) in ties.ends.get(&role).into_iter().flatten() {
                    let tie = &ties.ties[index];
                    // The operands of one expression are different instances,
                    // and so are the parameters of two calls.
                    if tie.ends[end].prefix
                        || from.by.contains(&index)
                        || tie.argument && end == 0 && from.call != Some(tie.scope)
                    {
                        continue;
                    }
                    // A default that this feature replaces names nothing here.
                    let replaced = tie.default
                        && end == 0
                        && (from.call.is_some_and(|call| ties.supplies(call, h))
                            || own.is_some_and(|edge| edge != tie.site)
                                && b.redefines_role(h, role).map_err(binding_error)?);
                    // Features that only share a collection are different
                    // instances, if it has room for both.
                    let shares = tie.subsetting && end == 1 && !single;
                    // So are the items at two places of it. The place of this item says
                    // no more about it, and nor does one in another instance.
                    let own = &tie.ends[0].links[0];
                    let bare = end > 0 && tie.ends[end].links.len() == 1;
                    let mine = item
                        && tie.value
                        && (general.contains(own) || bare && !self.holds(holder, *own)?);
                    let outer = if tie.value {
                        end > 0
                    } else {
                        tie.subsetting && end == 1
                    };
                    let other = mine || outer && apart.contains(own);
                    if replaced || other || shares && !sharing.contains(&tie.ends[0].links[0]) {
                        continue;
                    }
                    let said = self.usage_of(tie, end)?;
                    // The path can lead to this feature of another holder.
                    let path = b.kind(role)?.is_a(Kind::Feature);
                    if h == feature && path && !self.concerns(tie, end, (holder, feature))?
                        || self.are_separate(usage, said)?
                    {
                        continue;
                    }
                    let mut name = from.clone();
                    // The other names of a feature outside can have any holder.
                    name.local &= tie.local && (end == 0 || self.holds_member(holder, role)?);
                    name.shared |=
                        tie.subsetting && end == 0 && (!tie.reference || self.is_repeated(role)?);
                    // Any value of this member can be the one.
                    name.shared &= !(shares && full);
                    if tie.argument {
                        name.call = (end > 0).then_some(tie.scope);
                    }
                    if tie.value && end > 0 && !(tie.equates || tie.default && tie.local) {
                        name.by.push(index);
                    }
                    for (index, path) in tie.ends.iter().enumerate() {
                        let other = if tie.value && end > 0 {
                            index == 0
                        } else {
                            index != end
                        };
                        if let Some(&last) = path.links.last().filter(|_| other && !path.prefix) {
                            next.push(Name {
                                usage: self.usage_of(tie, index)?,
                                ..name.at(last)
                            });
                        }
                    }
                }
            }
            for name in next {
                if name.feature != feature
                    && !found.iter().any(|known| known.leads_as_far(&name))
                    && (!name.local || self.holds(holder, name.feature)?)
                {
                    found.push(name.clone());
                    todo.push(name);
                }
            }
        }
        let mut names: Vec<Handle> = found.into_iter().map(|name| name.feature).collect();
        names.sort_unstable_by_key(|h| h.slot());
        names.dedup();
        let found: Rc<[Handle]> = names.into();
        self.names.insert(place, Rc::clone(&found));
        Ok(found)
    }

    /// Whether the default of this place reads a feature of an instance around a
    /// name of something outside, while another instance of the type that declares
    /// the name has it too: then one thing has two defaults that can differ.
    pub(super) fn is_read_elsewhere(&mut self, place: Place) -> Answer<bool> {
        let b = self.batch;
        let ties = b.ties()?;
        let mut read = Vec::new();
        // What the default reads can have a default itself.
        let mut features = vec![place.1];
        let mut next = 0;
        while let Some(&feature) = features.get(next) {
            next += 1;
            self.budget.spend(1)?;
            let edge = b.parameter_binding(feature).map_err(binding_error)?;
            let Some(value) = edge.and_then(|edge| b.session.store.get(edge).ok()?.target) else {
                continue;
            };
            for part in b.of_kind_in(value, Kind::FeatureReferenceExpression)? {
                if let Some(&first) = b.named_path(part)?.links.first() {
                    read.extend(b.owning_type(first)?);
                    if !features.contains(&first) {
                        features.push(first);
                    }
                }
            }
        }
        let mut object = place.0;
        let mut reads = false;
        let mut outside = Vec::new();
        while let Some(name) = self.objects[object].feature.filter(|_| !read.is_empty()) {
            object = self.objects[object].owner;
            let Some(around) = self.objects[object].feature else {
                break;
            };
            for &owner in &read {
                reads |= b.specializes(around, owner)? && !b.specializes(name, owner)?;
            }
            let roles = self.general_roles(name)?;
            for role in &roles {
                for &(tie, end) in ties.ends.get(role).into_iter().flatten() {
                    let tie = &ties.ties[tie];
                    let general = tie.ends.get(1).filter(|_| end == 0 && tie.subsetting);
                    let Some([first, .., last] | [first @ last]) = general.map(|p| &p.links[..])
                    else {
                        continue;
                    };
                    // KerML 7.3.4.2. Composite features of two instances have
                    // different values, if there is room for them.
                    if !b.flag(name, Field::IsComposite)
                        || matches!(self.bounds(PACKAGE, *last)?, Some((_, Some(0 | 1))))
                    {
                        outside.push(*first);
                    }
                }
            }
            // What this instance has itself is another one in another instance.
            let mut kept = Vec::new();
            for first in outside {
                if !self.holds_member(object, first)? {
                    kept.push(first);
                }
            }
            outside = kept;
            if !reads || outside.is_empty() {
                continue;
            }
            for role in roles {
                let declared = b.owning_type(role)?;
                if let Some(declared) = declared {
                    if self.has_other_user(declared, around)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    // Whether something can name the instance that has this feature, or is
    // declared again for it. Otherwise the feature is not that of another usage.
    fn has_named_owner(&mut self, ties: &Ties, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        let Some(owner) = b.owning_type(feature)? else {
            return Ok(true);
        };
        if !b.kind(owner)?.is_a(Kind::Feature) || ties.lives.contains_key(&owner) {
            return Ok(true);
        }
        let (roles, all) = &*self.roles(owner)?;
        Ok(!*all
            || roles.iter().any(|role| {
                let mut again = ties.redefined.get(role).into_iter().flatten();
                ties.ends.contains_key(role) || again.any(|&h| h != owner)
            }))
    }

    // Whether one instance can have both features. The same few owners are asked
    // about many others, so `kin` keeps their generals and what does not lead to them.
    fn belong_together(
        &self,
        one: Handle,
        other: Handle,
        kin: &mut HashMap<Handle, (Vec<Handle>, HandleSet)>,
    ) -> Answer<bool> {
        let b = self.batch;
        let (Some(one), Some(other)) = (b.owning_type(one)?, b.owning_type(other)?) else {
            return Ok(false);
        };
        let (generals, apart) = match kin.entry(one) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                let generals = closure(one, |h| b.session.inheritance_generals(h))?;
                new.insert((generals, HandleSet::default()))
            }
        };
        Ok(generals.contains(&other) || b.specializes_apart(other, one, apart)?)
    }

    // The features that subset the general and can share a value with this one:
    // the general has no room for the least numbers of both, or for those of all of
    // them (KerML 8.4.4.12.1). Nobody knows which of those are the same, and then
    // the second answer is true: a member of a member can be this one too.
    fn sharing(
        &mut self,
        (holder, one): Place,
        general: Handle,
        local: bool,
    ) -> Answer<(Vec<Handle>, bool)> {
        let b = self.batch;
        if !b.kind(general)?.is_a(Kind::Feature) {
            return Ok((Vec::new(), false));
        }
        let Some((_, Some(room))) = self.bounds(PACKAGE, general)? else {
            return Ok((Vec::new(), false));
        };
        let own_least = least(self.bounds(holder, one)?);
        let own = closure(one, |h| b.session.inheritance_generals(h))?;
        let members = self.members_of(holder, general, local)?;
        let mut total = self.least_together(holder, general, local, &mut Vec::new())?;
        let mut others = Vec::new();
        for &name in &members {
            if !own.contains(&self.whole(name)?) {
                others.push((name, least(self.bounds(PACKAGE, name)?)));
            }
        }
        if others.len() == members.len() {
            total = total.saturating_add(own_least);
        }
        let full = total > room;
        others.retain(|&(_, least)| full || own_least.saturating_add(least) > room);
        Ok((others.into_iter().map(|(name, _)| name).collect(), full))
    }

    // A variation has the value of one variant.
    fn whole(&self, name: Handle) -> Answer<Handle> {
        Ok(match self.batch.structural_owner(name) {
            Some(variation) if self.batch.is_variant(name)? => variation,
            _ => name,
        })
    }

    // The features that subset this one. As long as the way is `local`, only what
    // the holder has counts.
    fn members_of(
        &mut self,
        holder: Instance,
        general: Handle,
        local: bool,
    ) -> Answer<Vec<Handle>> {
        let ties = self.batch.ties()?;
        let mut members = Vec::new();
        for &role in &self.roles(general)?.0 {
            let local = local && self.holds_member(holder, role)?;
            for &(tie, end) in ties.ends.get(&role).into_iter().flatten() {
                let tie = &ties.ties[tie];
                let name = tie.ends[0].links[0];
                self.budget.spend(1)?;
                if tie.subsetting
                    && end == 1
                    && (!local || !tie.local || self.is_name_in(holder, name, tie)?)
                {
                    members.push(name);
                }
            }
        }
        Ok(members)
    }

    // How many values the members of a feature have at least, if no two of them share
    // one. A member that has all of the values takes no room from the others, but its
    // own members do.
    fn least_together(
        &mut self,
        holder: Instance,
        general: Handle,
        local: bool,
        seen: &mut Vec<Handle>,
    ) -> Answer<u128> {
        let b = self.batch;
        let room = self.bounds(PACKAGE, general)?.and_then(|bounds| bounds.1);
        let members = self.members_of(holder, general, local)?;
        let mut total = 0u128;
        for &name in &members {
            let mut generals = closure(name, |h| b.session.inheritance_generals(h))?.into_iter();
            // What names another one is counted with that.
            let whole = self.whole(name)?;
            if seen.contains(&whole) || generals.any(|h| h != name && members.contains(&h)) {
                continue;
            }
            seen.push(whole);
            let own = least(self.bounds(PACKAGE, name)?);
            let inside = self.nested(|e| e.least_together(holder, name, local, seen))?;
            let fills = room.is_some_and(|room| own >= room);
            total = total.saturating_add(if fills { inside } else { inside.max(own) });
        }
        Ok(total)
    }

    // Whether what the name subsets can be the feature of this holder: a part
    // that has a collection of the same kind means its own.
    fn is_name_in(&mut self, holder: Instance, name: Handle, tie: &Tie) -> Answer<bool> {
        let b = self.batch;
        let mut scope = b.structural_owner(name);
        if b.is_variant(name)? {
            // SysML 8.3.6.4. A variant is a feature of what has its variation.
            scope = scope.and_then(|variation| b.structural_owner(variation));
        }
        while let Some(h) = scope {
            if b.kind(h)?.is_a(Kind::Type) && self.member_role(h, tie.ends[1].links[0])?.is_some() {
                return Ok(self.objects[holder].feature.is_none() || self.can_be(holder, h)?);
            }
            scope = b.structural_owner(h);
        }
        self.holds(holder, name)
    }

    // Whether a feature, or one that redefines it, can have at most one value.
    fn has_room_for_one(&mut self, ties: &Ties, feature: Handle) -> Answer<bool> {
        let mut todo = vec![feature];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            self.budget.spend(1)?;
            // SysML 7.6.3 has no default multiplicity for a feature of a package.
            // A step without a number can be the only one that it names.
            let mut bounds = self.declared_bounds(PACKAGE, h)?;
            let step = self.batch.kind(h)?.is_a(Kind::Step);
            if bounds.is_none() && !step && self.batch.owning_type(h)?.is_none() {
                bounds = self.bounds(PACKAGE, h)?;
            }
            if !matches!(bounds, Some((_, None | Some(2..)))) {
                return Ok(true);
            }
            todo.extend(ties.redefined.get(&h).into_iter().flatten());
        }
        Ok(false)
    }

    // Whether the holder can be of the type that declares this feature, or of
    // a type around that. A feature of a package belongs to no type.
    fn holds(&mut self, holder: Instance, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        if self.objects[holder].feature.is_none() || b.owning_type(feature)?.is_none() {
            return Ok(true);
        }
        let mut scope = b.structural_owner(feature);
        while let Some(h) = scope {
            if b.kind(h)?.is_a(Kind::Type) && self.can_be(holder, h)? {
                return Ok(true);
            }
            scope = b.structural_owner(h);
        }
        Ok(false)
    }
}
