//! Public namespace queries on a bound graph.
use super::{Batch, Error, Handle, Kind, Result, Search, Selection};

impl Batch {
    /// Resolve a decoded name here, then outward and globally. A
    /// successful lookup returns the element and the membership naming it.
    pub fn resolve_local(&self, scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>> {
        self.session.store.narrow(scope, Kind::Namespace)?;
        self.require_bound()?;
        if name.is_empty() {
            return Ok(None);
        }
        self.query_name(Some(scope), name, self.has_unresolved())
    }

    /// Look up a single decoded name visible from outside this namespace.
    pub fn resolve_visible(&self, scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>> {
        self.session.store.narrow(scope, Kind::Namespace)?;
        self.require_bound()?;
        if name.is_empty() {
            return Ok(None);
        }
        let found = self.query_member(scope, name, Search::Visible, self.has_unresolved())?;
        if self.has_unresolved() {
            self.require_lookup(scope, name, true, found, found.is_none())?;
        }
        Ok(found)
    }

    /// Look up an element by qualified name. Use [Self::resolve_global] when
    /// the naming membership (for example an alias) also matters.
    pub fn find(&self, name: &str) -> Result<Option<Handle>> {
        Ok(self.resolve_global(name)?.map(|(element, _)| element))
    }

    /// Resolve a qualified name in source syntax, starting in the global namespace.
    pub fn resolve_global(&self, name: &str) -> Result<Option<(Handle, Handle)>> {
        self.resolve_path(None, name, true, self.has_unresolved())
    }

    /// Namespace::resolveGlobal uses the effective global scope of its receiver.
    pub fn resolve_global_from(
        &self,
        scope: Handle,
        name: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        self.session.store.narrow(scope, Kind::Namespace)?;
        self.resolve_path(Some(scope), name, true, false)
    }

    /// Resolve a qualified name in source syntax, including optional `$::`.
    pub fn resolve(&self, scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>> {
        self.session.store.narrow(scope, Kind::Namespace)?;
        self.resolve_path(Some(scope), name, false, self.has_unresolved())
    }

    pub(in crate::batch) fn resolve_path(
        &self,
        scope: Option<Handle>,
        name: &str,
        global: bool,
        check: bool,
    ) -> Result<Option<(Handle, Handle)>> {
        self.require_bound()?;
        let path = crate::builder::path::segments(name)?;
        let (head, tail) = path.parts.split_first().ok_or(Error::Missing)?;
        let pair = if global || path.global {
            self.global(scope, head)?
        } else {
            self.query_name(scope, head, check)?
        };
        let Some(pair) = pair else {
            return Ok(None);
        };
        if !check {
            return self.qualify(pair, tail, None);
        }
        let mut found = pair;
        for key in tail {
            if !self.kind(found.0)?.is_a(Kind::Namespace) {
                return Ok(None);
            }
            let Some(next) = self.resolve_visible(found.0, key)? else {
                return Ok(None);
            };
            found = next;
        }
        Ok(Some(found))
    }

    // On a miss, require_lookup checks the actual spellings of pending
    // imports. The binder's settled() checks the whole import list.
    fn query_member(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        check: bool,
    ) -> Result<Option<(Handle, Handle)>> {
        if !check || !self.has_pending_imports(scope) {
            return self.local(scope, key, search, None);
        }
        let selected = self.session.select_local(scope, key, search, Some(self))?;
        if matches!(selected, Selection::Missing) {
            return Ok(None);
        }
        self.settled(scope, key, search, selected, None)
    }

    // Find what a pending named import can select, an alias or members behind
    // an undecided filter, without asking the import itself to settle the
    // lookup of its qualifier.
    pub(in crate::batch) fn import_candidates(&self, site: &super::Site) -> Option<Vec<Handle>> {
        let (mut last, tail) = site.path.parts.split_first()?;
        let head = last;
        let mut scope = self.import_namespace(site.owner);
        let mut space = site.owner;
        let mut selected = loop {
            let Some(h) = scope.filter(|_| !site.path.global) else {
                let (t, m) = self.global(Some(site.owner), head).ok()??;
                break Selection::Bound(t, m);
            };
            space = h;
            let row = self
                .session
                .select_local(h, head, Search::Lexical, Some(self))
                .ok()?;
            if !matches!(row, Selection::Missing) {
                break row;
            }
            scope = self.owner_through(h, Kind::OwningMembership, Kind::Namespace);
        };
        for key in tail {
            let Selection::Bound(h, _) = selected else {
                return None;
            };
            (space, last) = (h, key);
            selected = self
                .session
                .select_local(h, key, self.qualification_search(Some(site)), Some(self))
                .ok()?;
        }
        match selected {
            Selection::Deferred(m) => Some(vec![m]),
            Selection::Pending(_) => {
                let mut rows = self
                    .session
                    .local_rows(space, last, false, Some(self))
                    .ok()?;
                rows.retain(|m| m.names.contains(&last.as_str()));
                Some(rows.iter().map(|m| m.membership).collect())
            }
            _ => None,
        }
    }

    // Public resolveLocal follows owningNamespace, including the receiver
    // and its valued feature. A textual valuation instead starts outside
    // that feature to avoid capturing the name it is defining.
    pub(in crate::batch) fn query_name(
        &self,
        mut scope: Option<Handle>,
        key: &str,
        check: bool,
    ) -> Result<Option<(Handle, Handle)>> {
        let start = scope;
        while let Some(namespace) = scope {
            let kind = self.kind(namespace)?;
            let found = if kind.is_a(Kind::InvocationExpression) {
                self.invocation_member(namespace, kind, key)?
            } else {
                self.query_member(namespace, key, Search::Lexical, check)?
            };
            if check {
                self.require_lookup(namespace, key, false, found, false)?;
            }
            if found.is_some() {
                return Ok(found);
            }
            scope = self.owner_through(namespace, Kind::OwningMembership, Kind::Namespace);
        }
        let found = self.global(start, key)?;
        // The member of an import whose name is missing can have any second
        // name. That only matters where nothing else has this one.
        let mut scope = start.filter(|_| check && found.is_none());
        while let Some(namespace) = scope {
            self.require_lookup(namespace, key, false, None, true)?;
            scope = self.owner_through(namespace, Kind::OwningMembership, Kind::Namespace);
        }
        Ok(found)
    }

    // Anonymous inputs and results derive their names from redefinitions,
    // which may still be implicit. Never expose the binder's spelling hints.
    fn invocation_member(
        &self,
        call: Handle,
        kind: Kind,
        key: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        // Until the dot function is known its parameters can still shadow a
        // spelling in the surrounding namespace.
        if kind == Kind::FeatureChainExpression
            && !self.is_expanded()
            && self.instantiated_type(call)?.is_none()
        {
            return Err(Error::Pending);
        }
        let names = self.names()?;
        for &id in self.children(call)? {
            let member = self.session.store.get(id)?;
            if member.kind.is_a(Kind::ParameterMembership)
                && (names.member_name(id)? == Some(key)
                    || names.member_short_name(id)? == Some(key))
            {
                let target = member.target.ok_or(Error::Pending)?;
                return Ok(Some((target, id)));
            }
        }
        if let Some((element, member)) = self.local(call, key, Search::Lexical, None)? {
            if self.parent(member)? != Some(call)
                || !self.kind(member)?.is_a(Kind::ParameterMembership)
            {
                return Ok(Some((element, member)));
            }
        }
        Ok(None)
    }
}
