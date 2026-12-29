//! Features that are the same because the model ties them together, and the
//! names that an instance has because of it. The end of a connection, a
//! parameter with a value and a reference are second names of a part. Whatever
//! is said about an instance under one of its names holds under all of them.
use super::equations::Place;
use super::ties::Tie;
use super::*;
use crate::batch::operations::closure;
use crate::handles::HandleSet;

/// Another place with the same value, and the tie that says so.
pub(super) struct Tied {
    pub(super) site: Handle,
    pub(super) place: Place,
    /// The first place has this value by the feature value `site`.
    pub(super) follows: bool,
    /// Which of the two places only names the other one.
    pub(super) derived: bool,
    /// The second place leads back to the first one in the same way.
    pub(super) mutual: bool,
}

impl<'a> Evaluator<'a> {
    /// The features that one tie equates with this one: a binding connector, a
    /// feature value that names a feature (KerML 7.4.11), or a subsetting with
    /// as many values on each side. KerML 7.3.4.4: the values of the subsetting
    /// feature are values of the subsetted one, here all of them. The question is
    /// asked `within` an instance, so this and all around it exist.
    pub(super) fn tied_places(
        &mut self,
        place: Place,
        within: Instance,
        several: &mut super::equations::Several,
    ) -> Answer<Vec<Tied>> {
        let b = self.batch;
        if !b.kind(place.1)?.is_a(Kind::Feature) || b.in_language_library(place.1)? {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        // A collection has a tie for each of its members, which equates nothing.
        let mut counts = [None; 2];
        for (tie, end) in self.equations_of(place.1, &[place.0, within])? {
            let mut count = None;
            if tie.subsetting {
                let known = &mut counts[usize::from(tie.reference)];
                count = match *known {
                    Some(count) => count,
                    None => *known.insert(self.count_of(place, tie.reference)?),
                };
                // Only a member without a number has all of several values.
                if count.is_none()
                    || count > Some(1) && b.multiplicity(tie.ends[0].links[0])?.is_some()
                {
                    continue;
                }
            }
            self.budget.spend(1)?;
            if !tie.subsetting && !tie.value && !self.exists(tie.site)? {
                continue;
            }
            let mut holder = self.instance_of(tie.holder(b), place.0)?;
            if holder.is_none() && within != place.0 {
                holder = self.instance_of(tie.holder(b), within)?;
            }
            if holder.is_none() {
                holder = self.performed_as(tie, end, place)?;
            }
            let others = if holder.is_none() {
                self.several_holders(tie, place.0)?
            } else {
                Vec::new()
            };
            for holder in holder.into_iter().chain(others) {
                let Some(other) = self.tied_place(tie, end, place, holder, count, several)? else {
                    continue;
                };
                found.push(Tied {
                    site: tie.site,
                    place: other,
                    follows: tie.value && end == 0,
                    derived: (tie.value || tie.subsetting) && end == 0,
                    mutual: tie.equates && tie.local,
                });
            }
        }
        Ok(found)
    }

    /// The ties that can equate the feature with another one for what is within
    /// these instances. What a step says that need not be performed is about the
    /// step itself only.
    pub(super) fn equations_of(
        &mut self,
        feature: Handle,
        objects: &[Instance],
    ) -> Answer<Vec<(&'a Tie, usize)>> {
        let ties = self.batch.ties()?;
        let mut found = Vec::new();
        let mut around = None;
        for role in &self.roles(feature)?.0 {
            let Some(known) = ties.equations.get(role) else {
                continue;
            };
            let first = found.len();
            found.extend(known.get(&None).into_iter().flatten());
            if known.len() > usize::from(known.contains_key(&None)) {
                let around = match &around {
                    Some(around) => around,
                    None => around.insert(self.generals_around(objects)?),
                };
                for &step in around {
                    found.extend(known.get(&Some(step)).into_iter().flatten());
                }
                found[first..].sort_unstable();
            }
        }
        let tie = |&(tie, end): &(usize, usize)| (&ties.ties[tie], end);
        Ok(found.iter().map(tie).collect())
    }

    // All that these instances and those around them specialize.
    fn generals_around(&self, objects: &[Instance]) -> Answer<HandleSet> {
        let b = self.batch;
        let mut found = HandleSet::default();
        for &(mut object) in objects {
            while let Some(feature) = self.objects[object].feature {
                for h in [feature, self.described(feature)?] {
                    if !found.contains(&h) {
                        found.extend(closure(h, |h| b.session.inheritance_generals(h))?);
                    }
                }
                object = self.objects[object].owner;
            }
        }
        Ok(found)
    }

    /// The same constant feature of the same individual in its other usages.
    /// SysML 8.4.5.1: an individual definition has at most one instance, a whole
    /// life. A usage that need not exist, or can be a portion of the life, is
    /// only one of the names under which a default can be replaced.
    pub(super) fn individual_places(&mut self, place: Place) -> Answer<Vec<Place>> {
        let b = self.batch;
        let mut found = Vec::new();
        let Some(holder) = self.objects[place.0].feature else {
            return Ok(found);
        };
        let ties = b.ties()?;
        if !ties.lives.contains_key(&holder) || self.is_portion(holder)? {
            return Ok(found);
        }
        for usage in ties.usages_of_life(holder) {
            self.budget.spend(1)?;
            if b.owning_type(usage)?.is_some()
                || self.is_portion(usage)?
                || !self.is_constant_in(place.1, usage)?
            {
                continue;
            }
            let here = (PACKAGE, usage);
            if !self.has_one_value(here, false)? {
                continue;
            }
            let Some(real) = self.instance_at(here)? else {
                continue;
            };
            let name = self.named_as(here, real)?;
            let fields = self.same_features(usage, place.1)?;
            found.extend(fields.iter().map(|&field| (name, field)));
        }
        Ok(found)
    }

    /// Whether both are usages of one individual, so that they can be the same
    /// thing or portions of it.
    pub(super) fn shares_life(&self, a: Instance, b: Instance) -> Answer<bool> {
        let ties = self.batch.ties()?;
        let lives = |object: Instance| {
            let feature = self.objects[object].feature;
            feature.and_then(|h| ties.lives.get(&h))
        };
        Ok(match (lives(a), lives(b)) {
            (Some(a), Some(b)) => a.iter().any(|life| b.contains(life)),
            _ => false,
        })
    }

    // Whether the usage, or one that it subsets, is a time slice or a snapshot.
    pub(super) fn is_portion(&self, usage: Handle) -> Answer<bool> {
        let b = self.batch;
        // The definition of an individual is about its whole life.
        Ok(b.kind(usage)?.is_a(Kind::Feature)
            && b.any_role(usage, |h| {
                Ok(b.scalar_text(h, Field::PortionKind).is_some())
            })?)
    }

    // Whether the feature is constant for all instances of a type that the
    // usage has too.
    fn is_constant_in(&mut self, field: Handle, usage: Handle) -> Answer<bool> {
        let b = self.batch;
        for &role in &self.roles(field)?.0 {
            if b.flag(role, Field::IsConstant) {
                if let Some(owner) = b.owning_type(role)? {
                    if b.specializes(usage, owner)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn tied_place(
        &mut self,
        tie: &Tie,
        end: usize,
        place: Place,
        holder: Instance,
        count: Option<u32>,
        several: &mut super::equations::Several,
    ) -> Answer<Option<Place>> {
        let b = self.batch;
        let links = &tie.ends[end].links;
        match self.place(links, holder) {
            Ok(Some(here)) if self.same_place(here, place)? => {
                // A subsetting feature that exists has its value from the path.
                if !tie.subsetting && !self.surely_leads(links, holder, place)? {
                    return Ok(None);
                }
            }
            // What a binding says about a feature holds for each of its values.
            Ok(Some(here))
                if !tie.value
                    && !tie.subsetting
                    && b.redefines_role(place.1, here.1).map_err(binding_error)?
                    && self.is_among(place.0, here.0)? => {}
            Ok(_) => return Ok(None),
            // A missing name in another instance says nothing about this one.
            Err(Stop::Unsupported) if self.leads_elsewhere(links, holder, place)? => {
                return Ok(None);
            }
            Err(stop) => return Err(stop),
        }
        // A path through something that can be several means any of their values.
        // A number still is the one that is stated for all of them. What has
        // features stays itself, and [Self::generals] finds theirs.
        if tie.subsetting && !self.leads_to_one(&tie.ends[1].links, holder)? {
            let links = &tie.ends[1].links;
            if end == 1 || self.has_features(place.1)? || self.passes_steps(links, holder)? {
                return Ok(None);
            }
        }
        let other = self.place(&tie.ends[1 - end].links, holder)?;
        if other.is_none() && !tie.subsetting && !tie.value {
            several.push(([0, 1].map(|end| tie.ends[end].links.clone()), holder));
        }
        let Some(other) = other.filter(|_| tie.subsetting) else {
            return Ok(other);
        };
        // Of several values a member with a value of its own says which it has.
        let member = if end == 0 { place.1 } else { other.1 };
        let stated = b.parameter_binding(member).map_err(binding_error)?;
        let same = self.count_of(other, tie.reference)? == count;
        Ok((same && (count == Some(1) || stated.is_none())).then_some(other))
    }

    /// Whether the model says something about it by features of its own: a thing,
    /// or data with a structure.
    pub(super) fn has_features(&mut self, feature: Handle) -> Answer<bool> {
        if self.is_thing(feature)? {
            return Ok(true);
        }
        for &h in self.features(feature)?.iter() {
            if !self.batch.in_language_library(h)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn passes_steps(&mut self, links: &[Handle], holder: Instance) -> Answer<bool> {
        for end in 1..links.len() {
            match self.place(&links[..end], holder)? {
                Some(at) if !lacks_number(self.batch.kind(at.1)?) => (),
                _ => return Ok(true),
            }
        }
        Ok(false)
    }

    /// The instances whose features have the values of this one as well (KerML
    /// 7.3.4.4): for `part s :> car.v` the one of `car.v`, if there can be several
    /// cars. What is said about `s` does not hold for it.
    pub(super) fn generals(&mut self, object: Instance) -> Answer<Vec<Instance>> {
        let b = self.batch;
        let source = &self.objects[object];
        let (owner, Some(feature)) = (source.owner, source.feature) else {
            return Ok(Vec::new());
        };
        if !b.kind(feature)?.is_a(Kind::Feature) {
            return Ok(Vec::new());
        }
        let mut places = Vec::new();
        for general in self.generals(owner)? {
            let of = self.objects[general].feature.ok_or(Stop::Unsupported)?;
            places.extend(self.same_role(of, feature)?.map(|field| (general, field)));
        }
        for (tie, end) in self.equations_of(feature, &[object])? {
            let links = &tie.ends[1].links;
            if !tie.subsetting || end == 1 || links.len() == 1 {
                continue;
            }
            self.budget.spend(1)?;
            let Some(holder) = self.instance_of(tie.holder(b), object)? else {
                continue;
            };
            if !self.leads_to_one(links, holder)? && !self.passes_steps(links, holder)? {
                places.extend(self.place(links, holder)?);
            }
        }
        let mut found = Vec::new();
        for place in places {
            if self.has_one_value(place, false)? {
                found.extend(self.instance_at(place)?);
            }
        }
        Ok(found)
    }

    /// Whether each thing on the path surely exists. What a path through another
    /// one says holds only where that happens. The question itself supposes the
    /// things around its place.
    pub(super) fn surely_leads(
        &mut self,
        links: &[Handle],
        holder: Instance,
        place: Place,
    ) -> Answer<bool> {
        for end in 1..links.len() {
            let Some(at) = self.place(&links[..end], holder)? else {
                return Ok(false);
            };
            if !lacks_number(self.batch.kind(at.1)?)
                || matches!(self.bounds(at.0, at.1)?, Some((1.., _)))
            {
                continue;
            }
            let mut around = place.0;
            loop {
                let Some(feature) = self.objects[around].feature else {
                    return Ok(false);
                };
                let owner = self.objects[around].owner;
                if self.same_place((owner, feature), at)? {
                    break;
                }
                // A step bound to this one occurs whenever this one does.
                if self
                    .instance_at(at)?
                    .is_some_and(|step| self.same_object(step, around))
                {
                    break;
                }
                around = owner;
            }
        }
        Ok(true)
    }

    // Whether the last feature of the path belongs to another instance than
    // the place does, under all the names of that instance.
    fn leads_elsewhere(
        &mut self,
        links: &[Handle],
        holder: Instance,
        place: Place,
    ) -> Answer<bool> {
        let here = self.actual_place(place)?.0;
        let Some(own) = self.objects[here].feature else {
            return Ok(false);
        };
        let prefix = &links[..links.len().saturating_sub(1)];
        let Some(at) = self.place(prefix, holder)? else {
            return Ok(false);
        };
        let Some(object) = self.instance_at(at)? else {
            return Ok(false);
        };
        Ok(!self.same_object(object, here) && !self.second_name(object, own)?)
    }

    /// Whether the first is one of the values that the other one stands for, or a
    /// part of one: `part s :> b` beside `b`, or `s.e` beside `b.e`. For `ref r = b;`
    /// a special of `r` is one of `b` too.
    pub(super) fn is_among(&mut self, mut one: Instance, mut other: Instance) -> Answer<bool> {
        while !self.same_object(one, other) {
            for &member in self.objects[other].apart.iter() {
                if let Some(h) = self.objects[one].feature {
                    if self.batch.specializes(h, member)? {
                        return Ok(false);
                    }
                }
            }
            // Two values of one feature are no names of each other.
            let apart = self.objects[one].feature != self.objects[other].feature;
            let names = match self.objects[one].feature {
                Some(h) if apart && self.has_general_feature(h)? => self.other_names(other)?,
                _ => Rc::default(),
            };
            for &name in names.iter() {
                let (x, y) = (&self.objects[one], &self.objects[name]);
                if let (Some(h), Some(of)) = (x.feature, y.feature) {
                    if h != of && self.batch.specializes(h, of)? {
                        other = name;
                        break;
                    }
                }
            }
            let (x, y) = (&self.objects[one], &self.objects[other]);
            if x.constructed || y.constructed {
                return Ok(false);
            }
            match (x.feature, y.feature) {
                (Some(h), Some(of)) if h == of && x.index == y.index => (),
                (Some(h), Some(of)) if h != of && self.batch.specializes(h, of)? => {
                    // Whatever has the special one, a package is there once.
                    if y.owner == PACKAGE {
                        return Ok(true);
                    }
                }
                _ => return Ok(false),
            }
            (one, other) = (x.owner, y.owner);
        }
        Ok(true)
    }

    // Whether it specializes another feature of the model.
    pub(super) fn has_general_feature(&self, h: Handle) -> Answer<bool> {
        let b = self.batch;
        let generals = closure(h, |of| {
            let mut generals = b.session.inheritance_generals(of)?;
            generals.retain(|&general| !b.in_language_library(general).unwrap_or(false));
            Ok(generals)
        })?;
        for general in generals {
            if general != h && b.kind(general)?.is_a(Kind::Feature) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Whether the path leads to the feature of this instance and of others.
    pub(super) fn leads_among(
        &mut self,
        links: &[Handle],
        context: Instance,
        object: Instance,
    ) -> Answer<bool> {
        for (one, _) in self.each_place(links, context)? {
            if self.is_among(object, one)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // The feature at the end of a path in each of the several things on the way.
    pub(super) fn each_place(&mut self, links: &[Handle], context: Instance) -> Answer<Vec<Place>> {
        let Some((&last, prefix)) = links.split_last() else {
            return Ok(Vec::new());
        };
        let values = answered(self.along(prefix, context))?;
        let Some(values) = values.filter(|values| values.len() > 1) else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for value in values {
            let Value::Object(object) = value else {
                return Ok(Vec::new());
            };
            found.extend(self.named_member(object, last)?);
        }
        Ok(found)
    }

    // The values of a path. It has no value without a first feature.
    pub(super) fn along(&mut self, links: &[Handle], context: Instance) -> Answer<Values> {
        let Some((&first, rest)) = links.split_first() else {
            return Ok(Vec::new());
        };
        let values = self.read(first, context)?;
        self.follow_path(values, rest)
    }

    pub(super) fn follow_path(&mut self, values: Values, links: &[Handle]) -> Answer<Values> {
        let mut links = links.iter();
        links.try_fold(values, |values, &link| self.follow(values, link))
    }

    /// Whether two of the values can be one thing: what a feature without a
    /// multiplicity stands for, and a value of the one that subsets it.
    pub(super) fn can_be_one(&mut self, values: &[Value]) -> Answer<bool> {
        let mut before: Vec<Instance> = Vec::new();
        for value in values {
            let &Value::Object(one) = value else {
                continue;
            };
            self.budget.spend(before.len() * (1 + self.doubts.len()))?;
            for &other in &before {
                // Equal data stays as it is written.
                if self.same_object(one, other) {
                    continue;
                }
                if self.is_among(one, other)? || self.is_among(other, one)? {
                    return Ok(true);
                }
                let doubted = |&(a, b): &(Instance, Instance)| {
                    self.same_object(a, one) && self.same_object(b, other)
                        || self.same_object(a, other) && self.same_object(b, one)
                };
                if self.doubts.iter().any(doubted) {
                    return Ok(true);
                }
            }
            before.push(one);
        }
        Ok(false)
    }

    pub(super) fn same_place(&mut self, a: Place, b: Place) -> Answer<bool> {
        let (a, b) = (self.actual_place(a)?, self.actual_place(b)?);
        if !self.same_object(a.0, b.0) || a.1 == b.1 {
            return Ok(self.same_object(a.0, b.0));
        }
        let Some(of) = self.objects[a.0].feature else {
            return Ok(false);
        };
        let other = self.stand_in(of, b.1)?;
        Ok(self.batch.redefines_role(a.1, b.1).map_err(binding_error)?
            || self.batch.redefines_role(b.1, a.1).map_err(binding_error)?
            || self.same_role(of, b.1)? == Some(a.1)
            || self.stand_in(of, a.1)?.is_some_and(|h| Some(h) == other))
    }

    // The one instance of a type or package that is known from here: one that
    // encloses the given instance, or a single member of such an instance.
    pub(super) fn instance_of(
        &mut self,
        scope: Option<Handle>,
        near: Instance,
    ) -> Answer<Option<Instance>> {
        let b = self.batch;
        let Some(scope) = scope else {
            return Ok(Some(PACKAGE));
        };
        let kind = b.kind(scope)?;
        if !kind.is_a(Kind::Type) {
            return Ok(Some(PACKAGE));
        }
        let mut object = near;
        while let Some(feature) = self.objects[object].feature {
            self.budget.spend(1)?;
            if b.specializes(feature, scope)? || b.specializes(self.described(feature)?, scope)? {
                return Ok(Some(object));
            }
            object = self.objects[object].owner;
        }
        let owner = b.structural_owner(scope);
        if !kind.is_a(Kind::Feature) || self.is_conditional(scope, owner)? {
            return Ok(None);
        }
        let Some(holder) = self.nested(|e| e.instance_of(owner, near))? else {
            return Ok(None);
        };
        let field = match self.objects[holder].feature {
            Some(of) => self.member_role(of, scope)?,
            None => Some(scope),
        };
        let Some(field) = field else { return Ok(None) };
        // SysML 7.6.3 has no default multiplicity for an action, a constraint or
        // a calculation. Without one, nothing says that it is ever performed.
        if self.exact_count(holder, field)? != Some(1) {
            return Ok(None);
        }
        if lacks_number(kind) && !self.has_one_value((holder, field), false)? {
            // KerML 8.4.4.11. It has the values of what it is bound to, which exists
            // if it is a feature of something around here.
            let mut around = vec![holder];
            while self.objects[around[around.len() - 1]].feature.is_some() {
                around.push(self.objects[around[around.len() - 1]].owner);
            }
            let mut one = false;
            let Some(equated) = self.bound_to((holder, field))? else {
                return Ok(None);
            };
            for &other in &equated.places {
                one |= around.iter().any(|&at| self.same_object(at, other.0))
                    && self.has_one_value(other, false)?;
            }
            if !one {
                return Ok(None);
            }
        }
        // What the scope says starts from the instance under this name.
        let Some(real) = self.instance_at((holder, field))? else {
            return Ok(None);
        };
        let name = self.named_as((holder, field), real)?;
        let own = &self.objects[real];
        if name != real && !own.constructed {
            // By a default the feature can have this value, but need not.
            let place = (own.owner, own.feature.ok_or(Stop::Unsupported)?);
            let Some(equated) = self.bound_to((holder, field))? else {
                return Ok(None);
            };
            let mut same = false;
            for &other in &equated.places {
                same |= self.same_place(other, place)?;
            }
            if !same {
                return Ok(None);
            }
        }
        Ok(Some(name))
    }

    // What a feature is bound to, unless this is asked in order to find just that.
    fn bound_to(&mut self, place: Place) -> Answer<Option<Rc<super::equations::Equated>>> {
        if let Some(&(_, depth)) = self.bound.iter().find(|(asked, _)| *asked == place) {
            self.cuts += 1;
            self.reach = self.reach.max(depth);
            return Ok(None);
        }
        self.bound.push((place, self.depth));
        let equated = self.nested(|e| e.equated(place.0, place.1));
        self.bound.pop();
        equated.map(Some)
    }

    // An instance under the name of a feature that has it as its value.
    pub(super) fn named_as(&mut self, place: Place, real: Instance) -> Answer<Instance> {
        // The instance itself can be known by another name only.
        let real = self.objects[real].same.unwrap_or(real);
        let is_at = |object: Instance| {
            let object = &self.objects[object];
            object.feature == Some(place.1) && self.same_object(object.owner, place.0)
        };
        if is_at(real) {
            return Ok(real);
        }
        // Things that name each other lead back to a name on the way here: a.n.n is
        // a.n if a.n is a.
        let mut met = place.0;
        while self.objects[met].feature.is_some() {
            if is_at(met) && self.same_object(met, real) {
                return Ok(met);
            }
            met = self.objects[met].owner;
        }
        // A feature can have several constructed instances as its values.
        let constructed = self.objects[real].constructed;
        let index = self.objects[real].index;
        let known = if constructed {
            let names = &self.objects[real].named;
            names.iter().copied().find(|&name| is_at(name))
        } else {
            self.frames.get(&(place, index)).copied()
        };
        if let Some(name) = known {
            return Ok(name);
        }
        let name = self.object(place.1, place.0, Vec::new())?;
        self.objects[name].same = Some(real);
        self.objects[name].index = index;
        self.objects[name].apart = Rc::clone(&self.objects[real].apart);
        if constructed {
            self.objects[real].named.push(name);
        } else {
            self.frames.insert((place, index), name);
        }
        Ok(name)
    }

    // Whether a step happens only if a condition holds or a trigger arrives.
    fn is_conditional(&self, step: Handle, owner: Option<Handle>) -> Answer<bool> {
        let b = self.batch;
        let kind = b.kind(step)?;
        if !kind.is_a(Kind::Step) {
            return Ok(false);
        }
        let Some(owner) = owner.map(|h| b.kind(h)).transpose()? else {
            return Ok(false);
        };
        let choice = [
            Kind::IfActionUsage,
            Kind::LoopActionUsage,
            Kind::TransitionUsage,
        ];
        let state = |kind: Kind| kind.is_a(Kind::StateUsage) || kind.is_a(Kind::StateDefinition);
        Ok(choice.iter().any(|&c| owner.is_a(c) || kind.is_a(c)) || state(owner))
    }

    // The instance that a feature has as its only value.
    pub(super) fn instance_at(&mut self, place: Place) -> Answer<Option<Instance>> {
        self.instance_of_many(place, 0, Some(1))
    }

    // One of the instances that a feature has as its values, if it has so many.
    fn instance_of_many(
        &mut self,
        place: Place,
        index: u32,
        count: Option<u32>,
    ) -> Answer<Option<Instance>> {
        let values = self.member(place.0, place.1);
        let values = self.unless_cut(values)?.unwrap_or_default();
        Ok(match values.get(index as usize) {
            Some(&Value::Object(object)) if Some(values.len() as u32) == count => Some(object),
            _ => None,
        })
    }

    /// Like [answered]. Another reader can have the answer that a cycle cuts short.
    pub(super) fn unless_cut<T>(&mut self, answer: Answer<T>) -> Answer<Option<T>> {
        self.cuts += usize::from(matches!(answer, Err(Stop::Unbounded)));
        answered(answer)
    }

    /// The other names of an instance, as instances of the features that have
    /// it as their value.
    pub(super) fn other_names(&mut self, object: Instance) -> Answer<Rc<[Instance]>> {
        let b = self.batch;
        let real = self.constructed(object).unwrap_or(object);
        let source = &self.objects[real];
        if source.constructed {
            let names = [real].into_iter().chain(source.named.iter().copied());
            let others: Vec<_> = names.filter(|&name| name != object).collect();
            return Ok(others.into());
        }
        let none = || Ok(Vec::new().into());
        let Some(feature) = source.feature else {
            return none();
        };
        let (place, index) = ((source.owner, feature), source.index);
        if !b.kind(feature)?.is_a(Kind::Feature) {
            return none();
        }
        self.names_of((place, index))
    }

    pub(super) fn find_names(&mut self, place: Place, index: u32) -> Answer<Vec<Instance>> {
        let equated = self.equated(place.0, place.1)?;
        let mut count = self.exact_count(place.0, place.1)?;
        // A binding to a single instance also determines the number of
        // values of an optional feature (KerML 8.4.4.6.2).
        if count.is_none() {
            for &(holder, field) in &equated.places {
                if self.has_one_value((holder, field), false)? {
                    count = Some(1);
                    break;
                }
            }
        }
        if equated.places.len() == 1 || count.is_none_or(|count| index >= count) {
            return Ok(Vec::new());
        }
        let Some(real) = self.instance_of_many(place, index, count)? else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        let own = &self.objects[real];
        if own.feature != Some(place.1) || !self.same_object(own.owner, place.0) {
            found.push(real);
        }
        for &other in equated.places.iter().filter(|&&other| other != place) {
            let name = self.named_as(other, real)?;
            if name != real {
                found.push(name);
            }
        }
        Ok(found)
    }

    /// The features of one name of an instance that redefine the same feature
    /// as the given one, which another name has.
    pub(super) fn same_features(&mut self, feature: Handle, field: Handle) -> Answer<Rc<[Handle]>> {
        if let Some(known) = self.shared.get(&(feature, field)) {
            return Ok(Rc::clone(known));
        }
        let b = self.batch;
        let ties = b.ties()?;
        let found = ties.redefining(&self.roles(field)?.0);
        // Most of them belong to other types and are only looked at.
        self.budget.spend(1 + found.len() / 16)?;
        let features = self.features(feature)?;
        // The arguments of a constructor replace features of its type.
        let ty = self.described(feature)?;
        let own = self.features(ty)?;
        let generals = closure(ty, |h| b.session.inheritance_generals(h))?;
        let mut kept = Vec::new();
        for &h in &found {
            let replaced = |&f: &Handle| f != h && b.redefines_role(f, h).unwrap_or(true);
            if features.contains(&h)
                || own.contains(&h) && !features.iter().any(replaced)
                || !own.contains(&h) && self.is_hidden_statement(&generals, h, &found)?
            {
                kept.push(h);
            }
        }
        let found: Rc<[Handle]> = kept.into();
        self.shared.insert((feature, field), Rc::clone(&found));
        Ok(found)
    }

    /// The same for a feature inside. The path leads from the inside out.
    pub(super) fn same_inside(&mut self, name: Handle, path: &[Handle]) -> Answer<Vec<Handle>> {
        let mut found = vec![name];
        for &link in path.iter().rev() {
            self.budget.spend(1)?;
            let mut next = Vec::new();
            for h in found {
                next.extend(self.same_features(h, link)?.iter());
            }
            found = next;
        }
        Ok(found)
    }

    /// What stands for a feature in the list of features of a type, although it
    /// need not redefine it. A general type means it by its name. Of several that
    /// redefine the same feature it is always the first one: they are equal.
    pub(super) fn stand_in(&mut self, of: Handle, role: Handle) -> Answer<Option<Handle>> {
        let b = self.batch;
        let of = self.described(of)?;
        match b.owning_type(role)? {
            Some(owner) if b.specializes(of, owner)? => (),
            _ => return Ok(None),
        }
        let same = self.same_features(of, role)?;
        let features = self.features(of)?;
        Ok(features.iter().find(|h| same.contains(h)).copied())
    }

    /// Whether only a general type says this about the feature, or about one
    /// that holds it: another feature stands for it in the list.
    pub(super) fn is_hidden(&mut self, (mut holder, mut field): Place) -> Answer<bool> {
        while let Some(of) = self.objects[holder].feature {
            let ty = self.described(of)?;
            if self.stand_in(ty, field)?.is_some() && !self.features(ty)?.contains(&field) {
                return Ok(true);
            }
            (holder, field) = (self.objects[holder].owner, of);
        }
        Ok(false)
    }

    // A constructed instance is described by its type, also before completion.
    pub(super) fn described(&self, of: Handle) -> Answer<Handle> {
        let b = self.batch;
        Ok(match b.constructor_of(of)? {
            Some(call) => b.instantiated_type(call)?.unwrap_or(of),
            None => of,
        })
    }

    // KerML 7.3.4.5. A feature that redefines the same one as a feature of a
    // general type takes its place in the list of features, but does not
    // replace what the general type says about it.
    fn is_hidden_statement(
        &mut self,
        generals: &[Handle],
        h: Handle,
        others: &[Handle],
    ) -> Answer<bool> {
        let b = self.batch;
        let Some(owner) = b.owning_type(h)? else {
            return Ok(false);
        };
        if !generals.contains(&owner) {
            return Ok(false);
        }
        self.budget.spend(1 + others.len() / 16)?;
        for &other in others {
            if other != h && b.redefines_role(other, h).map_err(binding_error)? {
                if let Some(owner) = b.owning_type(other)? {
                    if generals.contains(&owner) {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// The instance, under the name that has a feature with this role.
    pub(super) fn named_member(&mut self, object: Instance, role: Handle) -> Answer<Option<Place>> {
        let feature = self.objects[object].feature.ok_or(Stop::Unsupported)?;
        if let Some(field) = self.member_role(feature, role)? {
            return Ok(Some((object, field)));
        }
        for &name in self.other_names(object)?.iter() {
            let feature = self.objects[name].feature.ok_or(Stop::Unsupported)?;
            if let Some(field) = self.member_role(feature, role)? {
                return Ok(Some((name, field)));
            }
        }
        // The name can come from a later declaration of its collection.
        for again in self.declared_again(object)? {
            if let Some(field) = self.member_role(again, role)? {
                if let Some(own) = self.same_role(feature, field)? {
                    return Ok(Some((object, own)));
                }
            }
        }
        Ok(None)
    }

    /// The place that an instance is constructed as, of all that have it as
    /// their value. It is the same one from wherever the others were found.
    /// `derived` are the places that a tie introduces as further names.
    pub(super) fn origin(&mut self, places: &[Place], derived: &[Place]) -> Answer<Place> {
        let b = self.batch;
        let mut best = None;
        for &place in places {
            let refers = b.is_end(place.1)?
                || b.owning_type(place.1)?.is_some() && !b.flag(place.1, Field::IsComposite);
            // Which one names the thing does not depend on the order of the text. One
            // with a number comes first, then one that is only read as one thing.
            let mut vague = 0;
            let mut depth = 0;
            // The same feature of two things: c.e and d.e.
            let mut path = Vec::new();
            let (mut object, mut field) = place;
            loop {
                path.push((field.slot(), self.objects[object].index));
                if b.kind(field)?.is_a(Kind::Feature) {
                    vague = vague.max(match self.bounds(object, field)? {
                        Some((1, Some(1))) => 0,
                        // Several holders have more than the one that is named.
                        Some((low, high)) if depth == 0 && high == Some(low) => 0,
                        _ if self.exact_count(object, field)? == Some(1) => 1,
                        _ => 2,
                    });
                }
                let Some(holder) = self.objects[object].feature else {
                    break;
                };
                depth += 1;
                (object, field) = (self.objects[object].owner, holder);
            }
            // Under a second name the thing still has its own feature.
            let named = match self.objects[place.0].same {
                Some(real) => match self.objects[real].feature {
                    Some(of) => self.member_role(of, place.1)? != Some(place.1),
                    None => true,
                },
                None => false,
            };
            // What only a general type says about the feature comes after it.
            let hidden = self.is_hidden(place)?;
            let key = (
                derived.contains(&place),
                hidden,
                // A name without a known number says nothing about the things.
                vague == 2,
                named,
                vague,
                refers,
                depth,
                path,
            );
            if best.as_ref().is_none_or(|(known, _)| key < *known) {
                best = Some((key, place));
            }
        }
        best.map(|(_, place)| place).ok_or(Stop::Unsupported)
    }
}

// SysML 7.6.3 has a default multiplicity for data, items, parts and ports only.
pub(super) fn lacks_number(kind: Kind) -> bool {
    kind.is_a(Kind::Step)
        || kind == Kind::ReferenceUsage
        || kind.is_a(Kind::OccurrenceUsage)
            && !kind.is_a(Kind::ItemUsage)
            && !kind.is_a(Kind::PortUsage)
}
