//! The name to correct when an answer is pending.
use super::{Batch, Site};
use crate::{Handle, Kind, Result};
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};

impl Batch {
    /// The text of a missing name that keeps answers of this element open.
    pub fn missing_name(&self, element: Handle) -> Result<Option<&str>> {
        let found = self.missing_references(&[element])?;
        Ok(found[0].map(|index| self.sites[index].text.as_str()))
    }

    /// For each element a missing name that keeps its answers open, as an
    /// index in [Batch::references]. Its own names and those of its generals
    /// come first, then a name inside it, then the same for the types to which
    /// it refers, the names of the types that contain it, and last the nearest
    /// one behind what it refers to.
    pub fn missing_references(&self, elements: &[Handle]) -> Result<Vec<Option<usize>>> {
        self.require_bound()?;
        let missing = self.missing_names()?;
        if missing.is_empty() {
            return Ok(vec![None; elements.len()]);
        }
        let inside = RefCell::new(HashMap::new());
        let own = |h: Handle| match self.missing_above(h, &missing, false, None)? {
            Some(index) => Ok(Some(index)),
            None => self.missing_inside(h, &mut inside.borrow_mut()),
        };
        let search = |&element: &Handle| {
            if let Some(index) = own(element)? {
                return Ok(Some(index));
            }
            let mut inside = vec![element];
            while let Some(h) = inside.pop() {
                if let Some(target) = self.session.store.get(h)?.target {
                    if self.kind(target)?.is_a(Kind::Type) {
                        if let Some(index) = own(target)? {
                            return Ok(Some(index));
                        }
                    }
                }
                inside.extend(self.children(h)?);
            }
            match self.missing_around(element, &missing, None)? {
                Some(index) => Ok(Some(index)),
                None => self.missing_behind(element, &missing),
            }
        };
        elements.iter().map(search).collect()
    }

    /// The names of the types that contain this element, without this one.
    pub(in crate::batch) fn missing_around(
        &self,
        element: Handle,
        missing: &HashMap<Handle, usize>,
        except: Option<&Site>,
    ) -> Result<Option<usize>> {
        let mut next = self.parent(element)?;
        while let Some(h) = next {
            let kind = self.kind(h)?;
            if !kind.is_a(Kind::Type) && !kind.is_a(Kind::Relationship) {
                break;
            }
            if let Some(index) = self.missing_above(h, missing, false, except)? {
                return Ok(Some(index));
            }
            next = self.parent(h)?;
        }
        Ok(None)
    }

    // The nearest missing name on the way through the names in this element, in
    // what they refer to and so on, such as in the value of a redefined feature.
    // Farther away than this no name explains a finding.
    fn missing_behind(
        &self,
        element: Handle,
        missing: &HashMap<Handle, usize>,
    ) -> Result<Option<usize>> {
        let (mut todo, mut seen) = (VecDeque::from([element]), HashSet::new());
        while let Some(h) = todo.pop_front().filter(|_| seen.len() < 1000) {
            if !seen.insert(h) || self.in_library_source(h)? {
                continue;
            }
            if let Some(&index) = missing.get(&h) {
                return Ok(Some(index));
            }
            // A specialization can stand apart from its more specific side.
            if self.kind(h)?.is_a(Kind::Specialization) {
                todo.extend(self.ends(h)?.0);
            }
            todo.extend(self.children(h)?);
            todo.extend(self.session.store.get(h)?.target);
        }
        Ok(None)
    }

    // The first missing name in this element. If there is none, the one that
    // could supply another meaning of a name in it.
    fn missing_inside(
        &self,
        element: Handle,
        known: &mut HashMap<usize, HashMap<Handle, usize>>,
    ) -> Result<Option<usize>> {
        let Some(document) = self.containing_document(element)? else {
            return Ok(None);
        };
        let names = match known.entry(document) {
            Entry::Occupied(names) => names.into_mut(),
            Entry::Vacant(place) => place.insert(self.missing_within(document)?),
        };
        Ok(names.get(&element).copied())
    }

    /// For each element of a document with a missing name inside it the first
    /// one. Without one, the first that another reference inside it passed.
    fn missing_within(&self, document: usize) -> Result<HashMap<Handle, usize>> {
        let range = self.reference_range(document)?;
        let missing = range.clone().filter(|&i| self.sites[i].target.is_none());
        let missing = missing.map(|i| (i, i));
        let passed = range.filter_map(|i| Some((i, *self.passed.get(&self.sites[i].owner)?)));
        let mut names = HashMap::new();
        for (index, name) in missing.chain(passed) {
            let mut next = Some(self.sites[index].owner);
            while let Some(h) = next {
                // What contains this one has a name as well.
                let Entry::Vacant(place) = names.entry(h) else {
                    break;
                };
                place.insert(name);
                next = self.parent(h)?;
            }
        }
        Ok(names)
    }

    /// The text of a missing name that keeps the lookup of a name open. It
    /// belongs to the namespace that its qualifier names or, without one, to
    /// a namespace around the scope, or is reached from there through
    /// generals and imports.
    pub fn missing_name_of_lookup(
        &self,
        scope: Option<Handle>,
        name: &str,
    ) -> Result<Option<&str>> {
        let missing = self.missing_names()?;
        let mut text = name;
        while let Some((qualifier, _)) = text.rsplit_once("::") {
            let found = match scope {
                Some(h) => self.resolve(h, qualifier),
                None => self.resolve_global(qualifier),
            };
            if let Ok(Some((h, _))) = found {
                let found = self.missing_above(h, &missing, true, None)?;
                return Ok(found.map(|index| self.sites[index].text.as_str()));
            }
            text = qualifier;
        }
        let mut next = scope;
        while let Some(h) = next {
            if let Some(index) = self.missing_above(h, &missing, true, None)? {
                return Ok(Some(self.sites[index].text.as_str()));
            }
            next = self.structural_owner(h);
        }
        Ok(None)
    }

    // The first missing name that each element states, itself or in one of
    // its relationships.
    pub(in crate::batch) fn missing_names(&self) -> Result<HashMap<Handle, usize>> {
        let mut missing = HashMap::new();
        let sites = self.sites.iter().enumerate();
        for (index, site) in sites.filter(|(_, site)| site.target.is_none()) {
            let mut h = site.owner;
            // An association or a connector is a type that states names.
            while self.kind(h)?.is_a(Kind::Relationship) && !self.kind(h)?.is_a(Kind::Type) {
                let Some(owner) = self.parent(h)? else { break };
                h = owner;
            }
            for stated in [site.owner, h] {
                missing.entry(stated).or_insert(index);
            }
        }
        Ok(missing)
    }

    fn missing_above(
        &self,
        h: Handle,
        missing: &HashMap<Handle, usize>,
        imports: bool,
        except: Option<&Site>,
    ) -> Result<Option<usize>> {
        let mut types = vec![h];
        let mut next = 0;
        while let Some(&h) = types.get(next) {
            let stated = missing.get(&h).copied();
            let other = |&i: &usize| !except.is_some_and(|e| std::ptr::eq(e, &self.sites[i]));
            if let Some(index) = stated.filter(other) {
                return Ok(Some(index));
            }
            if self.kind(h)?.is_a(Kind::Type) {
                let mut generals = self.session.inheritance_generals(h)?;
                generals.extend(self.owned_ends(h)?);
                if let Some(semantic) = self.semantic_metadata()? {
                    let tags = self.owned_members_of_kind(
                        h,
                        Kind::OwningMembership,
                        Kind::MetadataFeature,
                    );
                    let bases = tags.filter_map(|tag| self.metadata_base(tag, semantic).ok()?);
                    generals.extend(bases.map(|(_, base)| base));
                }
                for general in generals {
                    if !types.contains(&general) {
                        types.push(general);
                    }
                }
            }
            if imports {
                for import in self.owned_relationships(h, Kind::Import) {
                    let target = self.imported_element(import);
                    types.extend(target.filter(|t| !types.contains(t)));
                }
            }
            next += 1;
        }
        Ok(None)
    }
}
