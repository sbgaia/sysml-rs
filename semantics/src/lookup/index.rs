//! Spelling indexes and misses shared between lookups of one binding pass.
use super::imports::{ImportNames, Importers};
use super::Member;
use crate::batch::Batch;
use crate::handles::{HandleMap, HandleSet};
use crate::{store, Handle, Kind, Result, Session};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

// A binding pass can ask for thousands of names in one namespace.
// Index spellings only. Alias targets and candidate visibility are read
// from the graph on every lookup, just as on the scanning path.
#[derive(Default)]
pub(crate) struct ScopeNames {
    /// Of a binding pass, which keeps them up to date.
    bound: HandleMap<ScopeEntry>,
    importers: Importers,
    asked: Asked,
}

/// The indexes of the reports that run now. The first lookup in a namespace
/// makes the one of that namespace, and nothing outlives the last report.
#[derive(Default)]
struct Asked {
    reports: AtomicUsize,
    scopes: RwLock<HandleMap<Arc<ScopeEntry>>>,
}

/// Lookups are indexed as long as this lives. It borrows the graph, which so
/// stays as it is.
pub(crate) struct Indexed<'a>(&'a Asked);

impl Drop for Indexed<'_> {
    fn drop(&mut self) {
        let mut scopes = self.0.scopes.write();
        let scopes = scopes.as_deref_mut().unwrap_or_else(|e| e.get_mut());
        if self.0.reports.fetch_sub(1, Ordering::Relaxed) == 1 {
            *scopes = Default::default();
        }
    }
}

pub(crate) enum Names<'a> {
    Bound(&'a ScopeEntry),
    Asked(Arc<ScopeEntry>),
}

impl Deref for Names<'_> {
    type Target = ScopeEntry;

    fn deref(&self) -> &ScopeEntry {
        match self {
            Names::Bound(entry) => entry,
            Names::Asked(entry) => entry,
        }
    }
}

impl Session {
    /// For a report that looks up many names.
    pub(crate) fn index_names(&self) -> Indexed<'_> {
        let asked = &self.scope_names.asked;
        asked.reports.fetch_add(1, Ordering::Relaxed);
        Indexed(asked)
    }

    /// The index of a namespace. Without one its members have to be read.
    pub(crate) fn names_in(&self, scope: Handle) -> Option<Names<'_>> {
        if let Some(entry) = self.scope_names.bound.get(&scope) {
            return Some(Names::Bound(entry));
        }
        let asked = &self.scope_names.asked;
        if asked.reports.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let node = self.store.get(scope).ok()?;
        if !ScopeEntry::is_useful(node) {
            return None;
        }
        let known = asked.scopes.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = known.get(&scope) {
            return Some(Names::Asked(entry.clone()));
        }
        drop(known);
        let mut entry = ScopeEntry::read(self, node).ok()??;
        entry.imports = ImportNames::read(self, scope, &mut Default::default()).ok()?;
        let entry = Arc::new(entry);
        let mut known = asked.scopes.write().unwrap_or_else(PoisonError::into_inner);
        // The last report can have ended since.
        if asked.reports.load(Ordering::Relaxed) > 0 {
            known.insert(scope, entry.clone());
        }
        Some(Names::Asked(entry))
    }
}

/// Memberships of one namespace, each list in declaration order. A listed
/// membership may have lost its spelling, so readers compare it again.
#[derive(Default)]
pub(crate) struct ScopeEntry {
    named: HashMap<String, Vec<Handle>>,
    /// Named by a role or a redefinition, which can still change.
    open: Vec<Handle>,
    /// What matters to a type that inherits them under any name: members
    /// without a target, aliases, and features that can hide other members.
    any_name: Vec<Handle>,
    /// Owned relationships other than memberships.
    links: Vec<Handle>,
    /// Only for a namespace with many imports.
    pub(super) imports: Option<ImportNames>,
}

impl ScopeEntry {
    fn is_useful(node: &store::Node) -> bool {
        node.children.len() >= 16 && node.kind.is_a(Kind::Namespace)
    }

    // None if an edit reordered the members. Scan them then.
    fn read(session: &Session, node: &store::Node) -> Result<Option<Self>> {
        if !node.children.is_sorted() {
            return Ok(None);
        }
        let mut entry = Self::default();
        for &id in &node.children {
            if !session.store.get(id)?.kind.is_a(Kind::Membership) {
                entry.links.push(id);
            }
            entry.enter(session, id)?;
        }
        Ok(Some(entry))
    }

    // Record what a membership can be found by now.
    fn enter(&mut self, session: &Session, id: Handle) -> Result<()> {
        let node = session.store.get(id)?;
        if node.owned_as_related || !node.kind.is_a(Kind::Membership) {
            return Ok(());
        }
        let redefines = match node.target {
            Some(h) => session.store.get(h)?.may_redefine,
            None => false,
        };
        let names = session.settled_names(node)?;
        place(&mut self.open, id, names.is_none());
        let alias = !node.kind.is_a(Kind::OwningMembership);
        let any_name = redefines || alias || node.target.is_none();
        place(&mut self.any_name, id, any_name);
        for name in names.into_iter().flatten() {
            if !name.is_empty() {
                place(self.named.entry(name.to_owned()).or_default(), id, true);
            }
        }
        Ok(())
    }

    /// The memberships that can have one of these names now, in declaration
    /// order. On request with those that matter to an inheriting type under
    /// any name.
    pub(crate) fn candidates<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
        inherited: bool,
    ) -> Cow<'_, [Handle]> {
        let mut found = Cow::Borrowed(self.open.as_slice());
        let any_name = inherited.then_some(&self.any_name);
        let named = names.into_iter().filter_map(|n| self.named.get(n));
        for list in named.chain(any_name) {
            if found.is_empty() {
                found = Cow::Borrowed(list);
            } else if !list.is_empty() {
                found.to_mut().extend(list);
            }
        }
        if let Cow::Owned(list) = &mut found {
            list.sort_unstable();
            list.dedup();
        }
        found
    }

    /// The members whose features may redefine others, among some more.
    pub(crate) fn redefining(&self) -> &[Handle] {
        &self.any_name
    }

    /// The owned relationships of a type that are no memberships.
    pub(crate) fn links(&self) -> &[Handle] {
        &self.links
    }
}

// Add or remove a membership at its place in declaration order.
pub(super) fn place(list: &mut Vec<Handle>, id: Handle, listed: bool) {
    match list.binary_search(&id) {
        Err(i) if listed => list.insert(i, id),
        Ok(i) if !listed => {
            list.remove(i);
        }
        _ => {}
    }
}

impl ScopeNames {
    /// Read a membership again whose name, target or redefinitions changed.
    pub(crate) fn update(session: &mut Session, id: Handle) -> Result<()> {
        let mut index = std::mem::take(&mut session.scope_names);
        let scope = session.store.get(id)?.parent;
        let result = match scope.and_then(|scope| index.bound.get_mut(&scope)) {
            Some(entry) => entry.enter(session, id),
            None => Ok(()),
        };
        for source in scope.into_iter().chain([id]) {
            index.follow_importers(source);
        }
        session.scope_names = index;
        result
    }

    /// A namespace has a new import while the names are bound.
    pub(crate) fn import_added(session: &mut Session, scope: Handle, at: usize) -> Result<()> {
        let mut index = std::mem::take(&mut session.scope_names);
        // What it brings in, others can import from here.
        index.follow_importers(scope);
        let mut result = Ok(());
        if let Some(entry) = index.bound.get_mut(&scope) {
            let importers = &mut index.importers;
            match (&mut entry.imports, session.scope_for(scope)) {
                (Some(names), Some(info)) => {
                    result = names.enter(session, info, &info.imports[at], importers);
                }
                (none, _) => match ImportNames::read(session, scope, importers) {
                    Ok(names) => *none = names,
                    Err(error) => result = Err(error),
                },
            }
        }
        session.scope_names = index;
        result
    }

    // The names of a namespace or of one membership changed.
    fn follow_importers(&mut self, source: Handle) {
        for (scope, edge) in self.importers.remove(&source).into_iter().flatten() {
            let entry = self.bound.get_mut(&scope);
            if let Some(names) = entry.and_then(|entry| entry.imports.as_mut()) {
                names.follow(edge);
            }
        }
    }

    pub(crate) fn build(session: &Session) -> Result<Self> {
        let mut bound = HandleMap::default();
        let mut importers = Importers::default();
        for (slot, node) in session.store.nodes().iter().enumerate() {
            if ScopeEntry::is_useful(node) {
                if let Some(mut entry) = ScopeEntry::read(session, node)? {
                    let scope = session.store.at(slot)?;
                    entry.imports = ImportNames::read(session, scope, &mut importers)?;
                    bound.insert(scope, entry);
                }
            }
        }
        Ok(Self {
            bound,
            importers,
            ..Self::default()
        })
    }
}

// A recursive namespace import can visit many types with the same generals.
// A complete miss proves that every visited general lacks a matching
// declaration. Keep that proof only for this traversal.
#[derive(Default)]
pub(super) struct InheritanceProbe<'a> {
    pub(super) explicit: Option<&'a Batch>,
    pub(super) checked: HandleSet,
}

impl InheritanceProbe<'_> {
    pub(super) fn may_match(
        &mut self,
        model: &Session,
        scope: Handle,
        names: &[&str],
    ) -> Result<bool> {
        let mut work = model.generals_for(scope, self.explicit)?;
        while let Some(owner) = work.pop() {
            if !self.checked.insert(owner) {
                continue;
            }
            // A redefinition can hide a spelling but never introduce one.
            // Nor can the open target of an alias, whose names are written.
            // Imports can contribute names of their own, so use the full
            // membership selector whenever a general can re-export them.
            if model.has_inheritable_imports(owner) {
                self.checked.clear();
                return Ok(true);
            }
            let children = &model.store.get(owner)?.children;
            let index = model.names_in(owner);
            let found = index
                .as_deref()
                .map(|index| index.candidates(names.iter().copied(), true));
            for &id in found.as_deref().unwrap_or(children) {
                if let Some(row) = model.membership(id)? {
                    if matches_name(&row, names) {
                        self.checked.clear();
                        return Ok(true);
                    }
                }
            }
            model.add_generals(owner, self.explicit, &mut work)?;
        }
        Ok(false)
    }
}

pub(super) fn matches_name(row: &Member<'_>, names: &[&str]) -> bool {
    names.iter().any(|key| row.names.contains(key))
}
