//! Whether something besides the equations of the enclosing instances can
//! give a feature a value. A default applies only if nothing can.
//!
//! A tie is ignored only if it is about another instance, or if no value can
//! come through it. A general that is not known can also give a value. In doubt
//! the default does not count.
use super::super::operators;
use super::checks::least;
use super::equations::Place;
use super::ties::{known, Path, Tie, Ties};
use super::*;
use crate::batch::operations::closure;
use crate::handles::HandleSet;

/// A feature at one place, or at any.
type Spot = (Handle, Option<Place>);

/// What was seen on the way from a feature. Without a place, a feature stands
/// for that of any instance.
struct Seen {
    features: Vec<(Handle, Option<Place>)>,
    /// For each of these, the first one that has the same value.
    equal: Vec<usize>,
    /// The feature values over which a feature was reached.
    values: Vec<(Handle, Option<Place>)>,
    /// The ties that were followed, each with the features at its two ends.
    crossed: Vec<(Handle, [Spot; 2])>,
    /// The features from the start to the one that is looked at now, each with
    /// whether it was reached within one instance.
    path: Vec<((Handle, Option<Place>), bool)>,
}

impl Evaluator<'_> {
    /// Whether a value from elsewhere can apply to one of these places, which
    /// are known to have the same value. `known` are the sites that say so for
    /// this place.
    pub(super) fn reached(
        &mut self,
        place: Place,
        known: &[Handle],
        places: &[Place],
        things: &mut Vec<Place>,
    ) -> Answer<bool> {
        let b = self.batch;
        let ties = b.ties()?;
        if self.is_thing(place.1)? {
            things.push(place);
        }
        let (roles, all) = &*self.roles(place.1)?;
        if !*all {
            return Ok(true);
        }
        let others = self.declared_elsewhere(place.1, Some(place))?;
        for role in roles.iter().chain(others.iter()) {
            if !ties.assigned.is_empty() {
                for &action in ties.assigned.get(b.name(*role)?).into_iter().flatten() {
                    if self.is_named_around(place, action)? {
                        return Ok(true);
                    }
                }
            }
            for &(tie, end) in ties.ends.get(role).into_iter().flatten() {
                self.budget.spend(1)?;
                let tie = &ties.ties[tie];
                if tie.argument || tie.default || (tie.value && end == 0) {
                    continue;
                }
                // Another instance of the scope has a tie of its own.
                if known.contains(&tie.site) && self.is_inside(tie, place)? {
                    continue;
                }
                if !self.concerns(tie, end, place)? {
                    continue;
                }
                let mut seen = Seen {
                    features: places.iter().map(|&p| (p.1, Some(p))).collect(),
                    equal: vec![0; places.len()],
                    values: Vec::new(),
                    crossed: Vec::new(),
                    path: Vec::new(),
                };
                if self.informs(ties, tie, end, (place.1, Some(place)), &mut seen)? {
                    return Ok(true);
                }
                for (feature, place) in seen.features {
                    if self.is_thing(feature)? {
                        let home = b.owning_type(feature)?;
                        things.push(match place {
                            Some(place) => place,
                            None => (self.context(home)?, feature),
                        });
                    }
                }
            }
        }
        let mut object = place.0;
        while self.objects[object].feature.is_some() {
            if self.replaced(ties, object)? {
                return Ok(true);
            }
            object = self.objects[object].owner;
        }
        self.renamed(place, places)
    }

    // Whether the place belongs to an instance of what declares the tie.
    fn is_inside(&self, tie: &Tie, place: Place) -> Answer<bool> {
        let b = self.batch;
        let Some(scope) = tie.holder(b) else {
            return Ok(true);
        };
        if !b.kind(scope)?.is_a(Kind::Type) {
            return Ok(true);
        }
        let mut object = place.0;
        while let Some(feature) = self.objects[object].feature {
            if b.specializes(feature, scope)? {
                return Ok(true);
            }
            object = self.objects[object].owner;
        }
        Ok(false)
    }

    // Whether something around the action can be, or can have a name for, one
    // of the instances that hold this place.
    fn is_named_around(&mut self, place: Place, action: Handle) -> Answer<bool> {
        let b = self.batch;
        let mut object = place.0;
        while let Some(feature) = self.objects[object].feature {
            let mut names = vec![feature];
            names.extend(self.names(object)?.iter());
            for name in names {
                let owner = b.owning_type(name)?;
                let mut scope = b.structural_owner(action);
                while let Some(h) = scope {
                    if b.kind(h)?.is_a(Kind::Type) && (b.specializes(name, h)? || owner == Some(h))
                    {
                        return Ok(true);
                    }
                    scope = b.structural_owner(h);
                }
            }
            object = self.objects[object].owner;
        }
        Ok(false)
    }

    // Whether this instance can get other values for its features as a whole:
    // from a general that is not known or from a tie with one end.
    fn replaced(&mut self, ties: &Ties, object: Instance) -> Answer<bool> {
        let b = self.batch;
        let Some(feature) = self.objects[object].feature else {
            return Ok(false);
        };
        let holder = self.objects[object].owner;
        let mut names = vec![feature];
        names.extend(self.names(object)?.iter());
        for name in names {
            if self.has_unknown_general(name)? {
                return Ok(true);
            }
            if !b.kind(name)?.is_a(Kind::Feature) {
                continue;
            }
            // An end or a parameter redefines the one at its position.
            if b.is_end(name)? || b.scalar_text(name, Field::Direction).is_some() {
                if let Some(owner) = b.owning_type(name)? {
                    if self.has_unknown_general(owner)? {
                        return Ok(true);
                    }
                }
            }
            for role in &self.roles(name)?.0 {
                for &(tie, end) in ties.ends.get(role).into_iter().flatten() {
                    let tie = &ties.ties[tie];
                    if tie.ends.len() == 1
                        && !tie.default
                        && !tie.value
                        && (name != feature || self.concerns(tie, end, (holder, feature))?)
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    // The value of a computed feature also says something about its operands
    // once it is known from elsewhere.
    fn informs(
        &mut self,
        ties: &Ties,
        tie: &Tie,
        end: usize,
        from: (Handle, Option<Place>),
        seen: &mut Seen,
    ) -> Answer<bool> {
        let place = from.1;
        let index = if tie.value { 0 } else { 1 - end };
        let Some(other) = tie.ends.get(index) else {
            return Ok(true);
        };
        let Some(&last) = other.links.last() else {
            return Ok(true);
        };
        let place = match place {
            Some(place) => self.across(&tie.ends[end], other, place)?,
            None => None,
        };
        let feature = place.map_or(last, |place| place.1);
        if tie.value {
            seen.values.push((tie.site, place));
        }
        // The instance can have a value for it under another name.
        let named = match place {
            Some(place) => Some(place),
            None if other.named => Some((self.context(self.batch.owning_type(last)?)?, last)),
            None => None,
        };
        if let Some(named) = named {
            if self.nested(|e| e.renamed(named, &[]))? {
                return Ok(true);
            }
        }
        let to = (feature, place);
        let ends = if index == 0 { [to, from] } else { [from, to] };
        // A binding reads the same from both sides, whichever is written first.
        // It ends the default of a subject in every use of it.
        let binding = tie.equates && !tie.value && !tie.subsetting;
        let every = binding && self.is_subject(feature)?;
        let local = tie.ends[end].links.len() == 1 && other.links.len() == 1;
        let mut crossed = seen.crossed.iter();
        if crossed.any(|&(site, known)| {
            let [first, second] = [0, 1].map(|i| self.is_same(known[i], ends[i]));
            let both = first && second;
            site == tie.site && (both || !every && (first || binding && second))
        }) {
            // The way from a computed value has come to another one of its own
            // operands. That is an equation for it, such as x = d + x. Without
            // a place it can also be the value of another instance.
            let mut way = seen.path.iter().rev();
            let mut within = local;
            let circle = way.any(|&(item, near)| {
                let found = self.is_same(item, to) && (place.is_some() || within);
                within &= near;
                found
            });
            return Ok(tie.value && index == 0 && circle);
        }
        seen.crossed.push((tie.site, ends));
        let class = |item| {
            let position = seen.features.iter().position(|&f| self.is_same(f, item));
            position.map(|i| seen.equal[i])
        };
        let equal = if tie.equates && end < 2 {
            class(from)
        } else {
            None
        };
        if let Some(known) = class(to) {
            // A second way to a feature is an equation for its value, unless
            // both ways only say that it is the same one.
            return Ok(equal != Some(known));
        }
        seen.equal.push(equal.unwrap_or(seen.features.len()));
        seen.features.push(to);
        seen.path.push((to, local));
        let answer = self.informed(ties, feature, place, seen);
        seen.path.pop();
        answer
    }

    fn is_same(&self, a: (Handle, Option<Place>), b: (Handle, Option<Place>)) -> bool {
        a.0 == b.0
            && match (a.1, b.1) {
                (Some(a), Some(b)) => a.1 == b.1 && self.same_object(a.0, b.0),
                (a, b) => a.is_none() && b.is_none(),
            }
    }

    fn contains(&self, seen: &[Spot], item: Handle, place: Option<Place>) -> bool {
        seen.iter().any(|&known| self.is_same(known, (item, place)))
    }

    // Where the other path of a tie leads if this one leads to the place.
    // None if that is not known. Then any instance can be meant.
    fn across(&mut self, path: &Path, other: &Path, place: Place) -> Answer<Option<Place>> {
        let b = self.batch;
        if !path.named || !other.named {
            return Ok(None);
        }
        let mut root = place.0;
        for &link in path.links.iter().rev().skip(1) {
            // The path can name the instance in another way than this place.
            let mut found = None;
            for object in [Some(root), self.objects[root].same].into_iter().flatten() {
                let Some(feature) = self.objects[object].feature else {
                    return Ok(None);
                };
                if b.redefines_role(feature, link).map_err(binding_error)? {
                    found = Some(self.objects[object].owner);
                    break;
                }
            }
            let Some(owner) = found else {
                return Ok(None);
            };
            root = owner;
        }
        let Some(&first) = path.links.first() else {
            return Ok(None);
        };
        if !self.holds_member(root, first)? {
            return Ok(None);
        }
        // The other path starts in this instance, in a feature of it or in
        // an instance around it.
        loop {
            let mut links = other.links.clone();
            loop {
                if self.holds_member(root, links[0])? {
                    return Ok(known(self.place(&links, root))?.flatten());
                }
                match b.owning_type(links[0])? {
                    Some(owner) if b.kind(owner)?.is_a(Kind::Feature) => links.insert(0, owner),
                    _ => break,
                }
            }
            if self.objects[root].feature.is_none() {
                return Ok(None);
            }
            root = self.objects[root].owner;
        }
    }

    pub(super) fn holds_member(&mut self, holder: Instance, feature: Handle) -> Answer<bool> {
        Ok(match self.objects[holder].feature {
            Some(of) => self.member_role(of, feature)?.is_some(),
            None => self.batch.owning_type(feature)?.is_none(),
        })
    }

    // Whether a feature can have a value that is not from where it was
    // reached.
    fn informed(
        &mut self,
        ties: &Ties,
        feature: Handle,
        place: Option<Place>,
        seen: &mut Seen,
    ) -> Answer<bool> {
        let b = self.batch;
        self.budget.spend(1 + seen.features.len())?;
        let own = b.parameter_binding(feature).map_err(binding_error)?;
        // A call can give an input a value, unless it has a fixed one.
        if own.is_none_or(|edge| b.flag(edge, Field::IsDefault))
            && matches!(
                b.scalar_text(feature, Field::Direction),
                Some("in" | "inout")
            )
        {
            return Ok(true);
        }
        // A fixed value on the way here says what this is, whatever its default.
        let fixed = |&(edge, at): &(Handle, Option<Place>)| {
            place.is_some() && at == place && !b.flag(edge, Field::IsDefault)
        };
        let fixed = seen.values.iter().any(fixed);
        // A value of a feature that redefines this one, in the same instance.
        for &edge in ties.values.get(&feature).into_iter().flatten() {
            if self.contains(&seen.values, edge, place) || fixed && b.flag(edge, Field::IsDefault) {
                continue;
            }
            let owner = b.owning_related_element(edge);
            let holder = owner.and_then(|h| b.structural_owner(h));
            let same = match (place, holder) {
                (Some(place), Some(holder)) => self.can_be(place.0, holder)?,
                _ => true,
            };
            if same || owner == Some(feature) {
                return Ok(true);
            }
        }
        let (roles, all) = &*self.roles(feature)?;
        if !*all {
            return Ok(true);
        }
        let others = self.declared_elsewhere(feature, place)?;
        for role in roles.iter().chain(others.iter()) {
            // A default that another value replaces gives nothing.
            let value = b.owned_feature_value(*role).map_err(binding_error)?;
            let applies = |edge| own == Some(edge) && !fixed || !b.flag(edge, Field::IsDefault);
            if value.is_some_and(|edge| applies(edge) && !self.contains(&seen.values, edge, place))
            {
                return Ok(true);
            }
            for &(tie, end) in ties.ends.get(role).into_iter().flatten() {
                let tie = &ties.ties[tie];
                if tie.argument || tie.default || (tie.value && end == 0) {
                    continue;
                }
                let concerned = match place {
                    Some(place) => self.concerns(tie, end, place)?,
                    None => {
                        let usage = self.usage_of(tie, end)?;
                        !self.are_separate(usage, self.usage_around(feature)?)?
                    }
                };
                if !concerned {
                    continue;
                }
                if self.nested(|e| e.informs(ties, tie, end, (feature, place), seen))? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // Compare the path with the instances that hold the feature, from the
    // inside out. False only if it leads to another instance.
    pub(super) fn concerns(&mut self, tie: &Tie, end: usize, place: Place) -> Answer<bool> {
        let b = self.batch;
        let path = &tie.ends[end];
        let Some((&first, _)) = path.links.split_first() else {
            return Ok(true);
        };
        let mut object = place.0;
        for &link in path.links.iter().rev().skip(1) {
            let Some(feature) = self.objects[object].feature else {
                return Ok(true);
            };
            if !b.specializes(feature, link)? {
                // Under its second name the instance has another holder.
                return self.second_name(object, link);
            }
            // A name that the instance has from its holder is about that.
            let inner = self.inner_names(object)?;
            for name in self.names(object)?.iter() {
                if !inner.contains(name) && b.specializes(*name, link)? {
                    return Ok(true);
                }
            }
            object = self.objects[object].owner;
            // Another holder can declare a feature that this one subsets.
            if !b.redefines_role(feature, link).map_err(binding_error)? {
                let same = match b.owning_type(link)? {
                    Some(owner) => self.can_be(object, owner)?,
                    None => self.objects[object].feature.is_none(),
                };
                if !same {
                    return Ok(true);
                }
            }
        }
        if !path.named {
            return Ok(true);
        }
        let holder = self.objects[object].feature;
        let mut scope = Some(tie.scope);
        while let Some(h) = scope {
            if b.kind(h)?.is_a(Kind::Type) {
                let found = match self.member_role(h, first) {
                    // A missing name can hide the feature behind another one,
                    // but the type still has one of them.
                    Err(Stop::Unsupported) => match b.owning_type(first)? {
                        Some(owner) => b.specializes(h, owner)?,
                        None => true,
                    },
                    found => found?.is_some(),
                };
                if found {
                    return self.can_be(object, h);
                }
            }
            scope = b.structural_owner(h);
        }
        match (holder, b.owning_type(first)?) {
            (Some(_), Some(owner)) => self.can_be(object, owner),
            (None, Some(_)) => Ok(true),
            (Some(_), None) => Ok(false),
            // The path starts in a package. Follow it to its one instance.
            (None, None) => Ok(match self.place(&path.links, PACKAGE)? {
                Some(end) => end.1 == place.1 && self.same_object(end.0, place.0),
                None => true,
            }),
        }
    }

    pub(super) fn can_be(&mut self, object: Instance, other: Handle) -> Answer<bool> {
        let Some(feature) = self.objects[object].feature else {
            return Ok(false);
        };
        // A constructed instance is of its type, also before completion.
        let ty = self.described(feature)?;
        Ok(self.batch.specializes(feature, other)?
            || self.batch.specializes(ty, other)?
            || self.second_name(object, other)?)
    }

    pub(super) fn second_name(&mut self, object: Instance, other: Handle) -> Answer<bool> {
        for &name in self.names(object)?.iter() {
            if self.batch.specializes(name, other)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // An enclosing instance can have a second name, and a value there. What the
    // other places with this value say has been read with them.
    fn renamed(&mut self, place: Place, places: &[Place]) -> Answer<bool> {
        let b = self.batch;
        let mut object = place.0;
        while let Some(feature) = self.objects[object].feature {
            // It can be one that `new` gives values.
            self.budget.spend(self.doubts.len())?;
            let mut doubts = self.doubts.iter();
            if doubts.any(|&(one, other)| one == object && self.objects[other].constructed) {
                return Ok(true);
            }
            // This is not the instance that the feature has as its value.
            let own = &self.objects[object];
            let known = own.constructed || own.item.is_some() || self.constructed(object).is_some();
            if !known && b.kind(feature)?.is_a(Kind::Feature) {
                if let Some(edge) = b.parameter_binding(feature).map_err(binding_error)? {
                    let value = b.session.store.get(edge)?.target;
                    if value.is_none_or(|v| b.named_path(v).map_or(true, |p| !p.named)) {
                        return Ok(true);
                    }
                }
            }
            object = self.objects[object].owner;
        }
        self.is_said_elsewhere(place, places, false)
    }

    /// Whether another name of an enclosing instance states a value for this
    /// feature that has not been read with the `places`. A default says nothing
    /// against a fixed value. Against the value of a `step` only its other names
    /// count, also one that need not exist: nobody knows which of the two holds.
    /// The subject does not count, each usage of a requirement has its own.
    pub(super) fn is_said_elsewhere(
        &mut self,
        (holder, field): Place,
        places: &[Place],
        step: bool,
    ) -> Answer<bool> {
        let b = self.batch;
        if step && !self.is_in_step(holder)? {
            return Ok(false);
        }
        let mut read = Vec::new();
        for &(_, field) in places {
            read.extend(b.parameter_binding(field).map_err(binding_error)?);
        }
        let own = b.parameter_binding(field).map_err(binding_error)?;
        let fixed = step || own.is_some_and(|edge| !b.flag(edge, Field::IsDefault));
        let mut sides: Vec<Handle> = own.into_iter().chain(read.iter().copied()).collect();
        sides.retain(|&edge| !(fixed && b.flag(edge, Field::IsDefault)));
        let mut path = vec![field];
        let mut object = holder;
        while let Some(feature) = self.objects[object].feature {
            if step && self.is_subject(path[path.len() - 1])? {
                break;
            }
            let names = if step && !b.kind(feature)?.is_a(Kind::Step) {
                Vec::new().into()
            } else {
                self.names(object)?
            };
            for &name in names.iter() {
                // The instance inherits what its generals say, so its own
                // declaration has already replaced their defaults.
                if b.specializes(feature, name)? || step && self.can_differ(feature, name)? {
                    continue;
                }
                for found in self.same_inside(name, &path)? {
                    let edge = b.parameter_binding(found).map_err(binding_error)?;
                    let other = edge.filter(|&e| {
                        own != Some(e)
                            && !read.contains(&e)
                            && !(fixed && b.flag(e, Field::IsDefault))
                    });
                    let differs = match other {
                        Some(other) if step || b.specializes(name, feature)? => {
                            !self.is_the_same(other, &sides)?
                        }
                        other => other.is_some(),
                    };
                    if differs {
                        // Without a value of its own that is what is missing.
                        if own.is_none() && read.is_empty() {
                            self.open(field, "has no value")?;
                        } else {
                            self.open(
                                found,
                                "has a value that holds here only if both are the same thing",
                            )?;
                        }
                        return Ok(true);
                    }
                }
            }
            path.push(feature);
            object = self.objects[object].owner;
        }
        Ok(false)
    }

    // Whether a value is written as the same literal as the others. Then it does not
    // matter which of them holds. What only names a feature is read with that one.
    fn is_the_same(&mut self, value: Handle, others: &[Handle]) -> Answer<bool> {
        let b = self.batch;
        let mut known: Vec<Literal> = Vec::new();
        for edge in [value].iter().chain(others).copied() {
            let Some(stated) = b.session.store.get(edge)?.target else {
                return Ok(false);
            };
            let kind = b.kind(stated)?;
            if kind.is_a(Kind::LiteralExpression) {
                known.push(b.literal(stated, kind, &mut self.budget)?);
            } else if edge == value || !b.named_path(stated)?.named {
                return Ok(false);
            }
        }
        Ok(known.len() > 1 && known.iter().all(|other| operators::equal(&known[0], other)))
    }

    // Whether everything that both features subset has room for both. Then two
    // that have different fixed values are not the same.
    fn can_differ(&mut self, one: Handle, other: Handle) -> Answer<bool> {
        let b = self.batch;
        let generals = |h| closure(h, |h| b.session.inheritance_generals(h));
        let (first, second) = (generals(one)?, generals(other)?);
        if first.contains(&other) || second.contains(&one) {
            return Ok(false);
        }
        let (one, other) = (self.bounds(PACKAGE, one)?, self.bounds(PACKAGE, other)?);
        let both = least(one).saturating_add(least(other));
        let mut common = false;
        for h in first {
            self.budget.spend(1)?;
            if !second.contains(&h)
                || !b.kind(h)?.is_a(Kind::Feature)
                || b.in_language_library(h)?
            {
                continue;
            }
            common = true;
            match self.bounds(PACKAGE, h)? {
                Some((_, Some(room))) if room < both => return Ok(false),
                None => return Ok(false),
                _ => (),
            }
        }
        Ok(common)
    }

    pub(super) fn is_step(&self, object: Instance) -> Answer<bool> {
        let feature = self.objects[object].feature;
        let kind = feature.map(|h| self.batch.kind(h)).transpose()?;
        Ok(kind.is_some_and(|kind| kind.is_a(Kind::Step)))
    }

    fn is_in_step(&self, mut object: Instance) -> Answer<bool> {
        while self.objects[object].feature.is_some() {
            if self.is_step(object)? {
                return Ok(true);
            }
            object = self.objects[object].owner;
        }
        Ok(false)
    }

    // Declarations that can be about the same feature of the same instance,
    // apart from those that the feature redefines. Without a place it stands
    // for that of any instance of its type.
    fn declared_elsewhere(
        &mut self,
        feature: Handle,
        place: Option<Place>,
    ) -> Answer<Rc<[Handle]>> {
        if let Some((holder, feature)) = place {
            let mut found = self.named_features(holder, feature)?;
            // A general type can say more under a name that is hidden here.
            if let Some(of) = self.objects[holder].feature {
                for &other in self.same_features(of, feature)?.iter() {
                    if !self.batch.specializes(feature, other)? && !found.contains(&other) {
                        found.push(other);
                    }
                }
            }
            return Ok(found.into());
        }
        if let Some(known) = self.elsewhere.get(&feature) {
            return Ok(Rc::clone(known));
        }
        let b = self.batch;
        let mut found = Vec::new();
        if let Some(home) = b.owning_type(feature)? {
            let roles = self.general_roles(feature)?;
            for h in b.ties()?.redefining(&roles) {
                self.budget.spend(1)?;
                if roles.contains(&h) {
                    continue;
                }
                if let Some(other) = b.owning_type(h)? {
                    if self.can_meet(other, home)? {
                        found.push(h);
                    }
                }
            }
        }
        let found: Rc<[Handle]> = found.into();
        self.elsewhere.insert(feature, Rc::clone(&found));
        Ok(found)
    }

    // Whether the model lets one instance have both types.
    fn can_meet(&mut self, one: Handle, home: Handle) -> Answer<bool> {
        let b = self.batch;
        if b.specializes(one, home)? {
            return Ok(true);
        }
        let ties = b.ties()?;
        // A usage of a type can redefine this one, such as the end of a connection.
        let usages = if b.kind(one)?.is_a(Kind::Feature) {
            ties.redefining(&[one]).into()
        } else {
            self.tied_usages(ties, one)?
        };
        for &usage in usages.iter() {
            let object = self.context(Some(usage))?;
            if self.objects[object].feature == Some(usage) && self.second_name(object, home)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // The usages of a definition at the end of a tie. One call asks for the same
    // few definitions again and again.
    fn tied_usages(&mut self, ties: &Ties, definition: Handle) -> Answer<Rc<[Handle]>> {
        if let Some(known) = self.tied_usages.get(&definition) {
            return Ok(Rc::clone(known));
        }
        let mut found = Vec::new();
        let mut apart = HandleSet::default();
        for &h in ties.ends.keys() {
            self.budget.spend(1)?;
            if self.batch.specializes_apart(h, definition, &mut apart)? {
                found.push(h);
            }
        }
        let found: Rc<[Handle]> = found.into();
        self.tied_usages.insert(definition, Rc::clone(&found));
        Ok(found)
    }
}
