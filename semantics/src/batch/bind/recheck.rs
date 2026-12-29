//! Look references up again after a late target.
use super::{schedule::Schedule, Batch, Error, Field, Handle, Kind, Result};
use crate::inheritance::Aliases;
use crate::sources;
use std::collections::HashSet;

// Only a full sweep justifies launching workers. A narrowed sweep can
// examine many indices but actually look up only a handful of them.
const CHUNK: usize = 128;
const MIN_RUN: usize = 8 * CHUNK;

pub(super) struct Sweep<'a> {
    remaining: &'a [usize],
    confirmed: usize,
}

impl<'a> Sweep<'a> {
    pub(super) fn new(model: &Batch, indices: &'a [usize], full: bool) -> Self {
        // Once bound, import filters can evaluate against the graph.
        let confirmed = if full && !model.bound && indices.len() >= MIN_RUN {
            model.confirmed_prefix(indices)
        } else {
            0
        };
        Self {
            remaining: indices,
            confirmed,
        }
    }

    pub(super) fn next(&mut self, model: &Batch) -> Option<usize> {
        while let Some((&i, rest)) = self.remaining.split_first() {
            self.remaining = rest;
            if self.confirmed == 0 {
                return Some(i);
            }
            self.confirmed -= 1;
            // still_bound temporarily removes imports and redefinitions,
            // restoring them before the next lookup. Check them in order.
            if model.mutable_lookup(i) {
                return Some(i);
            }
        }
        None
    }

    // Only an actual revision can invalidate subsequent confirmations.
    pub(super) fn revised(&mut self) {
        self.confirmed = 0;
    }
}

impl Batch {
    fn mutable_lookup(&self, i: usize) -> bool {
        let site = &self.sites[i];
        site.field == Field::RedefinedFeature
            || self.session.store.nodes()[site.owner.slot()]
                .kind
                .is_a(Kind::Import)
    }

    fn confirmed_prefix(&self, indices: &[usize]) -> usize {
        let threads = sources::available(self.threads);
        let mut ordinary = indices
            .iter()
            .filter(|&&i| self.sites[i].target.is_some() && !self.mutable_lookup(i));
        if threads == 1 || ordinary.nth(MIN_RUN - 1).is_none() {
            return 0;
        }
        let schedule = Schedule::new(self, indices);
        let mismatches = sources::collect(
            schedule.chunks(CHUNK),
            threads,
            || (),
            |(), chunk| {
                chunk.iter().copied().find(|&position| {
                    let i = indices[position];
                    let site = &self.sites[i];
                    let Some(old) = site.target else { return false };
                    !self.mutable_lookup(i)
                        && !matches!(self.provisional(site), Ok(Some((target, _))) if target == old)
                })
            },
        );
        // Each chunk is ordered, but the scheduler can run later chunks first.
        // Replay the earliest mismatch or error and its entire suffix serially.
        mismatches
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(indices.len())
    }
}

impl Batch {
    // A general, import or chain that had to wait for another reference binds
    // after the names below it were looked up. Some of them may have found an
    // outer or a default member instead. Look again at every reference with a
    // name that the late target supplies, and at the users of those that move.
    pub(super) fn recheck_late(
        &mut self,
        groups: &[Vec<usize>],
        mut late: Vec<usize>,
        mut pending: Vec<usize>,
    ) -> Result<Vec<usize>> {
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        loop {
            late.retain(|&i| {
                let target = self.sites[i].target;
                target.is_some_and(|t| seen.insert((i, t)))
            });
            if late.is_empty() {
                return Ok(pending);
            }
            if all.is_empty() {
                all = groups.concat();
            }
            // Only features declared below the reference take a position from it.
            if self.any_declares_features(&late)? {
                self.refresh_roles()?;
            }
            self.refresh_member_names()?;
            let old: Vec<_> = all.iter().map(|&i| self.sites[i].target).collect();
            pending = if let Some(names) = self.supplied_names(&late)? {
                late.clear();
                late.extend(all.iter().copied().filter(|&i| {
                    let path = &self.sites[i].path;
                    path.parts.iter().any(|name| names.contains(name))
                }));
                self.stabilize(&late, pending, false, &mut None)?
            } else {
                self.stabilize(&all, pending, false, &mut None)?
            };
            late.clear();
            for (&i, &target) in all.iter().zip(&old) {
                if self.sites[i].target != target {
                    late.push(i);
                }
            }
        }
    }

    // A reference withdrawn twice is given up while others still move. Look
    // again at what is open with all the others in place. An answer that
    // rests on itself is no answer.
    pub(super) fn settle_open(&mut self, groups: &[Vec<usize>]) -> Result<Vec<usize>> {
        let all = groups.concat();
        let unbound = |batch: &Self| -> Vec<usize> {
            let open = |i: &usize| batch.sites[*i].target.is_none();
            all.iter().copied().filter(open).collect()
        };
        let mut open = unbound(self);
        let mut count = usize::MAX;
        while !open.is_empty() && open.len() < count {
            count = open.len();
            let mut checked = self.settle(open)?.len() == count;
            while !checked {
                let mut failed = Vec::new();
                for &i in &all {
                    if let Some(target) = self.sites[i].target {
                        if !self.still_bound(i, target)? {
                            failed.push(i);
                        }
                    }
                }
                checked = failed.is_empty();
                self.rounds.refuted |= !checked;
                for i in failed {
                    self.unbind(i)?;
                }
            }
            open = unbound(self);
        }
        Ok(open)
    }

    fn any_declares_features(&self, sites: &[usize]) -> Result<bool> {
        for &i in sites {
            let Some(owner) = self.parent(self.sites[i].owner)? else {
                continue;
            };
            for &id in self.children(owner)? {
                if self.kind(id)?.is_a(Kind::FeatureMembership) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // The names that these references make available where they stand. None if
    // they cannot be listed. A name that turns out to be hidden there only adds
    // a lookup, so read each general once and leave the masking out.
    fn supplied_names(&self, sites: &[usize]) -> Result<Option<HashSet<String>>> {
        let mut names = HashSet::new();
        let mut todo = Vec::new();
        for &i in sites {
            let Some(target) = self.sites[i].target else {
                continue;
            };
            if !self.kind(target)?.is_a(Kind::Type) {
                return Ok(None);
            }
            // An unnamed feature takes the name of what it redefines.
            if let Some(member) = self.parent(target)? {
                self.add_names(member, &mut names)?;
            }
            todo.push(target);
        }
        let mut seen = HashSet::new();
        while let Some(general) = todo.pop() {
            if !seen.insert(general) {
                continue;
            }
            // An import can pass on members from anywhere.
            if self.session.has_inheritable_imports(general) {
                match self
                    .session
                    .inheritable_members(general, Aliases::Open(None))
                {
                    Ok(members) => {
                        for (member, _) in members {
                            self.add_names(member, &mut names)?;
                        }
                    }
                    Err(Error::Cycle | Error::Pending | Error::Missing) => return Ok(None),
                    Err(error) => return Err(error),
                }
            }
            for &member in self.children(general)? {
                let item = self.session.store.get(member)?;
                if item.kind.is_a(Kind::Membership) && item.visibility != crate::Visibility::Private
                {
                    self.add_names(member, &mut names)?;
                }
            }
            // This reads the relationships of one type. An open name is left out
            // and `seen` ends a circle, so neither is an error here.
            todo.extend(self.session.inheritance_generals(general)?);
        }
        Ok(Some(names))
    }

    fn add_names(&self, member: Handle, names: &mut HashSet<String>) -> Result<()> {
        let item = self.session.store.get(member)?;
        for name in self.session.member_names(item, item.target)? {
            if !names.contains(name) {
                names.insert(name.to_owned());
            }
        }
        Ok(())
    }

    // Before binding generals, remember imports and aliases that are
    // unresolved or can be shadowed by a newly inherited member.
    pub(super) fn inherited_names(&self, names: &[usize]) -> Result<Vec<usize>> {
        let exposed = |i: usize| {
            let site = &self.sites[i];
            let id = site.target?;
            if site.field == Field::ImportedMembership {
                self.session.store.nodes()[id.slot()].target
            } else {
                Some(id)
            }
        };
        let include_all = self
            .session
            .scopes
            .iter()
            .any(|s| s.imports.iter().any(|i| i.include_all));
        let mut inherited = HashSet::new();
        for &i in names {
            // A newly bound import can replace an unrelated outer spelling.
            let Some(target) = exposed(i) else {
                return Ok(names.to_vec());
            };
            let site = &self.sites[i];
            let wildcard = site.field == Field::ImportedNamespace;
            // Inheritance can add a member exported from a type, or hide
            // any member imported into it. Neither the old nor the new
            // member is identified by the import's namespace target.
            if self.flag(site.owner, Field::IsRecursive)
                || (wildcard && self.kind(target)?.is_a(Kind::Type))
            {
                return Ok(names.to_vec());
            }
            let mut owner = self.parent(site.owner)?;
            while let Some(h) = owner {
                if self.kind(h)?.is_a(Kind::Type) {
                    if wildcard
                        && (include_all
                            || self.session.store.get(site.owner)?.visibility
                                == crate::Visibility::Public)
                    {
                        return Ok(names.to_vec());
                    }
                    inherited.insert(target);
                    break;
                }
                owner = self.parent(h)?;
            }
        }
        // Include reexports in other packages that can sustain the same choice.
        Ok(names
            .iter()
            .copied()
            .filter(|&i| exposed(i).is_some_and(|t| inherited.contains(&t)))
            .collect())
    }

    // Reexports can otherwise keep each other bound after a redefinition
    // hides the only source. Rebuild the group from remaining declarations
    // before revisiting its users.
    pub(super) fn retry_names(
        &mut self,
        names: Vec<usize>,
        pending: &mut Vec<usize>,
    ) -> Result<bool> {
        let mut old = Vec::new();
        for i in names {
            let edge = self.sites[i].owner;
            let Some(target) = self.sites[i].target else {
                continue;
            };
            self.unbind(i)?;
            self.session.store.nodes_mut()[edge.slot()].target = None;
            old.push((i, target));
        }
        if old.is_empty() {
            return Ok(false);
        }
        pending.extend(self.settle(old.iter().map(|&(i, _)| i).collect())?);
        Ok(old.iter().any(|&(i, t)| self.sites[i].target != Some(t)))
    }

    fn take_import(&mut self, edge: Handle) -> Result<(usize, usize, crate::Import)> {
        let owner = self.import_namespace(edge).ok_or(Error::Missing)?;
        let scope = *self.session.scope_index.get(&owner).ok_or(Error::Missing)?;
        let imports = &mut self.session.scopes[scope].imports;
        let at = imports
            .iter()
            .position(|imp| imp.edge == edge)
            .ok_or(Error::Missing)?;
        Ok((scope, at, imports.remove(at)))
    }

    // An import that loses its target also loses its lookup entry, as well as
    // any scope created only for it.
    pub(super) fn unbind(&mut self, i: usize) -> Result<()> {
        let edge = self.sites[i].owner;
        if self.kind(edge)?.is_a(Kind::Import) {
            let (scope, _, _) = self.take_import(edge)?;
            self.retire_empty_scope(scope)?;
        }
        self.withdraw(i);
        Ok(())
    }

    fn retire_empty_scope(&mut self, scope: usize) -> Result<()> {
        let owner = self.session.scopes[scope].owner;
        if self.session.scopes[scope].imports.is_empty() {
            self.session.scope_index.remove(&owner);
            self.session.scopes.swap_remove(scope);
            if let Some(moved) = self.session.scopes.get(scope) {
                self.session.scope_index.insert(moved.owner, scope);
            }
        }
        Ok(())
    }

    // An import cannot supply its own qualifier.
    pub(super) fn still_bound(&mut self, i: usize, old: Handle) -> Result<bool> {
        let edge = self.sites[i].owner;
        let node = self.session.store.get(edge)?;
        let saved = if node.kind.is_a(Kind::Import) {
            Some(self.take_import(edge)?)
        } else {
            None
        };
        let selected = self.candidate(i).map(|pair| {
            pair.map(|(element, membership)| {
                if self.sites[i].field == Field::ImportedMembership {
                    membership
                } else {
                    element
                }
            }) == Some(old)
        });
        if let Some((scope, at, import)) = saved {
            self.session.scopes[scope].imports.insert(at, import);
        }
        selected
    }

    // A member with a scope of its own. A chain owned by a relationship or an
    // expression is only an endpoint.
    pub(super) fn declared_feature(&self, feature: Handle) -> bool {
        let nodes = self.session.store.nodes();
        let Some(member) = self.owning_relationship(feature) else {
            return false;
        };
        let member = &nodes[member.slot()];
        member.kind.is_a(Kind::FeatureMembership)
            || member.kind.is_a(Kind::OwningMembership)
                && member.parent.is_some_and(|h| {
                    let owner = nodes[h.slot()].kind;
                    !owner.is_a(Kind::Expression) && owner != Kind::TransitionUsage
                })
    }
}

#[cfg(test)]
mod tests {
    use super::{Batch, Sweep, CHUNK, MIN_RUN};

    #[test]
    fn only_a_revision_discards_confirmations_past_an_import() {
        let mut model = Batch::parse(
            "test.sysml",
            "package P { part def A; } package Q { private import P::*; part a : A; }",
        )
        .unwrap();
        model.set_threads(2);
        let import = model
            .sites
            .iter()
            .position(|s| s.field == super::Field::ImportedNamespace)
            .unwrap();
        let ordinary = model.sites.iter().position(|s| s.text == "A").unwrap();
        let mut indices = vec![ordinary; MIN_RUN + 1];
        indices[CHUNK] = import;
        // A bound graph may evaluate filters, so the first lookup stays serial.
        assert_eq!(
            Sweep::new(&model, &indices, true).next(&model),
            Some(ordinary)
        );
        model.bound = false;
        let mut sweep = Sweep::new(&model, &indices, true);
        assert_eq!(sweep.next(&model), Some(import));
        assert!(model
            .still_bound(import, model.sites[import].target.unwrap())
            .unwrap());
        assert_eq!(sweep.next(&model), None);

        let mut sweep = Sweep::new(&model, &indices, true);
        assert_eq!(sweep.next(&model), Some(import));
        sweep.revised();
        assert_eq!(sweep.next(&model), Some(ordinary));
    }

    #[test]
    fn replay_from_the_first_changed_target_in_order() {
        let mut model = Batch::parse(
            "test.sysml",
            "package Test {part def A; part def B; part a : A; part b : B;}",
        )
        .unwrap();
        model.bound = false;
        model.set_threads(2);
        let mut indices = vec![0; MIN_RUN];
        indices[CHUNK + 1] = 1;
        indices[3 * CHUNK] = 1;
        assert_eq!(Sweep::new(&model, &indices, true).next(&model), None);

        // A stale target in each of two chunks. The first revision may
        // change even the lookup immediately following it.
        assert_ne!(model.sites[0].target, model.sites[1].target);
        model.sites[1].target = model.sites[0].target;
        let mut sweep = Sweep::new(&model, &indices, true);
        assert_eq!(sweep.next(&model), Some(1));
        assert_eq!(sweep.next(&model), Some(0));
        assert_eq!(sweep.remaining, &indices[CHUNK + 3..]);

        assert_eq!(Sweep::new(&model, &indices, false).next(&model), Some(0));
        model.set_threads(1);
        assert_eq!(Sweep::new(&model, &indices, true).next(&model), Some(0));
    }
}
