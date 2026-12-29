//! Resolve the qualified name of a redefined feature (KerML 8.2.3.5.1).
//! The basic process is repeated from each general of the owning type.
//! The owning type's own namespace takes no part (KerML 7.3.4.5).
use super::{changes::Changes, reference_route};
use super::{Batch, Error, Field, Handle, Kind, Result, Search, Site};
use crate::{lookup::Selection, Session, Visibility};
use std::collections::HashSet;

type Pair = (Handle, Handle);

impl Batch {
    // A declaration outside the owning type of the feature. An import or an
    // alias there can lead back to a sibling, which is no answer. The library
    // relies on what surrounds the owning type, so that comes before what
    // surrounds a general (KerML 8.2.3.5.1). A private member of the general
    // itself stays hidden (KerML 8.3.2.4.7).
    pub(super) fn redefined_outside(
        &self,
        feature: Handle,
        redefinition: Handle,
        key: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        // Something missing may yet supply the inherited name. An outer
        // declaration with the same spelling is no evidence that it is absent.
        // The redefinition itself is not missing in that sense.
        let owner = self.owning_type(feature)?;
        let start = match owner {
            Some(owner) => {
                self.require_settled_generals(owner, key, Some(redefinition))?;
                self.parent(owner)?
            }
            None => self.parent(feature)?,
        };
        let excluded = self.named_by_edge(redefinition, key)?;
        let found = self.search_outward(redefinition, start, key, excluded)?;
        let Some(owner) = owner else {
            return Ok(found);
        };
        if let Some((target, _)) = found {
            let sibling = self.owning_type(target)? == Some(owner);
            return Ok(found.filter(|_| !sibling));
        }
        for general in self.redefinition_generals(owner)? {
            let found = self.name_from_general(general, key, feature, owner, |_| ())?;
            if let Some((_, member)) = found {
                if self.parent(member)? != Some(general) {
                    return Ok(found);
                }
            }
        }
        Ok(None)
    }

    // A type that is a general of itself supplies its own members, like every
    // other general (KerML 8.2.3.5.1).
    pub(super) fn own_member_in_circle(
        &self,
        owner: Handle,
        key: &str,
        feature: Handle,
    ) -> Result<bool> {
        let mut declared = false;
        let index = self.session.names_in(owner);
        let named = index.as_deref().map(|i| i.candidates([key], false));
        for &id in named.as_deref().unwrap_or(self.children(owner)?) {
            let item = self.session.store.get(id)?;
            declared |= item.kind.is_a(Kind::Membership)
                && item.target != Some(feature)
                && self.session.member_names(item, item.target)?.contains(&key);
        }
        if !declared {
            return Ok(false);
        }
        let mut todo = self.session.inheritance_generals(owner)?;
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if h == owner {
                return Ok(true);
            }
            if seen.insert(h) {
                todo.extend(self.session.inheritance_generals(h)?);
            }
        }
        Ok(false)
    }

    // A named input redefines a parameter. Before completion the invocation
    // has no typing edge yet (KerML 8.4.4.8), so use its instantiated type.
    fn argument_general(&self, site: &Site, owner: Handle) -> Result<Option<Handle>> {
        if self.kind(owner)?.is_a(Kind::InvocationExpression) {
            return Ok(self.argument_scope(site.owner)?.map(|(_, callee)| callee));
        }
        Ok(None)
    }

    pub(super) fn qualified_redefinition(
        &self,
        site: &Site,
        head: &str,
        tail: &[String],
    ) -> Result<Option<Pair>> {
        let feature = self.parent(site.owner)?;
        let owner = match feature {
            Some(h) => self.owning_type(h)?,
            None => None,
        };
        // A flow end introduces a reference usage for the endpoint.
        // Its qualifier is written in the surrounding flow context, even
        // when library defaults supply an implicit general for the end.
        let owner = match owner {
            Some(h) if self.kind(h)? == Kind::FlowEnd => None,
            owner => owner,
        };
        if let (Some(feature), Some(owner)) = (feature, owner) {
            if let Some(general) = self.argument_general(site, owner)? {
                return match self.name_from_general(general, head, feature, owner, |_| ())? {
                    Some(found) => self.qualify(found, tail, Some(site)),
                    None => Ok(None),
                };
            }
        }
        let (Some(feature), Some(owner), Ok(None)) =
            (feature, owner, self.argument_scope(site.owner))
        else {
            return match self.lexical(site, head)? {
                Some(found) => self.qualify(found, tail, Some(site)),
                None => Ok(None),
            };
        };

        let generals = self.redefinition_generals(owner)?;
        let mut named = false;
        for &general in &generals {
            // As for a simple name, a general without a target does not hide
            // the others. It only prevents the outer fallback below.
            let search = self.name_from_general(general, head, feature, owner, |_| ());
            let Some(found) = search? else {
                continue;
            };
            named = true;
            if let Some(found) = self.qualify(found, tail, Some(site))? {
                if self.kind(found.0)?.is_a(site.expected) {
                    return Ok(Some(found));
                }
            }
        }
        if named {
            // A qualifier found from a general is not replaced by an outer
            // namespace of the same name.
            return Ok(None);
        }
        // A qualifier at the declaration can rename a general or name
        // the redefining context itself. With no explicit general, retain
        // the target for validation of the missing specialization.
        if self.lacks_supplier(owner, head, true, None)? {
            return Err(Error::Pending);
        }
        let next = self.parent(owner)?;
        let mut found = self.search_outward(feature, next, head, Some(feature))?;
        for (i, key) in tail.iter().enumerate() {
            let Some(qualifier) = found else {
                return Ok(None);
            };
            if generals.is_empty() || qualifier.0 == owner || generals.contains(&qualifier.0) {
                return self.qualify(qualifier, &tail[i..], Some(site));
            }
            found = self.qualify(qualifier, std::slice::from_ref(key), Some(site))?;
        }
        Ok(None)
    }

    pub(in crate::batch) fn redefinition_generals(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut generals = Vec::new();
        for &id in self.children(owner)? {
            let edge = self.session.store.get(id)?;
            if !edge.owned_as_related
                && edge.kind.is_a(Kind::Specialization)
                && edge.source.is_none_or(|s| s == owner)
            {
                generals.extend(edge.target);
            }
        }
        // Conjugated and implied generals have no such edge while binding.
        for general in self.session.inheritance_generals(owner)? {
            if !generals.contains(&general) {
                generals.push(general);
            }
        }
        Ok(generals)
    }

    /// The scopes that the search for this bound qualifier passed without
    /// finding it, from the first general to the one that supplied the target.
    pub(super) fn scopes_before_redefinition(&self, site: &Site) -> Result<Vec<Handle>> {
        let mut scopes = Vec::new();
        let Some((head, tail)) = site.path.parts.split_first() else {
            return Ok(scopes);
        };
        let Some(feature) = self.parent(site.owner)? else {
            return Ok(scopes);
        };
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(scopes);
        };
        let generals = match self.argument_general(site, owner)? {
            Some(general) => vec![general],
            None => self.redefinition_generals(owner)?,
        };
        for general in generals {
            let search =
                self.name_from_general(general, head, feature, owner, |s| scopes.push(s))?;
            if let Some(found) = search {
                let target = self.qualify(found, tail, Some(site))?;
                if target.is_some_and(|(h, _)| site.target == Some(h)) {
                    break;
                }
            }
        }
        Ok(scopes)
    }

    // Full resolution relative to a general (KerML 8.2.3.5.4). Going outward it
    // passes the owning type, which is searched only as a general of its own. A
    // missing general of a scope may yet supply the name and hide the outer
    // one, as for every other name.
    pub(in crate::batch) fn name_from_general(
        &self,
        general: Handle,
        key: &str,
        feature: Handle,
        owner: Handle,
        mut passed: impl FnMut(Handle),
    ) -> Result<Option<Pair>> {
        let mut next = Some(general);
        while let Some(scope) = next {
            next = self.owner_through(scope, Kind::OwningMembership, Kind::Namespace);
            if scope == owner && scope != general {
                continue;
            }
            match self.local(scope, key, Search::Lexical, Some(feature))? {
                None => {
                    passed(scope);
                    continue;
                }
                Some(pair) if pair.0 != feature => return Ok(Some(pair)),
                Some(_) => {}
            }
            let found = self.member_except(scope, key, feature)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        self.global(Some(general), key)
    }

    // The next member of that name, where the first one is the redefining
    // feature. A miss is definite if all inputs are known.
    fn member_except(&self, scope: Handle, key: &str, feature: Handle) -> Result<Option<Pair>> {
        // A private member can suppress an imported one, even under an
        // alternate spelling. Apply normal eligibility before visibility.
        let mut candidates = self.session.local_rows(scope, key, false, Some(self))?;
        candidates.retain(|row| row.target != Some(feature));
        match Session::select_key(candidates, key, false)? {
            Selection::Bound(target, member) => {
                if self.parent(member)? != Some(scope) {
                    self.require_settled_generals(scope, key, None)?;
                }
                self.check_member_name(member, target, key)
            }
            Selection::Missing => {
                self.require_settled_generals(scope, key, None)?;
                Ok(None)
            }
            Selection::Deferred(_) | Selection::Pending(_) => Err(Error::Pending),
        }
    }

    // Whether something missing can still give this type a member of that name.
    pub(super) fn require_settled_generals(
        &self,
        scope: Handle,
        key: &str,
        except: Option<Handle>,
    ) -> Result<()> {
        if !self.kind(scope)?.is_a(Kind::Type) {
            return Ok(());
        }
        // Only outstanding inputs matter here. A lookup miss does not
        // require constructing or masking the inherited membership list.
        let mut todo = vec![scope];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if seen.insert(h) {
                if self.lacks_supplier(h, key, h == scope, except)? {
                    return Err(Error::Pending);
                }
                todo.extend(self.session.inheritance_generals(h)?);
            }
        }
        Ok(())
    }

    // Whether this type itself lacks a supertype or an import, or takes its
    // members from a value whose name is missing. A private import supplies
    // nothing to the types that inherit from this one.
    fn lacks_supplier(
        &self,
        h: Handle,
        key: &str,
        private: bool,
        except: Option<Handle>,
    ) -> Result<bool> {
        for &id in self.children(h)?.iter().filter(|&&id| except != Some(id)) {
            let edge = self.session.store.get(id)?;
            let open = if edge.kind == Kind::FeatureValue {
                self.names_missing_value(h, edge.target)?
            } else if edge.kind.is_a(Kind::Import) {
                edge.target.is_none()
                    && (private || edge.visibility != Visibility::Private)
                    && self
                        .sites_of(id)
                        .all(|(_, site)| self.may_import(site, key))
            } else {
                self.missing_general(id)? == Some(h)
            };
            if open {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // A later declaration can redefine a feature that was visible through
    // another parent during the first pass. Do not mask the candidate with
    // the very edge being resolved. A repeated choice signals a cycle.
    pub(super) fn recheck_redefinitions(
        &mut self,
        changed_sites: &[usize],
        pending: &mut Vec<usize>,
    ) -> Result<()> {
        let mut seen = HashSet::new();
        let indices: Vec<_> = changed_sites
            .iter()
            .copied()
            .filter(|&i| {
                let s = &self.sites[i];
                s.field == Field::RedefinedFeature && !s.path.global && s.path.parts.len() == 1
            })
            .collect();
        let mut affected = None;
        loop {
            let mut changes = Changes::default();
            let round = self.round(&indices)?;
            for (n, &i) in indices.iter().enumerate() {
                if let Some(reach) = &affected {
                    if !self.needs_recheck(i, reach)? {
                        continue;
                    }
                }
                let site = &self.sites[i];
                let Some(old) = site.target else { continue };
                let edge = site.owner;
                let route =
                    reference_route(self.kind(edge)?, site.field).ok_or(Error::Unsupported)?;
                let candidate = match &round {
                    Some(round) => round[n],
                    None => self.candidate(i)?,
                };
                let Some(pair) = candidate else {
                    continue;
                };
                if pair.0 == old {
                    continue;
                }
                self.sites[i].set_target(None);
                self.session.store.nodes_mut()[edge.slot()].target = None;
                if seen.insert((i, old)) && !self.write(i, pair, route)? {
                    pending.push(i);
                }
                let new = self.sites[i].target.unwrap_or(old);
                changes.sites.extend([(i, old), (i, new)]);
                affected = None;
            }
            if changes.sites.is_empty() {
                return Ok(());
            }
            // Keep the results that these changes cannot reach. A further
            // change ends that shortcut.
            affected = self.reached_by(changes)?;
        }
    }
}
