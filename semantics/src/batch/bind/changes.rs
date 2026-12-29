//! What a change can reach. A sweep over all references is needed once.
//! After it, a reference can only move if a namespace that it searches has
//! other members, or if a member with one of its names came, went or was
//! hidden.
use super::{Batch, Error, Field, Handle, Kind, Result, Site};
use crate::handles::{HandleMap, HandleSet};
use std::collections::HashSet;

/// Role redefinitions and library generals before they were inferred again.
pub(super) struct Previous {
    pub roles: HandleMap<Vec<Handle>>,
    pub defaults: crate::lists::Lists,
}

/// Memberships with a new spelling, and the names that they lost or gained.
#[derive(Default)]
pub(in crate::batch) struct Renamed {
    pub members: Vec<Handle>,
    pub names: HashSet<String>,
}

/// Everything that changed since a sweep confirmed the references.
#[derive(Default)]
pub(super) struct Changes {
    /// References that lost or gained this target.
    pub sites: Vec<(usize, Handle)>,
    pub renamed: Renamed,
    /// Whether a reference moved in the last call to stabilize.
    pub moved: bool,
    previous: Option<Previous>,
}

impl Changes {
    /// Remember the oldest state, the one that the sweep used.
    pub fn inferred(&mut self, previous: Previous) {
        self.previous.get_or_insert(previous);
    }
}

pub(super) struct Reach {
    /// By slot: these namespaces may have other members of any name.
    /// Empty if nothing changed.
    scopes: Vec<bool>,
    /// The names of those namespaces.
    qualifiers: HashSet<String>,
    /// Members with these names may have changed anywhere.
    names: HashSet<String>,
    fresh: HashSet<usize>,
    /// No declaration of a library changed. A library cannot see a model.
    model_only: bool,
}

/// For each element the ones that use it, as linked lists in one allocation.
struct Users {
    /// By slot, the place of the last user plus one.
    last: Vec<u32>,
    /// Each user with the place of the one before.
    links: Vec<(Handle, u32)>,
}

impl Users {
    fn new(count: usize) -> Self {
        Self {
            last: vec![0; count],
            links: Vec::with_capacity(count),
        }
    }

    fn push(&mut self, used: Handle, user: Handle) {
        let before = std::mem::replace(&mut self.last[used.slot()], self.links.len() as u32 + 1);
        self.links.push((user, before));
    }

    fn of(&self, used: Handle) -> impl Iterator<Item = Handle> + '_ {
        let mut next = self.last[used.slot()];
        std::iter::from_fn(move || {
            let (user, before) = *self.links.get((next as usize).checked_sub(1)?)?;
            next = before;
            Some(user)
        })
    }
}

impl Batch {
    /// None if every reference has to be looked up again.
    pub(super) fn reached_by(&self, changes: Changes) -> Result<Option<Reach>> {
        let nodes = self.session.store.nodes();
        let mut reach = Reach {
            scopes: vec![false; nodes.len()],
            qualifiers: HashSet::new(),
            names: changes.renamed.names,
            fresh: HashSet::new(),
            model_only: true,
        };
        let mut scopes = Vec::new();
        // Features that can be hidden, and those whose name others take.
        let mut masked = Vec::new();
        let mut naming = Vec::new();
        // What a redefinition that changed hides, with all that redefines it.
        let mut hides = HandleSet::default();
        for (i, target) in changes.sites {
            reach.fresh.insert(i);
            let site = &self.sites[i];
            let edge = &nodes[site.owner.slot()];
            self.surrounding_scopes(site.owner, &mut scopes)?;
            scopes.extend(edge.source);
            if edge.source.is_none() || edge.kind.is_a(Kind::Membership) {
                naming.push(site.owner);
            }
            if matches!(
                site.field,
                Field::RedefiningFeature
                    | Field::SubsettingFeature
                    | Field::TypedFeature
                    | Field::Specific
                    | Field::Subclassifier
            ) {
                scopes.push(target);
                masked.extend(edge.target);
            }
            if edge.kind.is_a(Kind::Redefinition) {
                masked.push(target);
                hides.insert(target);
            } else {
                naming.push(target);
            }
            naming.extend(edge.parent);
        }
        if let Some(old) = changes.previous {
            let roles = &self.session.role_redefinitions;
            for &feature in roles.keys().chain(old.roles.keys()) {
                let (a, b) = (old.roles.get(&feature), roles.get(&feature));
                if a != b {
                    scopes.push(feature);
                    naming.push(feature);
                    masked.extend(a.into_iter().chain(b).flatten());
                    hides.extend(a.into_iter().chain(b).flatten());
                }
            }
            let defaults = &self.session.library_generals;
            if *defaults != old.defaults {
                for slot in 0..nodes.len() {
                    let h = self.session.store.at(slot)?;
                    if defaults.get(h).unwrap_or(&[]) != old.defaults.get(h).unwrap_or(&[]) {
                        scopes.push(h);
                    }
                }
            }
        }
        if scopes.is_empty() && reach.names.is_empty() {
            reach.scopes = Vec::new();
            return Ok(Some(reach));
        }
        for &h in scopes.iter().chain(&changes.renamed.members) {
            reach.model_only &= !self.in_library_source(h)?;
        }
        if !self.close_over_users(scopes, &mut reach.scopes)? {
            return Ok(None);
        }
        let mut hidden = HandleSet::default();
        while let Some(h) = masked.pop() {
            if nodes[h.slot()].kind.is_a(Kind::Feature) && hidden.insert(h) {
                self.session
                    .direct_redefinitions(h, |next| masked.push(next))?;
            }
        }
        hidden.extend(naming);
        hidden.extend(self.redefining(&hides)?);
        self.collect_names(&hidden, &mut reach)?;
        Ok(Some(reach))
    }

    // The declaration whose content a reference changes. An operand also
    // changes the expressions around it and the feature they give a value.
    fn surrounding_scopes(&self, edge: Handle, scopes: &mut Vec<Handle>) -> Result<()> {
        let nodes = self.session.store.nodes();
        let mut next = nodes[edge.slot()].parent;
        while let Some(h) = next {
            let kind = nodes[h.slot()].kind;
            next = nodes[h.slot()].parent;
            if !kind.is_a(Kind::Namespace) {
                continue;
            }
            scopes.push(h);
            let operand = next.is_some_and(|m| {
                let holder = &nodes[m.slot()];
                holder.kind == Kind::FeatureValue
                    || holder
                        .parent
                        .is_some_and(|h| nodes[h.slot()].kind.is_a(Kind::Expression))
            });
            if !operand && (!kind.is_a(Kind::Feature) || self.declared_feature(h)) {
                break;
            }
        }
        Ok(())
    }

    // Mark the scopes and all that inherit or import from them. False if a
    // type has no settled generals.
    fn close_over_users(&self, mut todo: Vec<Handle>, reached: &mut [bool]) -> Result<bool> {
        let model = &self.session;
        let mut users = Users::new(model.store.nodes().len());
        // By namespace, who imports the members of all that is nested in it.
        let mut nested = HandleMap::<Vec<Handle>>::default();
        for scope in &model.scopes {
            // A nonliteral predicate may read metadata outside the import
            // graph. It has no answer before the references are bound.
            if self.bound && scope.needs_filter_evaluation() {
                return Ok(false);
            }
            for import in &scope.imports {
                if !import.recursive {
                    users.push(import.source, scope.owner);
                    continue;
                }
                let named = import.resolved.map(|m| &model.store.nodes()[m.slot()]);
                let outer = match named {
                    None => Some(import.source),
                    Some(member) if member.kind.is_a(Kind::OwningMembership) => member.target,
                    // This alias can have named something else before.
                    Some(_) => None,
                };
                match outer {
                    Some(outer) => nested.entry(outer).or_default().push(scope.owner),
                    None => todo.push(scope.owner),
                }
            }
        }
        let mut generals = Vec::new();
        for (slot, node) in self.open_nodes() {
            if node.kind.is_a(Kind::Type) {
                let user = model.store.at(slot)?;
                if model.add_generals(user, None, &mut generals).is_err() {
                    return Ok(false);
                }
                for general in generals.drain(..) {
                    users.push(general, user);
                }
            }
        }
        while let Some(h) = todo.pop() {
            if !std::mem::replace(&mut reached[h.slot()], true) {
                todo.extend(users.of(h));
                let mut outer = (!nested.is_empty()).then_some(h);
                while let Some(h) = outer {
                    todo.extend(nested.get(&h).into_iter().flatten());
                    outer = model.store.nodes()[h.slot()].parent;
                }
            }
        }
        Ok(true)
    }

    // All that redefines one of these features, directly or not. Two features
    // that redefine a third one hide each other.
    fn redefining(&self, features: &HandleSet) -> Result<HandleSet> {
        let mut found = HandleSet::default();
        if features.is_empty() {
            return Ok(found);
        }
        let store = &self.session.store;
        let mut redefining = HandleMap::<Vec<Handle>>::default();
        for (slot, node) in store.nodes().iter().enumerate() {
            if node.may_redefine && node.kind.is_a(Kind::Feature) {
                let h = store.at(slot)?;
                self.session
                    .direct_redefinitions(h, |next| redefining.entry(next).or_default().push(h))?;
            }
        }
        let mut todo: Vec<_> = features.iter().copied().collect();
        while let Some(h) = todo.pop() {
            for &next in redefining.get(&h).into_iter().flatten() {
                if found.insert(next) {
                    todo.push(next);
                }
            }
        }
        Ok(found)
    }

    // The names under which these elements and memberships can be found, and
    // the names that lead into the reached scopes.
    fn collect_names(&self, elements: &HandleSet, reach: &mut Reach) -> Result<()> {
        let store = &self.session.store;
        let mut pairs = Vec::new();
        for (slot, node) in store.nodes().iter().enumerate() {
            if !node.kind.is_a(Kind::Membership) {
                continue;
            }
            let Some(target) = node.target else {
                continue;
            };
            let names = self.session.member_names(node, Some(target))?;
            if elements.contains(&target) || elements.contains(&store.at(slot)?) {
                // The provisional spelling can differ from the settled one.
                let written = [Some(node.name.as_str()), node.short.as_deref()];
                let names = names.into_iter().chain(written.into_iter().flatten());
                reach.names.extend(names.map(str::to_owned));
            }
            if reach.scopes[target.slot()] {
                let names = names.into_iter().map(str::to_owned);
                reach.qualifiers.extend(names);
            }
            if names.iter().all(|name| !name.is_empty()) {
                pairs.push(names);
            }
        }
        reach.names.remove("");
        // A member can hide another one that shares either of its names.
        loop {
            let before = pairs.len();
            pairs.retain(|pair| {
                let apart = !pair.iter().any(|name| reach.names.contains(*name));
                if !apart {
                    reach.names.extend(pair.map(str::to_owned));
                }
                apart
            });
            if pairs.len() == before {
                return Ok(());
            }
        }
    }

    pub(super) fn needs_recheck(&self, i: usize, reach: &Reach) -> Result<bool> {
        if reach.scopes.is_empty() {
            return Ok(false);
        }
        let site = &self.sites[i];
        if reach.model_only && self.in_library_source(site.owner)? {
            return Ok(false);
        }
        let Some((last, qualifiers)) = site.path.parts.split_last() else {
            return Ok(true);
        };
        if reach.fresh.contains(&i)
            || reach.names.contains(last)
            || qualifiers
                .iter()
                .any(|name| reach.names.contains(name) || reach.qualifiers.contains(name))
        {
            return Ok(true);
        }
        if self.starts_in_reach(site, reach).unwrap_or(true) {
            return Ok(true);
        }
        self.within(self.parent(site.owner)?, reach)
    }

    // Whether this namespace or one around it was reached.
    fn within(&self, mut next: Option<Handle>, reach: &Reach) -> Result<bool> {
        while let Some(scope) = next {
            if reach.scopes[scope.slot()] {
                return Ok(true);
            }
            next = self.parent(scope)?;
        }
        Ok(false)
    }

    // Some references start in a receiver, a call or the scope of a general.
    // The value or the position of a receiver can supply its members as well.
    fn starts_in_reach(&self, site: &Site, reach: &Reach) -> Result<bool> {
        if let Some(receiver) = self.chain_receiver(site)? {
            return Ok(reach.scopes[receiver.slot()]
                || self.positional_slot(receiver)?.is_some()
                || self.value_receiver(receiver)?.is_some());
        }
        if site.field != Field::RedefinedFeature {
            return Ok(false);
        }
        if let Some((_, callee)) = self.argument_scope(site.owner)? {
            if site.path.parts.len() > 1 {
                return self.within(Some(callee), reach);
            }
            return Ok(reach.scopes[callee.slot()]);
        }
        if site.path.parts.len() > 1 {
            let feature = self.parent(site.owner)?.ok_or(Error::Missing)?;
            let owner = self.owning_type(feature)?.ok_or(Error::Missing)?;
            for general in self.redefinition_generals(owner)? {
                if self.within(Some(general), reach)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}
