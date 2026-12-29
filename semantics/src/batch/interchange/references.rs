//! Reconstruct lexical bindings and project relationship ends.
use super::{Field, Kind};
use crate::batch::structure::{distinct, Side};
use crate::batch::{Batch, Site};
use crate::builder::{reference_route, Reference};
use crate::{Error, Handle, Result};
use std::collections::{HashMap, HashSet};
/// What the export says about one position beside its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place<T> {
    /// The text and the strict end tell its target.
    Implied,
    Open,
    At(T),
}

impl<T: Copy> Place<T> {
    pub(super) fn placed<U>(&self, element: impl Fn(T) -> Result<U>) -> Result<Place<U>> {
        Ok(match self {
            Self::Implied => Place::Implied,
            Self::Open => Place::Open,
            Self::At(target) => Place::At(element(*target)?),
        })
    }
}

/// The part of the participants that an end list holds. The first one is the
/// source and the others are targets.
pub fn end_list(participants: &[Option<Handle>], side: Side) -> &[Option<Handle>] {
    let (source, target) = participants.split_at(participants.len().min(1));
    match side {
        Side::Source => source,
        Side::Target => target,
    }
}

/// An answer that waits for a reference, as opposed to a malformed graph.
pub fn pending<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Pending | Error::Cycle) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The sites and supplied targets of each dependency end.
pub(super) type EndLists = HashMap<(Handle, Side), (Vec<usize>, Vec<Handle>)>;

fn side(root: Field) -> Result<Side> {
    match root {
        Field::Source => Ok(Side::Source),
        Field::Target => Ok(Side::Target),
        _ => Err(Error::Unsupported),
    }
}

/// Stored ends which may be empty because a spelling remains to be bound.
pub(super) fn open_ends(kinds: &[Kind], references: &[Reference]) -> HashSet<(usize, Field)> {
    references
        .iter()
        .filter_map(|r| {
            let index = r.owner.0 as usize;
            let route = reference_route(*kinds.get(index)?, r.field)?;
            (!route.computed).then_some((index, route.root))
        })
        .collect()
}

impl Batch {
    /// The source, then the distinct targets, with the open ends in place.
    /// A lenient call also leaves an end open if its types are pending. An
    /// unresolved general of a connector does not affect the ends that the
    /// connector declares itself.
    #[doc(hidden)]
    pub fn participants(
        &self,
        h: Handle,
        shorthand: &HashMap<Handle, Handle>,
        lenient: bool,
    ) -> Result<Vec<Option<Handle>>> {
        let association = self.kind(h)?.is_a(Kind::Association);
        if !lenient {
            return self.structural_ends(h, association, shorthand);
        }
        let ends = match pending(self.end_prefix(h, usize::MAX))? {
            Some(ends) => ends,
            None if association => return Ok(vec![None; 2]),
            None => self.owned_ends(h)?,
        };
        let mut related = Vec::new();
        for end in ends {
            let found = pending(self.end_participants(vec![end], association, shorthand))?;
            related.extend(found.unwrap_or(vec![None]));
        }
        Self::unique_targets(&mut related);
        Ok(related)
    }

    /// The text of a naming reference schedules lookups of an unnamed
    /// feature until the reference binds. Strict JSON has no such spelling,
    /// so derive it again for every membership whose name is still pending.
    /// Returns the spelling of each open naming reference by membership slot.
    pub(in crate::batch) fn restore_pending_names(&mut self) -> Result<HashMap<usize, String>> {
        let nodes = self.session.store.nodes();
        // A feature takes its name through a reference in preference to a
        // redefinition, through the first edge of either kind, and through the
        // last link of a referenced chain.
        let mut naming = HashMap::<Handle, (bool, usize, usize, Option<Handle>)>::new();
        // A settled element keeps the name that its own text gave it.
        let sites = self.sites.iter().enumerate();
        for (i, site) in sites.skip_while(|(_, site)| site.owner.slot() < self.settled) {
            let mut edge = site.owner;
            if site.field == Field::ChainingFeature {
                let Some(chain) = nodes[edge.slot()].parent else {
                    continue;
                };
                let Some(owner) = nodes[chain.slot()].parent else {
                    continue;
                };
                edge = owner;
            }
            let reference = nodes[edge.slot()].kind.is_a(Kind::ReferenceSubsetting);
            if !reference && site.field != Field::RedefinedFeature {
                continue;
            }
            // A moved edge can still relate the feature it came from.
            let relation = &nodes[edge.slot()];
            let Some(feature) = relation
                .parent
                .filter(|_| relation.parent == relation.source)
            else {
                continue;
            };
            let item = &nodes[feature.slot()];
            // A membership is named after its first element only.
            let member = |h: &Handle| nodes[h.slot()].target == Some(feature);
            let Some(holder) = item.parent.filter(member) else {
                continue;
            };
            let holder = nodes[holder.slot()].kind;
            // Any other owner keeps its own name.
            if !holder.is_a(Kind::OwningMembership)
                || item.has_name
                || item.short.is_some()
                || reference
                    && holder != Kind::VariantMembership
                    && item.kind.naming_target(holder).is_none()
            {
                continue;
            }
            // An edit can move an edge, so sites do not tell which is first.
            let Some(place) = item.children.iter().position(|&e| e == edge) else {
                continue;
            };
            let row = (reference, place, i, site.target);
            let replace = match naming.get(&feature) {
                None => true,
                // Later links of the same chain supersede earlier ones.
                Some(&(old, first, ..)) if old == reference => place <= first,
                Some(_) => reference,
            };
            if replace {
                naming.insert(feature, row);
            }
        }
        // Whether the naming features of each one lead to an open reference.
        let mut open = HashMap::<Handle, bool>::new();
        let mut names = HashMap::new();
        for (&feature, &(_, _, index, _)) in &naming {
            let mut path = Vec::new();
            let mut next = Some(feature);
            let pending = loop {
                let Some(h) = next else { break true };
                if let Some(&known) = open.get(&h) {
                    break known;
                }
                let Some(&(.., target)) = naming.get(&h) else {
                    break false;
                };
                // A cycle ends here without a name.
                open.insert(h, false);
                path.push(h);
                next = target;
            };
            if pending {
                open.extend(path.into_iter().map(|h| (h, true)));
                let member = nodes[feature.slot()].parent;
                let name = self.sites[index].path.parts.last();
                names.extend(member.map(|h| h.slot()).zip(name.cloned()));
            }
        }
        for (&slot, name) in &names {
            let node = &mut self.session.store.nodes_mut()[slot];
            node.has_name = true;
            node.name.clone_from(name);
        }
        Ok(names)
    }

    /// Whether the texts and the distinct targets of a dependency end do not
    /// tell what each position holds. They do if nothing is open or repeated,
    /// or if binding the texts again gives the same result.
    #[doc(hidden)]
    pub fn needs_places(&self, sites: &[usize], edge: Handle, field: Field) -> bool {
        let side = match field {
            Field::Client => Side::Source,
            Field::Supplier => Side::Target,
            _ => return false,
        };
        let own = || {
            let sites = sites.iter().map(|&i| &self.sites[i]);
            sites.filter(|site| site.field == field)
        };
        let mut targets = HashSet::new();
        if own().all(|site| site.target.is_some_and(|h| targets.insert(h))) {
            return false;
        }
        let tail = self.dependency_tails.get(&(edge, side));
        tail.is_some_and(|tail| !tail.is_empty())
            || own()
                .skip_while(|s| s.target.is_some())
                .any(|s| s.target.is_some())
            || own().any(|s| s.target.is_some() && !self.names_target(s))
    }

    /// Whether the text of this site finds the target it holds.
    pub(in crate::batch) fn names_target(&self, site: &Site) -> bool {
        let found = self.lookup(site).ok().flatten();
        found.map(|(target, _)| target) == site.target
    }

    /// Connect mounted sites to the supplied ends before binding. Lists are
    /// held back, since the strict field omits repeated and open positions.
    /// Those before the first are bound already. The places are those of the
    /// others. Returns an element whose place disagrees with its end.
    pub(super) fn attach_references(
        &mut self,
        first: usize,
        places: &[Place<Handle>],
    ) -> Result<std::result::Result<EndLists, usize>> {
        let mut lists = EndLists::new();
        for (index, site) in self.sites.iter_mut().enumerate().skip(first) {
            let node = &self.session.store.nodes()[site.owner.slot()];
            let route = reference_route(node.kind, site.field).ok_or(Error::Unsupported)?;
            let end = side(route.root)?;
            if route.many {
                let key = (site.owner, end);
                let (sites, _) = lists.entry(key).or_insert_with(|| {
                    let targets = self.dependency_tails.remove(&key);
                    (Vec::new(), targets.unwrap_or_default())
                });
                sites.push(index);
                continue;
            }
            site.target = end.stored(node);
            site.installed = site.target.and((!route.computed).then_some(route.root));
            if let Place::At(h) = places[index - first] {
                if site.target != Some(h) {
                    return Ok(Err(site.owner.slot()));
                }
                site.given = true;
            }
        }
        Ok(Ok(lists))
    }

    /// Dependencies supply neither names nor participants to other elements.
    pub(super) fn has_open_end(&self) -> bool {
        self.sites.iter().any(|site| {
            site.target.is_none() && !matches!(site.field, Field::Client | Field::Supplier)
        })
    }

    /// Recover which position holds each supplied target. Without places in
    /// the file, either binding the texts gave the same list, or it fills the
    /// positions from the first one on. See [Self::needs_places]. Returns a
    /// dependency whose places or texts disagree with its list. The places
    /// are those of the sites from the first one on.
    pub(super) fn attach_reference_lists(
        &mut self,
        lists: EndLists,
        first: usize,
        places: &[Place<Handle>],
    ) -> std::result::Result<(), usize> {
        for (&(edge, side), (sites, targets)) in &lists {
            let place = |&i: &usize| places.get(i - first).unwrap_or(&Place::Implied);
            let distinct_of = |chosen: &[Option<Handle>]| {
                let mut found = chosen.iter().copied().flatten().collect();
                distinct(&mut found);
                found
            };
            let placed = sites.iter().any(|i| *place(i) != Place::Implied);
            let chosen: Vec<_> = if placed {
                let target = |i| match place(i) {
                    Place::At(h) => Ok(Some(*h)),
                    Place::Open => Ok(None),
                    Place::Implied => Err(Error::Unsupported),
                };
                let chosen = sites.iter().map(target).collect::<Result<Vec<_>>>();
                chosen
                    .ok()
                    .filter(|chosen| targets.starts_with(&distinct_of(chosen)))
                    .ok_or(edge.slot())?
            } else {
                let bound: Vec<_> = sites.iter().map(|&i| self.sites[i].target).collect();
                if distinct_of(&bound).starts_with(targets) {
                    continue;
                }
                // With fewer targets than names, a text that finds one of
                // them at another position contradicts that order.
                let elsewhere = |(i, found): (usize, &Option<Handle>)| {
                    found.is_some_and(|h| targets.contains(&h)) && targets.get(i) != found.as_ref()
                };
                if targets.len() < sites.len() && bound.iter().enumerate().any(elsewhere) {
                    return Err(edge.slot());
                }
                (0..sites.len()).map(|i| targets.get(i).copied()).collect()
            };
            let tail = &targets[distinct_of(&chosen).len()..];
            if !tail.is_empty() {
                self.dependency_tails.insert((edge, side), tail.to_vec());
            }
            for (&i, target) in sites.iter().zip(chosen) {
                self.sites[i].target = target;
            }
        }
        // Binding ran before and knew only the texts. An edited element can have
        // lost the name that refers to it.
        self.unresolved &= self.sites.iter().any(|site| site.target.is_none());
        Ok(())
    }
}
