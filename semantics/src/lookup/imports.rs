//! Which of the many imports of one namespace can supply a name. Without it
//! every lookup in the namespace follows all of them.
use super::index::place;
use super::Selection;
use crate::handles::HandleMap;
use crate::{store, Handle, Import, Kind, Result, Scope, Session, Visibility};
use std::collections::HashMap;

// With fewer imports it is as quick to follow each of them.
const MANY: usize = 16;

/// Imports by the names that they bring in. A listed import may have lost the
/// name or its place, so readers look again.
#[derive(Default)]
pub(crate) struct ImportNames {
    named: HashMap<String, Vec<Handle>>,
    /// Can bring in any name.
    open: Vec<Handle>,
    pub(super) exports: Option<Box<Exports>>,
}

/// For a namespace or a membership whose names were listed, the importing
/// namespaces, each with its import.
pub(super) type Importers = HandleMap<Vec<(Handle, Handle)>>;

impl ImportNames {
    /// None for a namespace with few imports.
    pub(super) fn read(
        session: &Session,
        scope: Handle,
        importers: &mut Importers,
    ) -> Result<Option<Self>> {
        let Some(scope) = session.scope_for(scope) else {
            return Ok(None);
        };
        if scope.imports.len() < MANY {
            return Ok(None);
        }
        let mut names = Self {
            exports: Exports::read(session, scope, importers)?.map(Box::new),
            ..Self::default()
        };
        for import in &scope.imports {
            names.enter(session, scope, import, importers)?;
        }
        Ok(Some(names))
    }

    pub(super) fn enter(
        &mut self,
        session: &Session,
        scope: &Scope,
        import: &Import,
        importers: &mut Importers,
    ) -> Result<()> {
        if let Some(exports) = &mut self.exports {
            if let Some(edge) = exports
                .packages
                .get_mut(&import.source)
                .filter(|_| plain(import))
            {
                *edge = Some(import.edge);
            } else {
                self.exports = None;
            }
        }
        let Some(names) = session.supplied_names(scope, import)? else {
            place(&mut self.open, import.edge, true);
            return Ok(());
        };
        for name in names.into_iter().filter(|name| !name.is_empty()) {
            place(
                self.named.entry(name.to_owned()).or_default(),
                import.edge,
                true,
            );
        }
        let source = import.resolved.unwrap_or(import.source);
        let user = (scope.owner, import.edge);
        importers.entry(source).or_default().push(user);
        Ok(())
    }

    /// The names of this import are no longer those that are listed.
    pub(super) fn follow(&mut self, edge: Handle) {
        self.exports = None;
        place(&mut self.open, edge, true);
    }

    /// The imports that can bring in one of these names, in their order.
    pub(super) fn candidates<'a, 'b>(
        &self,
        scope: &'a Scope,
        names: impl Iterator<Item = &'b str>,
    ) -> Vec<&'a Import> {
        let mut edges = self.open.clone();
        edges.extend(names.filter_map(|name| self.named.get(name)).flatten());
        edges.sort_unstable();
        edges.dedup();
        let find = |edge| scope.imports.binary_search_by_key(&edge, |i| i.edge).ok();
        let found = edges.into_iter().filter_map(find);
        found.map(|i| &scope.imports[i]).collect()
    }
}

impl Session {
    // All names that an import can bring in. None if they are not known, or if
    // it takes longer to list them than to follow the import.
    fn supplied_names(&self, scope: &Scope, import: &Import) -> Result<Option<Vec<&str>>> {
        if import.recursive || import.condition.is_some() {
            return Ok(None);
        }
        if let Some(id) = import.resolved {
            let member = self.store.get(id)?;
            if member.parent.is_none() || member.owned_as_related {
                return Ok(None);
            }
            return Ok(self.settled_names(member)?.map(Vec::from));
        }
        let source = self.store.get(import.source)?;
        if source.kind.is_a(Kind::Type)
            || source.children.len() > MANY * scope.imports.len()
            || self
                .scope_for(import.source)
                .is_some_and(|s| !s.imports.is_empty())
        {
            return Ok(None);
        }
        let mut names = Vec::new();
        for &id in &source.children {
            let member = self.store.get(id)?;
            if member.owned_as_related || !member.kind.is_a(Kind::Membership) {
                continue;
            }
            match self.settled_names(member)? {
                Some(found) => names.extend(found),
                None => return Ok(None),
            }
        }
        Ok(Some(names))
    }

    /// None if a role or a redefinition names the member, which can change.
    pub(super) fn settled_names<'a>(
        &'a self,
        member: &'a store::Node,
    ) -> Result<Option<[&'a str; 2]>> {
        let redefines = match member.target {
            Some(h) => self.store.get(h)?.may_redefine,
            None => false,
        };
        if redefines && self.may_take_role_name(member) {
            return Ok(None);
        }
        self.member_names(member, member.target).map(Some)
    }
}

// In a circle of public package imports every spelling reaches every
// package. List the possible suppliers once, in addition to the ordinary
// route index. Removals can shrink the set; additions invalidate it.
#[derive(Default)]
pub(super) struct Exports {
    packages: HandleMap<Option<Handle>>,
    members: HashMap<String, Option<Handle>>,
}

fn plain(import: &Import) -> bool {
    import.resolved.is_none()
        && !import.recursive
        && !import.include_all
        && import.condition.is_none()
}

impl Exports {
    fn read(session: &Session, scope: &Scope, importers: &mut Importers) -> Result<Option<Self>> {
        if session.kind(scope.owner)? != Kind::Package || !scope.imports.iter().all(plain) {
            return Ok(None);
        }
        let first = &scope.imports[0];
        let mut package = first.source;
        let mut exports = Self::default();
        while exports.packages.insert(package, None).is_none() {
            if package == scope.owner || session.kind(package)? != Kind::Package {
                return Ok(None);
            }
            let Some(info) = session.scope_for(package) else {
                return Ok(None);
            };
            let [next] = info.imports.as_slice() else {
                return Ok(None);
            };
            if !plain(next) || next.visibility != Visibility::Public {
                return Ok(None);
            }
            for &id in &session.store.get(package)?.children {
                let member = session.store.get(id)?;
                if member.owned_as_related
                    || !member.kind.is_a(Kind::Membership)
                    || member.visibility != Visibility::Public
                {
                    continue;
                }
                let Some(names) = session.settled_names(member)? else {
                    return Ok(None);
                };
                for name in names.into_iter().filter(|n| !n.is_empty()) {
                    exports
                        .members
                        .entry(name.to_owned())
                        .and_modify(|m| *m = None)
                        .or_insert(Some(id));
                }
            }
            package = next.source;
        }
        for &source in exports.packages.keys() {
            importers
                .entry(source)
                .or_default()
                .push((scope.owner, first.edge));
        }
        Ok(Some(exports))
    }

    // Only a unique declaration with a direct route is conclusive. During
    // rechecking even that import may have been taken out temporarily.
    pub(super) fn select(&self, session: &Session, scope: Handle, name: &str) -> Option<Selection> {
        let Some(member) = self.members.get(name) else {
            return Some(Selection::Missing);
        };
        let id = (*member)?;
        let item = session.store.get(id).ok()?;
        let source = item.parent?;
        let edge = self.packages.get(&source).copied().flatten()?;
        let imports = &session.scope_for(scope)?.imports;
        let i = imports
            .binary_search_by_key(&edge, |import| import.edge)
            .ok()?;
        (imports[i].source == source).then_some(Selection::Bound(item.target?, id))
    }
}
