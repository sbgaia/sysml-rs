//! Which features of the whole model can have a value of a collection.
use super::equations::Place;
use super::ties::Ties;
use super::*;
use crate::handles::HandleSet;
use std::collections::HashSet;

/// The features that specialize each one directly, with whether each of them
/// does so only for its own instance. A feature that subsets a chain, is typed
/// by a feature or says what it is featured by has values of another instance.
pub(super) type Users = HashMap<Handle, Vec<(Handle, bool)>>;

impl Batch {
    fn users<'a>(&self, ties: &'a Ties) -> Answer<&'a Users> {
        if let Some(users) = ties.users.get() {
            return Ok(users);
        }
        let mut users = Users::new();
        for root in self.model_roots()? {
            for h in self.of_kind_in(root, Kind::Feature)? {
                // What completion adds only repeats what the model says.
                if self.is_generated(h)? || self.only_reads(h)? {
                    continue;
                }
                let own = self.is_about_itself(h)?;
                let mut generals = self.session.inheritance_generals(h)?;
                // KerML also lets a subsetting stand beside its feature.
                for &id in self.session.separate_edges(h) {
                    generals.extend(self.session.store.get(id)?.target);
                }
                for general in generals {
                    users.entry(general).or_default().push((h, own));
                }
            }
        }
        Ok(ties.users.get_or_init(|| users))
    }

    // Such a feature has implied generals because of what an expression reads:
    // its own value, a name in a path, or the one that it is the result of.
    fn only_reads(&self, h: Handle) -> Answer<bool> {
        let (Some(edge), Some(owner)) = (self.owning_relationship(h), self.structural_owner(h))
        else {
            return Ok(false);
        };
        let kind = self.kind(owner)?;
        if self.kind(edge)? == Kind::ReturnParameterMembership {
            return Ok(kind.is_a(Kind::Expression) && !kind.is_a(Kind::Usage));
        }
        for id in self.owned_relationships(h, Kind::Specialization) {
            if !self.is_implied(id)? {
                return Ok(false);
            }
        }
        let around = self.structural_owner(owner).map(|h| self.kind(h));
        Ok(around.transpose()? == Some(Kind::FeatureChainExpression)
            || self.parameter_binding(h).map_err(binding_error)?.is_some())
    }

    // A path such as car.parts only leads to a feature.
    fn is_path(&self, h: Handle) -> Answer<bool> {
        let mut links = self.owned_relationships(h, Kind::FeatureChaining);
        Ok(self.name(h)?.is_empty() && links.next().is_some())
    }

    /// A reference, a subject or an end is not a thing of its own.
    pub(super) fn stands_alone(&self, h: Handle) -> Answer<bool> {
        let refers = self
            .owned_relationships(h, Kind::ReferenceSubsetting)
            .next();
        Ok(
            (self.owning_type(h)?.is_none() || self.flag(h, Field::IsComposite))
                && refers.is_none(),
        )
    }

    // An end also says that what it connects is a member if it subsets the
    // collection and does not only refer to the thing.
    fn only_connects(&self, h: Handle) -> Answer<bool> {
        Ok(self.is_end(h)? && self.only_refers(h)?)
    }

    /// Whether the feature subsets nothing, except by a reference.
    pub(super) fn only_refers(&self, h: Handle) -> Answer<bool> {
        for edge in self.owned_relationships(h, Kind::Subsetting) {
            if self.kind(edge)? == Kind::Subsetting && !self.is_implied(edge)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn is_about_itself(&self, feature: Handle) -> Answer<bool> {
        let is_chain = |h| {
            self.owned_relationships(h, Kind::FeatureChaining)
                .next()
                .is_some()
        };
        if is_chain(feature) {
            return Ok(false);
        }
        let apart = self.session.separate_edges(feature).iter().copied();
        for id in self.related_children(feature, false).chain(apart) {
            let edge = self.session.store.get(id)?;
            let Some(target) = edge.target.filter(|_| edge.source == Some(feature)) else {
                continue;
            };
            let typed =
                edge.kind.is_a(Kind::FeatureTyping) && self.kind(target)?.is_a(Kind::Feature);
            let featured = edge.kind == Kind::TypeFeaturing && !self.is_implied(id)?;
            if typed || featured || edge.kind.is_a(Kind::Specialization) && is_chain(target) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl Evaluator<'_> {
    /// Whether every feature that can have a value of the collection is one that
    /// this instance has itself or belongs to another one. `same` are other
    /// places of the collection.
    pub(super) fn knows_members(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
    ) -> Answer<bool> {
        for &(holder, field) in [(holder, field)].iter().chain(same) {
            for (user, own) in self.users_of(field)? {
                // Of an item that is a variation it is not known what it says.
                if !self.is_known_member(holder, field, user, own)?
                    || self.item_position(user, field)?.is_some() && self.varies(user)?
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Whether a variant that need not be chosen can be a value of the feature.
    /// `same` are other names of the same thing. With `listed` it has a value of
    /// each of its members, so a variation among them adds nothing.
    pub(super) fn has_open_variant(
        &mut self,
        holder: Instance,
        field: Handle,
        same: &[Place],
        listed: bool,
    ) -> Answer<bool> {
        let b = self.batch;
        let places: Vec<_> = [(holder, field)].iter().chain(same).copied().collect();
        // What is one of the variants is no other one of the same variation.
        let mut chosen = Vec::new();
        for &(_, field) in &places {
            if b.is_variant(field)? {
                chosen.extend(b.structural_owner(field));
            }
        }
        for (holder, field) in places {
            for (user, own) in self.users_of(field)? {
                let excluded = b
                    .structural_owner(user)
                    .is_some_and(|h| chosen.contains(&h))
                    || listed && self.is_variant_of_member(holder, field, user)?;
                if !excluded && self.is_open_variant(holder, user, own)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // Whether the feature is a variant of a member of the collection. Then it is
    // that member and no further one.
    pub(super) fn is_variant_of_member(
        &mut self,
        holder: Instance,
        collection: Handle,
        feature: Handle,
    ) -> Answer<bool> {
        let b = self.batch;
        let mut member = feature;
        while b.is_variant(member)? {
            let Some(variation) = b.structural_owner(member) else {
                return Ok(false);
            };
            member = variation;
        }
        Ok(member != feature
            && b.kind(member)?.is_a(Kind::Feature)
            && self.holds_member(holder, member)?
            && self.users_of(collection)?.contains(&(member, true)))
    }

    // Whether the feature is a variant that this instance can have, but need not
    // (SysML 7.6.7), and not just the name of a thing, such as variant engine.
    // `own` is false if it subsets the collection of another instance.
    fn is_open_variant(&mut self, holder: Instance, feature: Handle, own: bool) -> Answer<bool> {
        let b = self.batch;
        if !b.is_variant(feature)? || b.only_refers(feature)? && !self.declares(feature)? {
            return Ok(false);
        }
        // It can be a value whatever instance has the variant.
        if !own || self.objects[holder].feature.is_none() {
            return Ok(true);
        }
        let mut scope = b.structural_owner(feature);
        while let Some(h) = scope {
            if b.kind(h)?.is_a(Kind::Type) && !b.flag(h, Field::IsVariation) {
                return self.can_be(holder, h);
            }
            scope = b.structural_owner(h);
        }
        Ok(false)
    }

    /// Whether some feature can give this one a value.
    pub(super) fn has_users(&mut self, feature: Handle) -> Answer<bool> {
        for (user, _) in self.users_of(feature)? {
            // One that redefines the same feature stands for it elsewhere.
            let roles = self.roles(feature)?;
            if !self.roles(user)?.0.iter().any(|h| roles.0.contains(h)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // All that specialize the feature or what it redefines, but do not redefine
    // it themselves.
    pub(super) fn users_of(&mut self, feature: Handle) -> Answer<Vec<(Handle, bool)>> {
        let b = self.batch;
        let users = b.users(b.ties()?)?;
        let mut todo = Vec::new();
        for &role in &self.roles(feature)?.0 {
            if !b.in_language_library(role)? {
                todo.push((role, true));
            }
        }
        let mut seen: HashSet<_> = todo.iter().copied().collect();
        let mut found = Vec::new();
        while let Some((h, own)) = todo.pop() {
            self.budget.spend(1)?;
            for &(user, alone) in users.get(&h).into_iter().flatten() {
                let next = (user, own && alone);
                if seen.insert(next) {
                    todo.push(next);
                    if !b.is_path(user)?
                        && !b.redefines_role(user, feature).map_err(binding_error)?
                    {
                        found.push(next);
                    }
                }
            }
        }
        Ok(found)
    }

    /// Whether a feature that is no name of this one has an instance of the type.
    pub(super) fn has_other_user(&mut self, ty: Handle, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        let mut apart = HandleSet::default();
        for &(user, _) in b.users(b.ties()?)?.values().flatten() {
            self.budget.spend(1)?;
            if b.specializes_apart(user, ty, &mut apart)?
                && !b.specializes(feature, user)?
                && !b.specializes(user, feature)?
                && !b.is_path(user)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // An arbitrary instance of a type can be any of them, and so can the thing
    // that a reference without a value names. Neither knows what is in it.
    fn is_known_thing(&self, mut object: Instance) -> Answer<bool> {
        let b = self.batch;
        while let Some(h) = self.objects[object].feature {
            if self.objects[object].constructed || !b.kind(h)?.is_a(Kind::Feature) {
                return Ok(false);
            }
            let value = b.parameter_binding(h).map_err(binding_error)?;
            let set = value.is_some_and(|edge| !b.flag(edge, Field::IsDefault));
            if !set && !b.stands_alone(h)? {
                return Ok(false);
            }
            object = self.objects[object].owner;
        }
        Ok(true)
    }

    // Whether the instance can be the subject, of this type, of a requirement
    // or included use case that does not say what its subject is.
    fn can_be_subject(&mut self, holder: Instance, of: Handle) -> Answer<bool> {
        let b = self.batch;
        for &(usage, around) in &b.ties()?.cases {
            let Some(subject) = self.subject(usage)? else {
                continue;
            };
            let value = b.parameter_binding(subject).map_err(binding_error)?;
            if value.is_some_and(|edge| !b.flag(edge, Field::IsDefault))
                || !b.specializes(subject, of)?
            {
                continue;
            }
            // It is the part around it, or the subject of what is around it.
            if self.subject(around)?.is_some() || self.can_be(holder, around)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_known_member(
        &mut self,
        holder: Instance,
        field: Handle,
        user: Handle,
        own: bool,
    ) -> Answer<bool> {
        let b = self.batch;
        if b.is_variant(user)? {
            return Ok(self.is_variant_of_member(holder, field, user)?
                || !self.is_open_variant(holder, user, own)?);
        }
        // The end of a connection names a member that is declared elsewhere.
        if b.only_connects(user)? && !self.declares(user)? {
            return Ok(true);
        }
        let Some(feature) = self.objects[holder].feature else {
            return Ok(own && b.owning_type(user)?.is_none());
        };
        // A constructed instance has a type that its names need not show.
        if !own || self.objects[holder].constructed {
            return Ok(false);
        }
        if self.member_role(feature, user)?.is_some()
            || self.is_step(holder)? && self.named_member(holder, user)?.is_some()
        {
            return Ok(true);
        }
        // The nearest type with this collection has the one that is meant.
        let roles = self.roles(field)?;
        let mut scope = b.structural_owner(user);
        while let Some(h) = scope {
            let mut home = false;
            if b.kind(h)?.is_a(Kind::Type) {
                for &role in &roles.0 {
                    home |= self.member_role(h, role)?.is_some();
                }
            }
            if home {
                return Ok((!b.kind(h)?.is_a(Kind::Feature) || b.stands_alone(h)?)
                    && self.is_known_thing(holder)?
                    && !b.specializes(feature, h)?
                    && !self.second_name(holder, h)?
                    && !self.can_be_subject(holder, h)?);
            }
            scope = b.structural_owner(h);
        }
        Ok(false)
    }
}
