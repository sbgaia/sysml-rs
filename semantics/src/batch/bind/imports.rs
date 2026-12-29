//! Rebuild import entries from bound endpoints and keep their current declaration order.
use super::{Batch, Field, Site};
use crate::lookup::{ScopeNames, Selection};
use crate::{Error, Gate, Handle, Import, Kind, Result, Scope, Visibility};
use std::collections::HashSet;

impl Import {
    pub(crate) fn needs_filter_evaluation(&self) -> bool {
        self.condition == Some(Gate::Pending)
    }
}

impl Scope {
    pub(crate) fn needs_filter_evaluation(&self) -> bool {
        // In a parsed package the same conditions govern every import.
        self.imports
            .first()
            .is_some_and(Import::needs_filter_evaluation)
    }
}

impl Batch {
    // An import contributes to lookup only through its importOwningNamespace.
    pub(in crate::batch) fn import_namespace(&self, edge: Handle) -> Option<Handle> {
        self.owning_related_element(edge).filter(|id| {
            self.session.store.nodes()[id.slot()]
                .kind
                .is_a(Kind::Namespace)
        })
    }

    /// Rebuild imports which carry their targets as model objects. A
    /// filtered import owns its target namespace. Created imports have no
    /// lexical sites, nor do restored ones whose text was not kept. Binding
    /// registers every import that has a site, or decides that it is absent.
    pub(in crate::batch) fn stored_imports(&mut self) -> Result<()> {
        self.pending_imports.clear();
        let restored = self.supplied_ids.is_some();
        let lexical: HashSet<_> = self
            .sites
            .iter()
            .filter(|_| restored)
            .filter(|s| {
                matches!(
                    s.field,
                    Field::ImportedMembership | Field::ImportedNamespace
                )
            })
            .map(|s| s.owner)
            .collect();
        for slot in 0..self.details.len() {
            let item = &self.session.store.nodes()[slot];
            if !item.kind.is_a(Kind::Import) {
                continue;
            }
            let edge = self.session.store.at(slot)?;
            let direct = (restored || slot >= self.source_slot_count()) && !lexical.contains(&edge);
            if let Some(target) = item.target {
                if direct || self.parent(target)? == Some(edge) {
                    self.add_import(edge, target)?;
                }
            } else if direct {
                if let Some(owner) = self.import_namespace(edge) {
                    self.pending_imports.entry(owner).or_default().push(edge);
                }
            }
        }
        Ok(())
    }

    /// Whether an import can supply this name once its own name is found. A
    /// named import takes just the member with that name.
    pub(in crate::batch) fn may_import(&self, site: &Site, key: &str) -> bool {
        site.field == Field::ImportedNamespace
            || self.flag(site.owner, Field::IsRecursive)
            || site.path.parts.last().is_some_and(|name| name == key)
    }

    // A missing qualifier or spelling contributes no import. An unresolved
    // alias can still name a membership, even before it designates an element.
    pub(super) fn import_pending(&self, site: &Site) -> Result<bool> {
        let named = site.field == Field::ImportedMembership;
        let Some((key, prefix)) = site.path.parts.split_last() else {
            return Ok(false);
        };
        let Some((head, tail)) = prefix.split_first() else {
            return Ok(named && matches!(self.lookup(site), Err(Error::Pending)));
        };
        let first = if site.path.global {
            self.global(Some(site.owner), head)
        } else {
            self.lexical(site, head)
        };
        let Ok(Some(first)) = first else {
            return Ok(false);
        };
        let Ok(Some((owner, _))) = self.qualify(first, tail, Some(site)) else {
            return Ok(false);
        };
        if !self.kind(owner)?.is_a(Kind::Namespace) {
            return Ok(false);
        }
        let search = self.qualification_search(Some(site));
        // An open general or alias on the way leaves this one import open.
        match self.session.select_local(owner, key, search, Some(self)) {
            Ok(Selection::Deferred(_)) => Ok(named),
            Ok(Selection::Pending(_)) | Err(Error::Pending | Error::Cycle) => Ok(true),
            Ok(Selection::Missing | Selection::Bound(..)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn conflicting_declarations(&self, owner: Handle, key: &str, public: bool) -> Result<bool> {
        Ok(self
            .session
            .owned(owner)?
            .iter()
            .filter(|m| (!public || m.visibility == Visibility::Public) && m.names.contains(&key))
            .nth(1)
            .is_some())
    }

    // An absent general cannot contribute inherited ends. A spelling hidden
    // by a conflict between the members of an imported namespace can.
    pub(in crate::batch) fn unresolved_general_pending(&self, edge: Handle) -> Result<bool> {
        let Some((_, site)) = self.sites_of(edge).find(|(_, s)| s.target.is_none()) else {
            return Ok(true);
        };
        if !matches!(self.lookup(site), Ok(None)) {
            return Ok(true);
        }
        let Some((key, prefix)) = site.path.parts.split_last() else {
            return Ok(true);
        };
        if !prefix.is_empty() || site.path.global {
            return Ok(false);
        }
        let mut next = self.parent(edge)?;
        while let Some(scope) = next {
            next = self.parent(scope)?;
            if !self.kind(scope)?.is_a(Kind::Namespace) {
                continue;
            }
            if let Some(info) = self.session.scope_for(scope) {
                for import in &info.imports {
                    if import.resolved.is_none()
                        && self.conflicting_declarations(import.source, key, !import.include_all)?
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    #[doc(hidden)]
    pub fn import_condition(&self, namespace: Handle) -> Result<Option<Gate>> {
        // View conditions select exposed elements, never imported memberships.
        if !self.kind(namespace)?.is_a(Kind::Package) {
            return Ok(None);
        }
        let mut result = None;
        for &child in self.children(namespace)? {
            if self.kind(child)? != Kind::ElementFilterMembership {
                continue;
            }
            // An edit can take the condition away. What it lets through is open.
            match self.session.store.get(child)?.target {
                Some(value) if self.kind(value)? == Kind::LiteralBoolean => {
                    if !self.flag(value, Field::Value) {
                        return Ok(Some(Gate::No));
                    }
                }
                _ => result = Some(Gate::Pending),
            }
        }
        Ok(result)
    }

    fn add_import(&mut self, edge: Handle, target: Handle) -> Result<()> {
        let Some(owner) = self.import_namespace(edge) else {
            return Ok(());
        };
        let named = self.kind(edge)?.is_a(Kind::MembershipImport);
        // Keep a bound named import linked to the exact membership even
        // while it has no exporting namespace. Lookup waits for reattachment.
        let source = if named {
            self.owning_related_element(target).unwrap_or(target)
        } else {
            self.session.store.narrow(target, Kind::Namespace)?;
            target
        };
        // The same conditions govern every import of a namespace.
        let others = self.session.scope_for(owner);
        let condition = match others.and_then(|scope| scope.imports.first()) {
            Some(other) => other.condition,
            None => self.import_condition(owner)?,
        };
        let import = Import {
            edge,
            resolved: named.then_some(target),
            source,
            visibility: self.session.store.get(edge)?.visibility,
            recursive: self.flag(edge, Field::IsRecursive),
            include_all: self.flag(edge, Field::IsImportAll),
            condition,
        };
        let index = if let Some(&index) = self.session.scope_index.get(&owner) {
            index
        } else {
            let index = self.session.scopes.len();
            self.session.scope_index.insert(owner, index);
            self.session.scopes.push(Scope {
                owner,
                imports: vec![],
            });
            index
        };
        // Distinguishable matches retain declaration order, even after edits.
        let children = &self.session.store.nodes()[owner.slot()].children;
        let imports = &mut self.session.scopes[index].imports;
        let slot = if children.is_sorted() {
            imports.partition_point(|other| other.edge < edge)
        } else {
            let place = |edge| children.iter().position(|&child| child == edge);
            imports.partition_point(|other| place(other.edge) < place(edge))
        };
        imports.insert(slot, import);
        ScopeNames::import_added(&mut self.session, owner, slot)
    }

    pub(in crate::batch) fn register_import(&mut self, index: usize, target: Handle) -> Result<()> {
        let site = &self.sites[index];
        match site.field {
            Field::ImportedMembership | Field::ImportedNamespace => {
                self.add_import(site.owner, target)
            }
            _ => Ok(()),
        }
    }
}
