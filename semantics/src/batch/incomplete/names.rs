//! Names and members that an unresolved import can still supply or hide.
use super::super::{Batch, Field};
use crate::{Error, Gate, Handle, Kind, Result, Visibility};
use std::collections::HashSet;

/// The element and the membership naming it.
type Found = Option<(Handle, Handle)>;

/// The members of a namespace that a query asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Reach {
    /// None for every visibility.
    pub visibility: Option<Visibility>,
    /// Includes the members of the nested namespaces.
    pub recursive: bool,
}

impl Reach {
    pub const ALL: Self = Self {
        visibility: None,
        recursive: false,
    };
    pub const VISIBLE: Self = Self {
        visibility: Some(Visibility::Public),
        recursive: false,
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Sources {
    Imports,
    Inheritance,
    Members,
}

struct Lookup<'a> {
    key: &'a str,
    winner: Option<Handle>,
    /// Nothing else has the name.
    missed: bool,
}

impl Batch {
    /// Pending if an unresolved import can still change these members of a
    /// namespace, or what the given import supplies.
    pub fn require_imports(&self, h: Handle, reach: Reach, excluded: &[Handle]) -> Result<()> {
        if self.has_unresolved() && self.open_imports_except(h, reach, excluded)? {
            return Err(Error::Pending);
        }
        Ok(())
    }

    /// Pending if an unresolved name can still change the inherited members.
    pub fn require_inheritance(&self, h: Handle, excluded: &[Handle]) -> Result<()> {
        let open = self.has_unresolved()
            && self.kind(h)?.is_a(Kind::Type)
            && self.open_inheritance(h, excluded)?;
        if open {
            return Err(Error::Pending);
        }
        Ok(())
    }

    pub(super) fn open_imports(&self, h: Handle, reach: Reach) -> Result<bool> {
        self.open_imports_except(h, reach, &[])
    }

    // Imports can also conflict, so that a missing one can remove a member.
    fn open_imports_except(
        &self,
        receiver: Handle,
        reach: Reach,
        excluded: &[Handle],
    ) -> Result<bool> {
        self.open_sources(receiver, reach, Sources::Imports, excluded, None)
    }

    pub(super) fn open_members(&self, receiver: Handle) -> Result<bool> {
        self.open_sources(receiver, Reach::ALL, Sources::Members, &[], None)
    }

    pub(super) fn open_inheritance(&self, receiver: Handle, excluded: &[Handle]) -> Result<bool> {
        self.open_sources(receiver, Reach::ALL, Sources::Inheritance, excluded, None)
    }

    // Imports and generals can lead back to one another. Keep the access
    // path in the visited key, since another route can expose more names.
    fn open_sources(
        &self,
        receiver: Handle,
        reach: Reach,
        sources: Sources,
        excluded: &[Handle],
        lookup: Option<Lookup<'_>>,
    ) -> Result<bool> {
        let nodes = self.session.store.nodes();
        let mut seen = HashSet::new();
        let mut todo = Vec::new();
        if self.kind(receiver)?.is_a(Kind::Import) {
            let Some((target, reach)) = self.import_reach(receiver)? else {
                return Ok(true);
            };
            todo.extend(reach.map(|reach| (target, reach, Sources::Members)));
        } else {
            todo.push((receiver, reach, sources));
        }
        while let Some((h, reach, sources)) = todo.pop() {
            if excluded.contains(&h) || !seen.insert((h, reach, sources)) {
                continue;
            }
            if !reach.recursive && lookup.as_ref().is_some_and(|q| q.winner == Some(h)) {
                continue;
            }
            if sources != Sources::Imports && self.kind(h)?.is_a(Kind::Type) {
                if self.open_generals(h)
                    || self.open_edges(h, |_| true)?
                    || (lookup.as_ref().is_none_or(|q| q.winner.is_some()) && self.open_masks(h)?)
                {
                    return Ok(true);
                }
                for general in self.session.inheritance_generals(h)? {
                    if general == receiver {
                        continue;
                    }
                    // Private memberships are never inherited.
                    for visibility in [Visibility::Public, Visibility::Protected] {
                        if reach.visibility.is_none_or(|v| v == visibility) {
                            todo.push((
                                general,
                                Reach {
                                    visibility: Some(visibility),
                                    recursive: false,
                                },
                                Sources::Members,
                            ));
                        }
                    }
                }
            }
            if sources == Sources::Inheritance {
                continue;
            }
            let imports = self.import_condition(h)? != Some(Gate::No);
            for id in self.related_children(h, false) {
                let edge = &nodes[id.slot()];
                if reach.visibility.is_some_and(|v| v != edge.visibility) {
                    continue;
                }
                if imports && edge.kind.is_a(Kind::Import) {
                    let Some((target, reach)) = self.import_reach(id)? else {
                        if let Some(q) = &lookup {
                            if !self.could_import(id, q)? {
                                continue;
                            }
                        }
                        return Ok(true);
                    };
                    todo.extend(reach.map(|reach| (target, reach, Sources::Members)));
                } else if reach.recursive && edge.kind.is_a(Kind::OwningMembership) {
                    let nested = edge
                        .target
                        .filter(|t| nodes[t.slot()].kind.is_a(Kind::Namespace));
                    todo.extend(nested.map(|t| (t, reach, Sources::Members)));
                }
            }
        }
        Ok(false)
    }

    fn could_import(&self, id: Handle, lookup: &Lookup<'_>) -> Result<bool> {
        let key = lookup.key;
        if !self.kind(id)?.is_a(Kind::MembershipImport) || self.flag(id, Field::IsRecursive) {
            return Ok(true);
        }
        let matches = |m| {
            let (long, short) = self.member_names(m)?;
            Ok(long == Some(key) || short == Some(key))
        };
        if let Some(m) = self.session.store.get(id)?.target {
            return matches(m);
        }
        // A named import takes just its selected membership. Without a
        // source spelling (e.g. a restored edge) keep the answer open.
        let sites = self.unresolved_references(id)?;
        let Some((_, site)) = sites.first() else {
            return Ok(true);
        };
        if site.path.parts.last().is_none_or(|name| name == key) {
            return Ok(true);
        }
        let candidates = self.import_candidates(site).unwrap_or_default();
        if candidates.is_empty() {
            return Ok(lookup.missed);
        }
        for m in candidates {
            if matches(m)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(in crate::batch) fn require_lookup(
        &self,
        h: Handle,
        key: &str,
        visible: bool,
        found: Found,
        missed: bool,
    ) -> Result<()> {
        let mut sources = Sources::Members;
        let mut winner = None;
        if let Some((_, m)) = found {
            winner = self.parent(m)?;
            if winner == Some(h) {
                return Ok(());
            }
            // Inherited members suppress competing local imports.
            if self.kind(h)?.is_a(Kind::Type)
                && self.owned_relationships(h, Kind::Import).next().is_some()
                && self
                    .session
                    .inherited_for(h, Some(key), None)?
                    .iter()
                    .any(|&(id, _)| id == m)
            {
                sources = Sources::Inheritance;
            }
        }
        let reach = if visible { Reach::VISIBLE } else { Reach::ALL };
        let lookup = Lookup {
            key,
            winner,
            missed,
        };
        if self.open_sources(h, reach, sources, &[], Some(lookup))? {
            return Err(Error::Pending);
        }
        Ok(())
    }

    // The imported element, with what the import takes from it if anything.
    // None if the name of the import is unresolved.
    fn import_reach(&self, import: Handle) -> Result<Option<(Handle, Option<Reach>)>> {
        let Some(target) = self.imported_element(import) else {
            return Ok(None);
        };
        let recursive = self.flag(import, Field::IsRecursive);
        let members = (recursive || self.kind(import)?.is_a(Kind::NamespaceImport))
            && self.kind(target)?.is_a(Kind::Namespace);
        let all = self.flag(import, Field::IsImportAll);
        let reach = Reach {
            visibility: (!all).then_some(Visibility::Public),
            recursive,
        };
        Ok(Some((target, members.then_some(reach))))
    }

    /// The names of a membership. An owned feature named by an unresolved
    /// feature has no known name.
    pub fn member_names(&self, membership: Handle) -> Result<(Option<&str>, Option<&str>)> {
        let names = self.current_names()?;
        let found = (
            names.member_name(membership)?,
            names.member_short_name(membership)?,
        );
        if self.has_unresolved() && self.kind(membership)?.is_a(Kind::OwningMembership) {
            self.names()?.owned_member_names(membership)?;
        }
        Ok(found)
    }

    /// The qualified name, unless it contains the name of such a feature.
    pub fn qualified_name(&self, h: Handle) -> Result<Option<String>> {
        let found = self.current_names()?.qualified_name(h)?;
        if self.has_unresolved() && self.open_qualification(h)? {
            return Err(Error::Pending);
        }
        Ok(found)
    }

    // An unnamed element on the way rules out a qualified name.
    fn open_qualification(&self, h: Handle) -> Result<bool> {
        let names = self.names()?;
        let mut open = false;
        let mut next = Some(h);
        while let Some(member) = next.and_then(|h| self.owning_relationship(h)) {
            if !self.kind(member)?.is_a(Kind::OwningMembership) {
                return Ok(false);
            }
            match names.owned_member_names(member) {
                Ok((None, None)) => return Ok(false),
                Err(Error::Pending) => open = true,
                _ => (),
            }
            next = self.owning_related_element(member);
        }
        Ok(open)
    }

    /// A boolean property. Whether the implied relationships are the ones of
    /// the complete model is open while an unresolved name can still add one
    /// or, as a general of this type, make one of them redundant.
    pub fn answer_boolean(&self, h: Handle, field: Field) -> Result<bool> {
        let value = self.boolean(h, field)?;
        if value
            && field == Field::IsImpliedIncluded
            && self.has_unresolved()
            && (self.open_generals(h)
                || self.open_binding(h)
                || self.open_default(h)?
                || (self.kind(h)?.is_a(Kind::Feature) && self.undecided_context(h)?))
        {
            return Err(Error::Pending);
        }
        Ok(value)
    }

    /// The feature that this usage refers to, unless its notation omits it.
    pub fn answer_referenced_feature(&self, h: Handle) -> Result<Option<Handle>> {
        let found = self.referenced_feature_target(h)?;
        if found.is_none()
            && self.has_unresolved()
            && self.is_end(h)?
            && self.open_omitted_end(h)?
        {
            return Err(Error::Pending);
        }
        Ok(found)
    }
}
