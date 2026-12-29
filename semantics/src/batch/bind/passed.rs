//! Names found outside a type or namespace that lacks something which could
//! have supplied them. The nearest scope with a member of that name decides
//! (KerML 8.2.3.5), so another answer is possible until the general is known.
use super::{Batch, Field, Search, Site};
use crate::{Error, Handle, Kind, Result, Visibility};
use std::collections::HashMap;
use std::sync::Arc;

/// Found by each binding and kept until the next edit.
pub(in crate::batch) type PassedNames = HashMap<Handle, usize>;

/// A scope, the only name that is missing there or None for any, the index of
/// the unresolved reference and whether others can read the name from there.
type Missing<'a> = (Handle, Option<&'a String>, usize, bool);

impl Batch {
    /// Bound references, by owner, with the index of the unresolved general
    /// or named import they passed. A wildcard import can supply any name and
    /// is left to its own report. A redefined feature never leaves the
    /// generals, but its qualifier can be found outside them.
    ///
    /// The lookups here can evaluate the filter of an import, which asks for
    /// these names. Until all are found there are none, so that a filter
    /// selects what it selected when the names were bound, in any order.
    pub(super) fn find_passed_names(&self) -> Result<PassedNames> {
        let mut passed = HashMap::new();
        let mut open = Vec::new();
        for (index, site) in self.sites.iter().enumerate() {
            if site.target.is_some() {
                continue;
            }
            if site.field == Field::ImportedMembership {
                let scope = self.import_namespace(site.owner);
                let private = self.session.store.get(site.owner)?.visibility == Visibility::Private;
                open.extend(scope.map(|h| (h, site.path.parts.last(), index, !private)));
            }
            for h in self.types_left_open(site.owner)? {
                open.push((h, None, index, true));
            }
        }
        if open.is_empty() {
            return Ok(passed);
        }
        let open = self.reaching(open)?;
        let missing = |scope: Handle, head: &String| {
            let known = open.get(&scope).into_iter().flatten();
            let known = known.filter(|(_, key, ..)| key.is_none_or(|key| key == head));
            known.min_by_key(|(_, key, ..)| key.is_some()).map(|m| m.2)
        };
        let passes = |site: &Site| -> Result<Option<usize>> {
            let Some(head) = site.path.parts.first() else {
                return Ok(None);
            };
            if site.path.global {
                return Ok(None);
            }
            if site.field == Field::RedefinedFeature {
                if site.path.parts.len() == 1 {
                    return Ok(None);
                }
                let scopes = match self.scopes_before_redefinition(site) {
                    Err(Error::Pending | Error::Cycle) => return Ok(None),
                    scopes => scopes?,
                };
                return Ok(scopes.into_iter().find_map(|h| missing(h, head)));
            }
            let edge = self.context_edge(site)?;
            let Some(subject) = self.parent(edge)? else {
                return Ok(None);
            };
            let mut next = self.lexical_start(self.kind(edge)?, subject)?;
            if !self.lies_below(next, |h| open.contains_key(&h))? {
                return Ok(None);
            }
            // A name behind a dot is a member of what precedes it and passes no
            // scope. After an edit the name before the dot can be open while this
            // one keeps its target.
            match self.chain_receiver(site) {
                Ok(None) => (),
                Ok(Some(_)) | Err(Error::Pending | Error::Cycle) => return Ok(None),
                Err(error) => return Err(error),
            }
            let mut excluded = self.named_by_edge(edge, head)?;
            while let Some(scope) = self.next_scope(&mut next, &mut excluded)? {
                match self.local_except(scope, head, Search::Lexical, excluded) {
                    Ok(None) => (),
                    Ok(_) | Err(Error::Pending | Error::Cycle) => break,
                    Err(error) => return Err(error),
                }
                if let Some(index) = missing(scope, head) {
                    return Ok(Some(index));
                }
            }
            Ok(None)
        };
        let bound = |s: &&Site| s.target.is_some() && s.owner.slot() >= self.settled;
        for site in self.sites.iter().filter(bound) {
            let mut found = passes(site)?;
            if found.is_some() && self.leads_to_target(site) == Ok(false) {
                let site = self.named_after_target(site)?;
                found = site.map_or(Ok(None), |site| passes(&site))?;
            }
            passed.extend(found.map(|index| (site.owner, index)));
        }
        Ok(passed)
    }

    // False if an edit gave the reference an element that its text does not
    // name.
    fn leads_to_target(&self, site: &Site) -> Result<bool> {
        let found = self.lookup(site)?;
        Ok(found.is_some_and(|(h, member)| [Some(h), Some(member)].contains(&site.target)))
    }

    // The same reference with the name that its element has now. A qualifier
    // stays if it still leads there.
    fn named_after_target(&self, site: &Site) -> Result<Option<Site>> {
        let mut site = site.clone();
        let mut next = site.target;
        for i in (0..site.path.parts.len()).rev() {
            let Some(h) = next else { return Ok(None) };
            let member = match self.kind(h)?.is_a(Kind::Membership) {
                true => Some(h),
                false => self.owning_relationship(h),
            };
            let Some(member) = member else {
                return Ok(None);
            };
            let node = self.session.store.get(member)?;
            let names = self.session.member_names(node, node.target)?;
            let Some(name) = names.into_iter().find(|name| !name.is_empty()) else {
                return Ok(None);
            };
            Arc::make_mut(&mut site.path).parts[i] = name.to_owned();
            if self.leads_to_target(&site) == Ok(true) {
                break;
            }
            next = self.parent(member)?;
        }
        Ok(Some(site))
    }

    fn lies_below(&self, mut next: Option<Handle>, found: impl Fn(Handle) -> bool) -> Result<bool> {
        while let Some(h) = next {
            if found(h) {
                return Ok(true);
            }
            next = self.parent(h)?;
        }
        Ok(false)
    }

    /// The types that this unresolved name leaves without a supertype, also the
    /// feature that takes one from its value.
    pub(in crate::batch) fn types_left_open(&self, edge: Handle) -> Result<Vec<Handle>> {
        let mut types = Vec::from_iter(self.missing_general(edge)?);
        if let Some(feature) = self.valued_by(edge)? {
            for value in self.owned_relationships(feature, Kind::FeatureValue) {
                let target = self.session.store.get(value)?.target;
                if self.names_missing_value(feature, target)? {
                    types.push(feature);
                }
            }
        }
        Ok(types)
    }

    // What a scope lacks is also missing where its members are inherited or
    // imported. Nothing leaves a namespace again that it imports privately.
    fn reaching<'a>(
        &self,
        mut todo: Vec<Missing<'a>>,
    ) -> Result<HashMap<Handle, Vec<Missing<'a>>>> {
        let mut readers: HashMap<Handle, Vec<(Handle, bool)>> = HashMap::new();
        for slot in 0..self.session.store.nodes().len() {
            if self.session.store.nodes()[slot].kind.is_a(Kind::Type) {
                let h = self.session.store.at(slot)?;
                for general in self.session.inheritance_generals(h)? {
                    readers.entry(general).or_default().push((h, true));
                }
            }
        }
        for scope in &self.session.scopes {
            for import in scope.imports.iter().filter(|i| i.resolved.is_none()) {
                let again = import.visibility != Visibility::Private;
                readers
                    .entry(import.source)
                    .or_default()
                    .push((scope.owner, again));
            }
        }
        let mut open: HashMap<Handle, Vec<Missing>> = HashMap::new();
        // The first name of the text comes first.
        todo.reverse();
        while let Some(missing) = todo.pop() {
            let (scope, key, index, passes) = missing;
            let known = open.entry(scope).or_default();
            if known
                .iter()
                .any(|k| (k.1.is_none() || k.1 == key) && (k.3 || !passes))
            {
                continue;
            }
            known.push(missing);
            if passes {
                let readers = readers.get(&scope).into_iter().flatten();
                todo.extend(readers.map(|&(reader, again)| (reader, key, index, again)));
            }
        }
        Ok(open)
    }
}
