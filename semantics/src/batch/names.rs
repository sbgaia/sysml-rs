//! Derived names are a read-only projection of a bound graph. Retained
//! spellings used during lookup never become declarations here.
use super::bind::changes::Renamed;
use super::{Batch, Field};
use crate::builder::path::segments;
use crate::library_ids::Segment;
use crate::lookup::ScopeNames;
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};

mod waiting;

type Targets = HashMap<Handle, Handle>;
pub(super) type Roles = std::sync::OnceLock<Result<Targets>>;
type Pair<'a> = (Option<&'a str>, Option<&'a str>);

/// A bound graph's current name projection. A missing declaration is distinct
/// from an explicit empty name. A naming edge without a target is pending,
/// and a cycle through unnamed features is reported separately.
pub struct Names<'a> {
    batch: &'a Batch,
    implied: Option<&'a Roles>,
    bound_only: bool,
}

impl Batch {
    /// Decode the final KerML segment, even when it contains a quoted separator.
    pub fn unqualified_name_of(&self, scope: Handle, text: &str) -> Result<String> {
        self.session.store.narrow(scope, Kind::Namespace)?;
        if text.is_empty() || text == "$" {
            return Ok(text.to_owned());
        }
        segments(text)?.parts.pop().ok_or(Error::Missing)
    }

    /// Return the qualification in canonical KerML syntax, including the
    /// global namespace marker when the input starts there.
    pub fn qualification_of(&self, scope: Handle, text: &str) -> Result<Option<String>> {
        self.session.store.narrow(scope, Kind::Namespace)?;
        if text.is_empty() || text == "$" {
            return Ok(None);
        }
        let path = segments(text)?;
        let mut result = if path.global {
            String::from("$")
        } else {
            String::new()
        };
        for part in path.parts.iter().take(path.parts.len() - 1) {
            Segment::Named(part).append(&mut result);
        }
        Ok((!result.is_empty()).then_some(result))
    }

    /// Stored element names exclude the membership's own alias spelling.
    pub fn declared_name(&self, h: Handle) -> Result<Option<&str>> {
        let n = self.session.store.get(h)?;
        if n.kind.is_a(Kind::Membership) {
            return self.stored_text(h, Kind::Membership, Field::DeclaredName);
        }
        Ok(n.has_name.then_some(n.name.as_str()))
    }

    pub fn declared_short_name(&self, h: Handle) -> Result<Option<&str>> {
        let n = self.session.store.get(h)?;
        if n.kind.is_a(Kind::Membership) {
            return self.stored_text(h, Kind::Membership, Field::DeclaredShortName);
        }
        Ok(n.short.as_deref())
    }

    // The names while the graph is being bound.
    fn stored_names(&self) -> Names<'_> {
        Names {
            batch: self,
            implied: None,
            bound_only: false,
        }
    }

    /// The membership and feature that this edge can give a name.
    fn named_member(&self, edge: Handle) -> Option<(Handle, Handle)> {
        let nodes = self.session.store.nodes();
        let item = &nodes[edge.slot()];
        if item.owned_as_related
            || !(item.kind.is_a(Kind::ReferenceSubsetting) || item.kind.is_a(Kind::Redefinition))
        {
            return None;
        }
        let h = item.parent.filter(|p| Some(*p) == item.source)?;
        let feature = &nodes[h.slot()];
        if feature.has_name || feature.short.is_some() || !feature.kind.is_a(Kind::Feature) {
            return None;
        }
        let member = feature.parent.filter(|_| feature.owned_as_related)?;
        let holder = &nodes[member.slot()];
        (holder.kind.is_a(Kind::OwningMembership) && holder.target == Some(h))
            .then_some((member, h))
    }

    /// Discard the cached lookup spellings before unlinking a naming edge.
    /// Binding will restore them if another edge contributes a name.
    pub(super) fn forget_naming_edge(&mut self, edge: Handle) {
        if let Some((member, _)) = self.named_member(edge) {
            let holder = &mut self.session.store.nodes_mut()[member.slot()];
            holder.name.clear();
            holder.has_name = false;
            holder.short = None;
        }
    }

    /// An open reference that names an unnamed feature lends it the last name
    /// of its path, as in a new source. The name from an earlier binding would
    /// hide other elements for as long as the path is unresolved.
    pub(super) fn respell_naming_edge(&mut self, site: usize) {
        let nodes = self.session.store.nodes();
        let mut edge = self.sites[site].owner;
        let chained = nodes[edge.slot()].kind == Kind::FeatureChaining;
        if chained {
            let Some(chain) = nodes[edge.slot()].parent else {
                return;
            };
            let links = self.owned_relationships(chain, Kind::FeatureChaining);
            let (Some(last), Some(user)) = (links.last(), nodes[chain.slot()].parent) else {
                return;
            };
            if last != edge {
                return;
            }
            edge = user;
        }
        let Some((member, feature)) = self.named_member(edge) else {
            return;
        };
        let holder = nodes[member.slot()].kind;
        let names = self.stored_names();
        if names.naming_link(feature, holder) != Some(edge) {
            return;
        }
        // Only a reference by role takes the name of the last feature of a chain.
        let own =
            nodes[edge.slot()].kind.is_a(Kind::Redefinition) || holder == Kind::VariantMembership;
        let parts = &self.sites[site].path.parts;
        let name = parts.last().filter(|_| !(chained && own)).cloned();
        let holder = &mut self.session.store.nodes_mut()[member.slot()];
        holder.has_name = name.is_some();
        holder.name = name.unwrap_or_default();
        holder.short = None;
    }

    // Provisional names help schedule forward references. They cannot
    // establish a target until the naming feature itself has bound.
    pub(super) fn check_member_name(
        &self,
        member: Handle,
        target: Handle,
        key: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        let pair = Some((target, member));
        let store = &self.session.store;
        let feature = &store.nodes()[target.slot()];
        if feature.has_name || feature.short.is_some() || !feature.kind.is_a(Kind::Feature) {
            return Ok(pair);
        }
        let holder = &store.nodes()[member.slot()];
        if !holder.kind.is_a(Kind::OwningMembership) {
            return Ok(pair);
        }
        let names = self.stored_names();
        let Some(edge) = names.naming_edge(target, holder.kind) else {
            return Ok(pair);
        };
        match names.effective(target) {
            Ok((long, short)) if long == Some(key) || short == Some(key) => Ok(pair),
            Err(Error::Pending) if self.bound && edge == Kind::Redefinition => Ok(None),
            Err(Error::Pending | Error::Cycle) => Err(Error::Pending),
            Ok(_) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn return_member_name(&self, member: &crate::store::Node) -> Option<&'static str> {
        let owner = member
            .parent
            .filter(|_| !member.owned_as_related)
            .map(|h| self.session.store.nodes()[h.slot()].kind);
        crate::builder::return_member_name(owner)
    }

    /// Propagate both spellings of a naming feature. A reference can
    /// contribute a short name that was never present in its source path.
    pub(super) fn refresh_member_names(&mut self) -> Result<bool> {
        self.refresh_names_of(
            self.settled..self.session.store.nodes().len(),
            &mut Renamed::default(),
        )
    }

    /// Whether the feature takes this name from an explicit redefinition,
    /// so that no other reference it makes can change it.
    pub(super) fn named_by_redefinition(&self, feature: Handle, key: &str) -> Result<bool> {
        let names = self.stored_names();
        let Some(holder) = self.parent(feature)? else {
            return Ok(false);
        };
        Ok(
            names.naming_edge(feature, self.kind(holder)?) == Some(Kind::Redefinition)
                && self.redefinition_supplies(feature, key)?,
        )
    }

    /// Whether the first explicit redefinition gives the feature this name,
    /// independently of any reference it makes.
    pub(super) fn redefinition_supplies(&self, feature: Handle, key: &str) -> Result<bool> {
        let names = self.stored_names();
        for edge in self.related_children(feature, false) {
            let rel = self.session.store.get(edge)?;
            if rel.kind.is_a(Kind::Redefinition) && rel.source == Some(feature) {
                let Some(target) = rel.target else { break };
                return match names.effective(target) {
                    Ok((long, short)) => Ok(long == Some(key) || short == Some(key)),
                    Err(Error::Pending | Error::Cycle) => Ok(false),
                    Err(e) => Err(e),
                };
            }
        }
        Ok(false)
    }

    /// The memberships whose element takes its name from a feature chain.
    pub(super) fn chained_members(&self, sites: &[usize]) -> Vec<usize> {
        let nodes = self.session.store.nodes();
        let parent = |h: Handle| nodes[h.slot()].parent;
        let member = |i: usize| {
            let site = &self.sites[i];
            let edge = parent(parent(site.owner)?)?;
            let named = site.field == Field::ChainingFeature
                && nodes[edge.slot()].kind.is_a(Kind::ReferenceSubsetting);
            named.then(|| parent(parent(edge)?))?.map(Handle::slot)
        };
        let mut members: Vec<_> = sites.iter().filter_map(|&i| member(i)).collect();
        members.dedup();
        members
    }

    /// Read the names of these members again. Collect those that change.
    pub(super) fn refresh_names_of(
        &mut self,
        members: impl IntoIterator<Item = usize>,
        renamed: &mut Renamed,
    ) -> Result<bool> {
        let names = self.stored_names();
        let store = &self.session.store;
        let mut changes = Vec::new();
        for i in members {
            let member = &store.nodes()[i];
            if !member.kind.is_a(Kind::OwningMembership) {
                continue;
            }
            let feature = member.target.map(|h| store.get(h)).transpose()?;
            if feature.is_some_and(|node| node.has_name) {
                continue;
            }
            let naming_feature = member.target.filter(|&target| {
                store.nodes()[target.slot()].kind.is_a(Kind::Feature)
                    && names.naming_edge(target, member.kind).is_some()
            });
            let (long, short) = if let Some(target) = naming_feature {
                if store.nodes()[target.slot()].short.is_some() {
                    continue;
                }
                match names.effective(target) {
                    Err(Error::Pending) => continue,
                    Err(Error::Cycle) => (None, None),
                    other => other?,
                }
            } else if member.kind == Kind::ReturnParameterMembership {
                // A move can change the default role even when the unnamed
                // parameter stays with its original membership.
                (self.return_member_name(member), member.short.as_deref())
            } else {
                continue;
            };
            if member.has_name.then_some(member.name.as_str()) != long
                || member.short.as_deref() != short
            {
                changes.push((i, long.map(str::to_owned), short.map(str::to_owned)));
            }
        }
        let changed = !changes.is_empty();
        for (i, long, short) in changes {
            let file = self.documents.partition_point(|d| d.slots.end <= i);
            if file < self.documents.len() {
                self.text_ids(file)?;
                self.documents[file].altered = true;
            }
            let member = &mut self.session.store.nodes_mut()[i];
            let names = &mut renamed.names;
            names.extend([&long, &short].into_iter().flatten().cloned());
            names.extend(member.has_name.then(|| member.name.clone()));
            names.extend(member.short.take());
            member.has_name = long.is_some();
            member.name = long.unwrap_or_default();
            member.short = short;
            let id = self.session.store.at(i)?;
            renamed.members.push(id);
            ScopeNames::update(&mut self.session, id)?;
        }
        Ok(changed)
    }

    /// Model edits expose the current containment and assigned endpoints
    /// immediately. Inferred naming roles require a refreshed graph.
    pub fn current_names(&self) -> Result<Names<'_>> {
        if self.model_dirty {
            return Ok(Names {
                batch: self,
                implied: None,
                bound_only: true,
            });
        }
        self.names().map(Names::bound_only)
    }

    /// Whether completion installs a redefinition of the feature.
    pub(super) fn redefinition_planned(&self, feature: Handle) -> Result<bool> {
        let roles = self.name_roles.get_or_init(|| self.naming_roles());
        Ok(roles.as_ref().map_err(|&e| e)?.contains_key(&feature))
    }

    /// Share the ordered redefinition plan between name queries. Before
    /// expansion only the supported inferred relationships are considered.
    /// After expansion the stored relationships take precedence over the
    /// small set of known roles whose installation is deferred.
    pub fn names(&self) -> Result<Names<'_>> {
        if !self.bound {
            return Err(Error::Pending);
        }
        Ok(Names {
            batch: self,
            implied: Some(&self.name_roles),
            bound_only: false,
        })
    }
}

impl<'a> Names<'a> {
    fn naming_edge(&self, feature: Handle, holder: Kind) -> Option<Kind> {
        let nodes = self.batch.session.store.nodes();
        if holder == Kind::ViewRenderingMembership
            && self.batch.session.role_redefinitions.contains_key(&feature)
        {
            return Some(Kind::Redefinition);
        }
        let edge = &nodes[self.naming_link(feature, holder)?.slot()];
        Some(if edge.kind.is_a(Kind::Redefinition) {
            Kind::Redefinition
        } else {
            Kind::ReferenceSubsetting
        })
    }

    /// The written relationship that names the feature: a reference where its
    /// role allows that, otherwise the first redefinition.
    fn naming_link(&self, feature: Handle, holder: Kind) -> Option<Handle> {
        let nodes = self.batch.session.store.nodes();
        let usage = &nodes[feature.slot()];
        let first = |kind| {
            usage.children.iter().copied().find(|e| {
                let child = &nodes[e.slot()];
                !child.owned_as_related && child.source == Some(feature) && child.kind.is_a(kind)
            })
        };
        let refers =
            holder == Kind::VariantMembership || usage.kind.naming_target(holder).is_some();
        refers
            .then(|| first(Kind::ReferenceSubsetting))
            .flatten()
            .or_else(|| first(Kind::Redefinition))
    }

    /// Read names from installed targets. A settled miss contributes no
    /// name. Incomplete inheritance can still leave the query pending.
    pub fn bound_only(mut self) -> Self {
        self.bound_only = true;
        self
    }

    pub fn escaped_name(&self, h: Handle) -> Result<Option<String>> {
        let (long, short) = self.effective(h)?;
        Ok(long.or(short).map(|name| {
            let mut result = String::new();
            crate::library_ids::append_name(&mut result, name);
            result
        }))
    }

    // Only the first owning membership with this long name reserves
    // the component. A short name stands in for a missing long one. The names
    // are those of the elements. A location cannot wait for an open one and
    // takes the spelling for lookup, or none.
    fn component(
        &self,
        namespace: Handle,
        membership: Handle,
        spelled: bool,
    ) -> Result<Option<&'a str>> {
        let store = &self.batch.session.store;
        let scope = store.get(namespace)?;
        if !scope.kind.is_a(Kind::Namespace) {
            return Ok(None);
        }
        let names = |member| match self.owned_member_names(member) {
            Err(Error::Pending) if spelled => match self.member(member) {
                Err(Error::Pending) => Ok((None, None)),
                names => names,
            },
            Err(Error::Cycle) if self.bound_only => Ok((None, None)),
            names => names,
        };
        let (long, short) = names(membership)?;
        // deriveElementQualifiedName checks duplicates only for non-null names.
        if long.is_none() {
            return Ok(short);
        }
        let Some(name) = long.filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        for &earlier in scope.children.iter().take_while(|&&r| r != membership) {
            let item = store.get(earlier)?;
            if !item.kind.is_a(Kind::OwningMembership) || item.owned_as_related {
                continue;
            }
            match names(earlier) {
                Ok((other, _)) if other == Some(name) => return Ok(None),
                // An open sibling can take this name if it is written with it.
                Err(Error::Pending) if item.has_name && item.name == name => {
                    return Err(Error::Pending);
                }
                Ok(_) | Err(Error::Pending) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Some(name))
    }

    /// Names qualify through owning memberships only. While the reference
    /// that names a feature is open, so is every qualified name through it.
    pub fn qualified_name(&self, mut h: Handle) -> Result<Option<String>> {
        let store = &self.batch.session.store;
        let mut path = Vec::new();
        let mut pending = false;
        loop {
            let node = store.get(h)?;
            let Some(relation) = node.parent.filter(|_| node.owned_as_related) else {
                return Ok(None);
            };
            let membership = store.get(relation)?;
            if !membership.kind.is_a(Kind::OwningMembership)
                || membership.owned_as_related
                || membership.target != Some(h)
            {
                return Ok(None);
            }
            let Some(parent) = membership.parent else {
                return Ok(None);
            };
            // An unnamed ancestor rules out a qualified name even if a
            // descendant still awaits a target for its effective name.
            match self.component(parent, relation, false) {
                Ok(Some(name)) => path.push(name),
                Ok(None) => return Ok(None),
                Err(Error::Pending) => pending = true,
                Err(error) => return Err(error),
            }
            if self.batch.structural_owner(parent).is_none() {
                break;
            }
            h = parent;
        }
        if pending {
            return Err(Error::Pending);
        }
        let mut result = String::new();
        for name in path.into_iter().rev() {
            Segment::Named(name).append(&mut result);
        }
        Ok(Some(result))
    }

    /// Walk from the root once. A qualified member replaces both containment
    /// steps. Below an unnamed element the two lists have separate ordinals.
    /// An open name never leaves the location without an answer.
    pub fn path(&self, mut h: Handle) -> Result<String> {
        let store = &self.batch.session.store;
        let mut chain = Vec::new();
        while let Some(parent) = store.get(h)?.parent {
            chain.push(h);
            h = parent;
        }
        let mut result = String::new();
        let mut qualified = true;
        while let Some(child) = chain.pop() {
            let node = &store.nodes()[child.slot()];
            if !node.owned_as_related && node.kind.is_a(Kind::OwningMembership) {
                let root = self.batch.structural_owner(h).is_none();
                if qualified || root {
                    if let Some(name) = self.component(h, child, true)? {
                        if root {
                            result.clear();
                        }
                        if let Some(member) = node.target.filter(|id| Some(id) == chain.last()) {
                            chain.pop();
                            Segment::Named(name).append(&mut result);
                            h = member;
                            qualified = true;
                            continue;
                        }
                        Segment::Membership(name).append(&mut result);
                        h = child;
                        qualified = false;
                        continue;
                    }
                }
            }
            let index = self
                .batch
                .related_children(h, node.owned_as_related)
                .position(|id| id == child)
                .ok_or(Error::Missing)?;
            Segment::Ordinal(index + 1).append(&mut result);
            qualified = false;
            h = child;
        }
        Ok(result)
    }

    pub fn effective_name(&self, h: Handle) -> Result<Option<&'a str>> {
        Ok(self.effective(h)?.0)
    }

    pub fn effective_short_name(&self, h: Handle) -> Result<Option<&'a str>> {
        Ok(self.effective(h)?.1)
    }

    /// Each membership can contribute a short name and a long name.
    /// Aliases retain their own spellings in membership order.
    pub fn names_of(&self, receiver: Handle, element: Handle) -> Result<Vec<&'a str>> {
        self.batch.session.store.get(element)?;
        let mut names = Vec::new();
        for member in self
            .batch
            .links(receiver, super::LinkProperty::Membership)?
        {
            if self.batch.session.store.get(member)?.target == Some(element) {
                let (long, short) = self.member(member)?;
                for name in short.into_iter().chain(long) {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        Ok(names)
    }

    pub fn member_name(&self, membership: Handle) -> Result<Option<&'a str>> {
        Ok(self.member(membership)?.0)
    }

    pub fn member_short_name(&self, membership: Handle) -> Result<Option<&'a str>> {
        Ok(self.member(membership)?.1)
    }

    /// Return the owned element's effective long and short names. Lookup
    /// defaults on the membership do not name its target.
    pub fn owned_member_names(&self, membership: Handle) -> Result<Pair<'a>> {
        let member = self
            .batch
            .session
            .store
            .narrow(membership, Kind::OwningMembership)?;
        match member.target {
            Some(target) => self.effective(target),
            None => Ok((None, None)),
        }
    }

    /// Two memberships clash only at a shared spelling and comparable
    /// metaclasses. An unresolved target cannot settle a name clash.
    pub fn is_distinguishable_from(&self, member: Handle, other: Handle) -> Result<bool> {
        let (long, short) = self.member(member)?;
        let (other_long, other_short) = self.member(other)?;
        if ![long, short]
            .into_iter()
            .flatten()
            .any(|name| other_long == Some(name) || other_short == Some(name))
        {
            return Ok(true);
        }
        let kind = |m| {
            let target = self
                .batch
                .session
                .store
                .get(m)?
                .target
                .ok_or(Error::Pending)?;
            self.batch.kind(target)
        };
        Ok(!kind(member)?.comparable(kind(other)?))
    }

    #[doc(hidden)]
    pub fn member(&self, membership: Handle) -> Result<Pair<'a>> {
        let item = self
            .batch
            .session
            .store
            .narrow(membership, Kind::Membership)?;
        if !item.kind.is_a(Kind::OwningMembership) {
            // Alias names are local to the membership.
            return Ok((
                item.has_name.then_some(item.name.as_str()),
                item.short.as_deref(),
            ));
        }
        // An empty membership can have a stored default name. A member
        // with an unresolved naming reference remains pending.
        let Some(target) = item.target else {
            return Ok((
                item.has_name.then_some(item.name.as_str()),
                item.short.as_deref(),
            ));
        };
        match self.follow(target, true) {
            Ok((None, short)) if item.kind == Kind::ReturnParameterMembership && item.has_name => {
                Ok((Some(item.name.as_str()), short))
            }
            Err(Error::Cycle) if self.bound_only => Ok((None, None)),
            pair => pair,
        }
    }

    pub(super) fn effective(&self, h: Handle) -> Result<Pair<'a>> {
        self.follow(h, false)
    }

    fn follow(&self, mut h: Handle, membership: bool) -> Result<Pair<'a>> {
        let mut visited = HashSet::new();
        loop {
            let item = self.batch.session.store.get(h)?;
            if item.kind.is_a(Kind::Membership) {
                return Ok((
                    self.batch.declared_name(h)?,
                    self.batch.declared_short_name(h)?,
                ));
            }
            if item.kind == Kind::ConjugatedPortDefinition {
                let name = self
                    .batch
                    .owning_relationship(h)
                    .map(|holder| &self.batch.session.store.nodes()[holder.slot()])
                    .filter(|m| {
                        m.kind.is_a(Kind::OwningMembership) && m.target == Some(h) && m.has_name
                    })
                    .map(|m| m.name.as_str());
                return Ok((name, item.short.as_deref()));
            }
            // Either declaration selects the pair. In particular a short-only
            // declaration does not inherit a long name from its general.
            if item.has_name || item.short.is_some() {
                return Ok((
                    item.has_name.then_some(item.name.as_str()),
                    item.short.as_deref(),
                ));
            }
            if !item.kind.is_a(Kind::Feature) {
                return Ok((None, None));
            }
            let source = match self.naming_feature_for(h, item.kind, membership) {
                Ok(Some(source)) => source,
                Ok(None) => return Ok((None, None)),
                Err(e) => return Err(e),
            };
            if !visited.insert(h) {
                return Err(Error::Cycle);
            }
            h = source;
        }
    }

    /// The feature supplying the name, even if a declaration overrides it.
    pub fn naming_feature(&self, feature: Handle) -> Result<Option<Handle>> {
        let node = self.batch.session.store.narrow(feature, Kind::Feature)?;
        self.naming_feature_for(feature, node.kind, false)
    }

    fn naming_feature_for(
        &self,
        feature: Handle,
        kind: Kind,
        membership: bool,
    ) -> Result<Option<Handle>> {
        let b = self.batch;
        let mut parameter = false;
        let mut rendering = None;
        if let Some(member) = b.parent(feature)? {
            let holder = b.kind(member)?;
            let variant = holder == Kind::VariantMembership && kind.is_a(Kind::Usage);
            let required = kind.naming_target(holder);
            if holder == Kind::ViewRenderingMembership {
                rendering = required;
            } else if variant || required.is_some() {
                let target = self.naming_reference(feature, variant, required, membership)?;
                if variant || target.is_some() {
                    return Ok(target);
                }
            }
            if holder.is_a(Kind::ParameterMembership) {
                parameter = b.session.store.get(member)?.target == Some(feature);
                if let Some(owner) = b.parent(member)? {
                    if b.kind(owner)? == Kind::InvocationExpression {
                        self.check_callee(owner)?;
                    }
                    if b.kind(owner)? == Kind::TransitionUsage
                        && kind == Kind::ReferenceUsage
                        && b.input_parameter(owner, 2)? == Some(feature)
                    {
                        return b.trigger_payload_parameter(owner);
                    }
                }
            }
        }
        for edge in b.related_children(feature, false) {
            let rel = b.session.store.get(edge)?;
            if rel.kind.is_a(Kind::Redefinition) && rel.source == Some(feature) {
                // Lookup takes an open redefinition for a member without a
                // name. As the feature's name it stays undecided.
                if self.bound_only && membership && rel.target.is_none() {
                    return Ok(None);
                }
                let target = rel.target.ok_or(Error::Pending)?;
                if !membership
                    && b.is_required(edge)?
                    && self.awaits_general(feature, Some(target))?
                {
                    return Err(Error::Pending);
                }
                return Ok(Some(target));
            }
        }
        // Binding needs the same name as the completed view. The rendering
        // role is already planned before member spellings stabilize.
        if let Some(expected) = rendering {
            let roles = b.session.role_redefinitions.get(&feature);
            let target = roles.and_then(|r| r.first()).copied();
            if !membership && self.awaits_general(feature, target)? {
                return Err(Error::Pending);
            }
            if target.is_some() {
                return Ok(target);
            }
            // Without a role, only a valid referencedRendering can
            // supply a provisional spelling (SysML 8.3.26).
            return self.naming_reference(feature, false, Some(expected), membership);
        }
        let role = self.planned_role(feature)?;
        // Lookup can still use a membership spelling. The corresponding
        // name must wait for its own missing role, or for a general that can
        // supply an earlier one.
        if !membership
            && (role.is_none()
                && parameter
                && b.completion_deferred(feature)
                && b.containing_document(feature)?.is_some()
                || self.awaits_general(feature, role)?)
        {
            return Err(Error::Pending);
        }
        Ok(role)
    }

    // An explicit name or redefinition does not need the model-wide plan.
    // Compute it on the first role lookup in a bound source graph.
    fn planned_role(&self, feature: Handle) -> Result<Option<Handle>> {
        let Some(roles) = self.implied else {
            return Ok(None);
        };
        let targets = roles
            .get_or_init(|| self.batch.naming_roles())
            .as_ref()
            .map_err(|&e| e)?;
        Ok(targets.get(&feature).copied())
    }

    fn naming_reference(
        &self,
        feature: Handle,
        variant: bool,
        required: Option<Kind>,
        membership: bool,
    ) -> Result<Option<Handle>> {
        let b = self.batch;
        for edge in b.related_children(feature, false) {
            let rel = b.session.store.get(edge)?;
            if !rel.kind.is_a(Kind::ReferenceSubsetting) {
                continue;
            }
            let Some(target) = rel.target else {
                return if self.bound_only && membership {
                    Ok(None)
                } else {
                    Err(Error::Pending)
                };
            };
            if let Some(expected) = required {
                let named = b.feature_target(target)?.ok_or(Error::Pending)?;
                if named != feature && b.kind(named)?.is_a(expected) {
                    return Ok(Some(named));
                }
            }
            // Variant names follow the reference itself, without navigating
            // to a chain's last feature.
            return Ok(variant.then_some(target));
        }
        Ok(None)
    }

    // A pending callee may still supply a parameter before a library default.
    fn check_callee(&self, invocation: Handle) -> Result<()> {
        for &id in self.batch.children(invocation)? {
            let m = self.batch.session.store.get(id)?;
            if m.kind.is_a(Kind::Membership) && !m.kind.is_a(Kind::FeatureMembership) {
                m.target.ok_or(Error::Pending)?;
                break;
            }
        }
        Ok(())
    }
}
