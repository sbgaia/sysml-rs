//! Traverse imports and inherited memberships. Lookup discards rows without
//! the requested spelling.
use super::index::{matches_name, InheritanceProbe};
use super::routes::Reached;
use super::{distinct, Member, Search, Selection};
use crate::batch::{Batch, MembershipExclusions, MembershipSelection};
use crate::inheritance::Aliases;
use crate::{store::Visibility, Error, Gate, Handle, Import, Kind, Result, Session};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy)]
enum Query<'a> {
    Lookup {
        model: Option<&'a Batch>,
        include_all: bool,
        subject: Option<Handle>,
    },
    Imports {
        batch: &'a Batch,
        excluded: &'a [Handle],
    },
    Visible {
        batch: &'a Batch,
        excluded: &'a [Handle],
        recursive: bool,
        include_all: bool,
    },
    NonPrivate(Aliases),
    Inheritance {
        batch: &'a Batch,
        aliases: Aliases,
        excluded: &'a MembershipExclusions<'a>,
        selection: MembershipSelection,
    },
}

/// How a traversal reaches a namespace. Only imports leave out the ones on
/// the active path. Owned namespaces and generals are read again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    Root,
    Import,
    Owner,
    General,
}

// Each namespace contributes its own eligible set before descending into
// its owned namespaces.
enum Work<'a> {
    Enter(Handle, Via, bool, bool),
    Parent(Handle, bool),
    Children(Handle, bool),
    Visible(Handle, usize, bool, bool),
    Append(Vec<Member<'a>>),
    Generals(Handle, bool),
    Inherit(Handle, usize),
    Lineage(BTreeSet<Handle>),
    Export(Handle, usize),
    Leave(Handle),
    Reduce(usize, bool),
    Hide(usize),
    Filter(Handle, usize),
    Route(Visibility),
    Import(&'a Import),
    Named(Member<'a>, &'a Import),
    Project(usize, &'a Import, Option<Handle>),
}

impl Session {
    /// A return membership's conventional name only stands in for the name
    /// of the result it redefines.
    pub(super) fn may_take_role_name(&self, m: &crate::store::Node) -> bool {
        m.kind.is_a(Kind::FeatureMembership)
            && m.short.is_none()
            && (m.name.is_empty()
                || m.kind == Kind::ReturnParameterMembership
                    && m.target.is_none_or(|h| {
                        let item = &self.store.nodes()[h.slot()];
                        !item.has_name && item.short.is_none()
                    }))
    }

    // The member whose name this feature takes from its first redefinition,
    // owned or implied by its role.
    fn naming_member(&self, m: &crate::store::Node) -> Option<Handle> {
        let store = self.store.nodes();
        let feature = m.target?;
        let item = &store[feature.slot()];
        if !item.may_redefine || !self.may_take_role_name(m) {
            return None;
        }
        let owned = item
            .children
            .iter()
            .map(|id| &store[id.slot()])
            .find(|e| e.kind.is_a(Kind::Redefinition) && e.source == Some(feature));
        let general = match owned {
            Some(edge) => edge.target?,
            None => *self.role_redefinitions.get(&feature)?.first()?,
        };
        store[general.slot()].parent
    }

    pub(crate) fn member_names<'a>(
        &'a self,
        m: &'a crate::store::Node,
        target: Option<Handle>,
    ) -> Result<[&'a str; 2]> {
        let item = target.map(|h| &self.store.nodes()[h.slot()]);
        let fallback = item.filter(|_| m.kind.is_a(Kind::OwningMembership));
        // A role supplies the same name before and after the implicit
        // redefinition is installed. It never becomes a declaration.
        let mut names = m;
        let mut seen = BTreeSet::new();
        while let Some(source) = self.naming_member(names).filter(|&h| seen.insert(h)) {
            names = self.store.get(source)?;
        }
        let long = if names.name.is_empty() {
            fallback.map_or("", |n| n.name.as_str())
        } else {
            &names.name
        };
        let short = names
            .short
            .as_deref()
            .or_else(|| fallback.and_then(|n| n.short.as_deref()));
        Ok([long, short.unwrap_or("")])
    }

    fn member(&self, membership: Handle, target: Option<Handle>) -> Result<Member<'_>> {
        let m = self.store.get(membership)?;
        Ok(Member {
            membership,
            target,
            names: self.member_names(m, target)?,
            visibility: m.visibility,
            owned: true,
            gate: Gate::Yes,
            kind: target.map(|h| self.store.nodes()[h.slot()].kind),
            dependency: target.is_none().then_some(membership),
        })
    }

    // The same row with the membership in place of an open target, and back.
    fn unlisted(row: &Member<'_>, aliases: Aliases) -> Result<(Handle, Handle)> {
        match row.target.filter(|_| row.gate == Gate::Yes) {
            Some(target) => Ok((row.membership, target)),
            None if aliases != Aliases::Settled => Ok((row.membership, row.membership)),
            None => Err(Error::Pending),
        }
    }

    fn listed(&self, membership: Handle, target: Handle) -> Result<Member<'_>> {
        if membership != target {
            return self.member(membership, Some(target));
        }
        let row = self.member(membership, self.store.get(membership)?.target)?;
        Ok(Member {
            target: None,
            kind: None,
            dependency: Some(membership),
            ..row
        })
    }

    pub(super) fn membership(&self, id: Handle) -> Result<Option<Member<'_>>> {
        let member = self.store.get(id)?;
        if member.owned_as_related || !member.kind.is_a(Kind::Membership) {
            return Ok(None);
        }
        self.member(id, member.target).map(Some)
    }

    pub(crate) fn owned(&self, scope: Handle) -> Result<Vec<Member<'_>>> {
        let mut members = vec![];
        for &id in &self.store.narrow(scope, Kind::Namespace)?.children {
            if let Some(row) = self.membership(id)? {
                if row.names != ["", ""] {
                    members.push(row);
                }
            }
        }
        Ok(members)
    }

    pub(crate) fn select_local(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        model: Option<&Batch>,
    ) -> Result<Selection> {
        self.select_except(scope, key, search, model, None)
    }

    /// Select a member for a reference made by `subject`. The spelling an
    /// unnamed feature takes from this very reference is not a declaration.
    /// It cannot hide an inherited or imported member of that name. An alias
    /// is itself the subject. It neither supplies nor hides its own target.
    pub(crate) fn select_except(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        model: Option<&Batch>,
        subject: Option<Handle>,
    ) -> Result<Selection> {
        let public = search == Search::Visible;
        if key.is_empty() {
            return Err(Error::Unsupported);
        }
        // Direct declarations precede imported and inherited candidates and
        // cannot be suppressed by an import.
        let owner = self.store.narrow(scope, Kind::Namespace)?;
        let mut direct = Vec::new();
        let index = self.names_in(scope);
        let candidates = index.as_deref().map(|i| i.candidates([key], false));
        let mut skip = Borrowed::new(subject);
        for &id in candidates.as_deref().unwrap_or(&owner.children) {
            if let Some(row) = self.membership(id)? {
                if row.names.contains(&key) && !skip.covers(self, &row) {
                    direct.push(row);
                    // resolveLocal and resolveVisible take the first membership.
                    // Duplicate names remain a validation finding.
                    if owner.parent.is_some() && (!public || row.visibility == Visibility::Public) {
                        break;
                    }
                }
            }
        }
        if direct
            .iter()
            .any(|m| !public || m.visibility == Visibility::Public)
        {
            // The members of a root namespace are also global names. A tie
            // between them stays open, as it does between two files.
            let first = direct[0].kind;
            if owner.parent.is_none()
                && direct[1..].iter().any(|m| match (first, m.kind) {
                    (Some(a), Some(b)) => a.comparable(b),
                    _ => true,
                })
            {
                return Ok(Selection::Pending(Vec::new()));
            }
            return Self::select_key(direct, key, public);
        }
        if !public && subject.is_none() && owner.kind == Kind::Package {
            if let Some(exports) = index
                .as_deref()
                .and_then(|i| i.imports.as_ref())
                .and_then(|i| i.exports.as_ref())
            {
                if let Some(answer) = exports.select(self, scope, key) {
                    return Ok(answer);
                }
            }
        }
        let rows = if self.scope_for(scope).is_none_or(|s| s.imports.is_empty()) {
            if owner.kind.is_a(Kind::Type)
                && InheritanceProbe::default().may_match(self, scope, &[key])?
            {
                for (id, target) in self.inherited_for(scope, Some(key), subject)? {
                    let row = self.listed(id, target)?;
                    if row.names.contains(&key) {
                        direct.push(row);
                    }
                }
            }
            direct
        } else {
            self.rows_except(scope, key, public, model, subject)?
        };
        Self::select_key(rows, key, public)
    }

    pub(crate) fn local_rows(
        &self,
        scope: Handle,
        key: &str,
        public: bool,
        model: Option<&Batch>,
    ) -> Result<Vec<Member<'_>>> {
        self.rows_except(scope, key, public, model, None)
    }

    pub(crate) fn rows_except(
        &self,
        scope: Handle,
        key: &str,
        public: bool,
        model: Option<&Batch>,
        subject: Option<Handle>,
    ) -> Result<Vec<Member<'_>>> {
        let query = Query::Lookup {
            model,
            include_all: !public,
            subject,
        };
        let mut rows = self.expand(scope, query, &[key])?;
        rows.retain(|row| row.names.contains(&key));
        Ok(rows)
    }

    pub(crate) fn visible_memberships(
        &self,
        batch: &Batch,
        receiver: Handle,
        excluded: &[Handle],
        recursive: bool,
        include_all: bool,
    ) -> Result<Vec<Handle>> {
        let rows = self.expand(
            receiver,
            Query::Visible {
                batch,
                excluded,
                recursive,
                include_all,
            },
            &[],
        )?;
        let mut results = Vec::new();
        let mut seen = HashSet::new();
        for row in rows {
            if seen.insert(row.membership) {
                if row.gate == Gate::Pending {
                    return Err(Error::Pending);
                }
                results.push(row.membership);
            }
        }
        Ok(results)
    }

    pub(crate) fn imported_memberships(
        &self,
        batch: &Batch,
        receiver: Handle,
        excluded: &[Handle],
    ) -> Result<Vec<Handle>> {
        let routes = self.import_routes(batch, receiver, excluded, None)?;
        Ok(routes.into_iter().map(|r| r.membership).collect())
    }

    // An import's visibility belongs to the route into this namespace.
    // Choose the first route of the requested visibility for each membership.
    pub(crate) fn import_routes(
        &self,
        batch: &Batch,
        receiver: Handle,
        excluded: &[Handle],
        visibility: Option<Visibility>,
    ) -> Result<Vec<Member<'_>>> {
        let selected = |v| visibility.is_none_or(|wanted| wanted == v);
        if self
            .scope_for(receiver)
            .is_none_or(|s| !s.imports.iter().any(|i| selected(i.visibility)))
        {
            batch.require_import_inputs(receiver, visibility, || false)?;
            return Ok(Vec::new());
        }
        let rows = self.expand(receiver, Query::Imports { batch, excluded }, &[])?;
        let imported = |r: &Member<'_>| !r.owned && selected(r.visibility);
        batch.require_import_inputs(receiver, visibility, || rows.iter().any(imported))?;
        let mut seen = HashSet::new();
        let mut routes = distinct(&rows);
        if routes
            .iter()
            .any(|row| imported(row) && row.gate == Gate::Pending)
        {
            return Err(Error::Pending);
        }
        routes.retain(|row| imported(row) && seen.insert(row.membership));
        Ok(routes)
    }

    pub(crate) fn type_memberships(
        &self,
        batch: &Batch,
        receiver: Handle,
        excluded: &MembershipExclusions<'_>,
        selection: MembershipSelection,
    ) -> Result<Vec<Handle>> {
        let rows =
            self.type_membership_rows(batch, receiver, excluded, selection, Aliases::Settled)?;
        Ok(rows.into_iter().map(|m| m.membership).collect())
    }

    fn type_membership_rows(
        &self,
        batch: &Batch,
        receiver: Handle,
        excluded: &MembershipExclusions<'_>,
        selection: MembershipSelection,
        aliases: Aliases,
    ) -> Result<Vec<Member<'_>>> {
        self.expand(
            receiver,
            Query::Inheritance {
                batch,
                aliases,
                excluded,
                selection,
            },
            &[],
        )
    }

    // KerML 8.3.3.1.10 Type::visibleMemberships uses isRecursive as
    // excludeImplied. Reuse the enumeration walk so indirect generals,
    // redefinitions and re-exports are handled before projecting names.
    fn recursive_inherited(
        &self,
        batch: &Batch,
        receiver: Handle,
        active: &BTreeSet<Handle>,
        subject: Option<Handle>,
    ) -> Result<Vec<Member<'_>>> {
        let namespaces = active.iter().copied().collect::<Vec<_>>();
        let excluded = MembershipExclusions {
            namespaces: &namespaces,
            exclude_implied: true,
            ..Default::default()
        };
        let selection = MembershipSelection::Inherited;
        self.type_membership_rows(
            batch,
            receiver,
            &excluded,
            selection,
            Aliases::Open(subject),
        )
    }

    // Collect public and protected members of a general in the same
    // iterative traversal as its imports. An import can itself reach a
    // type whose own general contributes an imported membership.
    pub(crate) fn inheritable_members(
        &self,
        receiver: Handle,
        aliases: Aliases,
    ) -> Result<Vec<(Handle, Handle)>> {
        let rows = self.expand(receiver, Query::NonPrivate(aliases), &[])?;
        rows.into_iter()
            .map(|m| Self::unlisted(&m, aliases))
            .collect()
    }

    // Type::nonPrivateMemberships orders declarations before imports
    // within each visibility, followed by the inherited members.
    fn non_private<'a>(
        &'a self,
        owner: Handle,
        local: &[Member<'a>],
        aliases: Aliases,
    ) -> Result<Vec<Member<'a>>> {
        let direct =
            |row: &Member<'_>| self.store.nodes()[row.membership.slot()].parent == Some(owner);
        let imported = if local.iter().any(|r| !r.owned) {
            distinct(local)
        } else {
            Vec::new()
        };
        let mut group = Vec::new();
        for visibility in [Visibility::Public, Visibility::Protected] {
            group.extend(
                local
                    .iter()
                    .copied()
                    .filter(|r| r.owned && direct(r) && r.visibility == visibility),
            );
            for row in imported
                .iter()
                .filter(|r| !r.owned && r.visibility == visibility)
            {
                if row.gate == Gate::Pending && aliases == Aliases::Settled {
                    return Err(Error::Pending);
                }
                group.push(*row);
            }
        }
        group.extend(local.iter().copied().filter(|r| r.owned && !direct(r)));
        let mut seen = HashSet::new();
        group.retain(|r| seen.insert(r.membership));
        Ok(group)
    }

    // Most traversals are short. A long one may reach the same namespaces
    // along many routes, so try to read each of them once before following
    // every route.
    fn expand<'a>(
        &'a self,
        root: Handle,
        query: Query<'_>,
        names: &[&str],
    ) -> Result<Vec<Member<'a>>> {
        let limit = self.store.nodes().len().max(1 << 16);
        let mut spellings = std::borrow::Cow::Borrowed(names);
        loop {
            let mut extra = Vec::new();
            let mut run =
                |limit, once| self.expand_routes(root, query, &spellings, limit, once, &mut extra);
            let mut result = run(1024, None);
            if matches!(result, Err(Error::Limit)) {
                result = run(limit, Some(Reached::default()));
                if matches!(result, Err(Error::Limit)) {
                    result = run(limit, None);
                }
            }
            if extra.is_empty() || result.is_err() {
                return result;
            }
            spellings.to_mut().extend(extra);
        }
    }

    fn expand_routes<'a>(
        &'a self,
        root: Handle,
        query: Query<'_>,
        names: &[&str],
        mut left: usize,
        mut once: Option<Reached>,
        extra: &mut Vec<&'a str>,
    ) -> Result<Vec<Member<'a>>> {
        let enumerate = !matches!(query, Query::Lookup { .. });
        let (batch, excluded) = match query {
            Query::Visible {
                batch, excluded, ..
            }
            | Query::Imports { batch, excluded } => (Some(batch), excluded),
            Query::Inheritance {
                batch, excluded, ..
            } => (Some(batch), excluded.namespaces),
            _ => (None, &[][..]),
        };
        let (query_model, subject) = match query {
            Query::Lookup { model, subject, .. } => (model, subject),
            _ => (batch, None),
        };
        let aliases = match query {
            Query::NonPrivate(aliases) | Query::Inheritance { aliases, .. } => aliases,
            Query::Lookup { .. } => Aliases::Open(subject),
            _ => Aliases::Settled,
        };
        let filter_model = query_model.filter(|model| model.is_bound());
        let mut active = BTreeSet::new();
        // The types on the current inheritance path. The inheritance of each
        // visible type starts afresh (KerML 8.3.3.1.10 visibleMemberships).
        let mut lineage = BTreeSet::new();
        let mut work = vec![match query {
            Query::Inheritance {
                selection,
                excluded,
                ..
            } => {
                lineage.extend(excluded.types);
                if selection == MembershipSelection::NonPrivate {
                    lineage.remove(&root);
                    Work::Parent(root, excluded.exclude_implied)
                } else {
                    // Start with just the generals. A cycle cannot make the
                    // receiver a contributor to its own inherited members.
                    active.insert(root);
                    lineage.insert(root);
                    Work::Generals(root, excluded.exclude_implied)
                }
            }
            Query::NonPrivate(_) => Work::Parent(root, false),
            Query::Imports { .. } => Work::Enter(root, Via::Root, false, true),
            Query::Visible {
                recursive,
                include_all,
                ..
            } => Work::Enter(root, Via::Root, recursive, include_all),
            Query::Lookup { include_all, .. } => Work::Enter(root, Via::Root, false, include_all),
        }];
        let mut inherited_names = InheritanceProbe::default();
        // A miss through explicit specializations cannot prune a later
        // nonrecursive import that also follows implied specializations.
        let mut explicit_names = InheritanceProbe {
            explicit: query_model,
            ..Default::default()
        };
        let mut rows: Vec<Member<'_>> = vec![];
        while let Some(step) = work.pop() {
            match step {
                Work::Parent(h, explicit) => {
                    if lineage.insert(h) {
                        work.push(Work::Export(h, rows.len()));
                        work.push(Work::Enter(h, Via::General, explicit, true));
                    }
                }
                Work::Export(h, mark) => {
                    lineage.remove(&h);
                    if let Query::Inheritance { batch, .. } = query {
                        for visibility in [Visibility::Public, Visibility::Protected] {
                            batch.require_import_inputs(h, Some(visibility), || {
                                rows[mark..]
                                    .iter()
                                    .any(|r| !r.owned && r.visibility == visibility)
                            })?;
                        }
                    }
                    let members = self.non_private(h, &rows[mark..], aliases)?;
                    rows.truncate(mark);
                    rows.extend(members);
                }
                Work::Generals(scope, explicit) => {
                    if let Some(model) = batch {
                        if !explicit {
                            model.require_membership_inputs(scope)?;
                        }
                    }
                    let explicit = batch.filter(|_| explicit);
                    let generals = self.generals_for(scope, explicit)?;
                    if !generals.is_empty() {
                        if once.is_some() {
                            return Reached::give_up();
                        }
                        work.push(Work::Inherit(scope, rows.len()));
                        for general in generals.into_iter().rev() {
                            work.push(Work::Parent(general, explicit.is_some()));
                        }
                    }
                }
                Work::Lineage(outer) => lineage = outer,
                Work::Inherit(h, mark) => {
                    let mut inherited = std::collections::VecDeque::new();
                    let mut seen = HashSet::new();
                    for row in rows.drain(mark..) {
                        if seen.insert(row.membership) {
                            inherited.push_back(Self::unlisted(&row, aliases)?);
                        }
                    }
                    // Inheritable memberships are masked at every ancestor
                    // but preserve all candidates at the receiver itself,
                    // which is the last step.
                    if !work.is_empty()
                        || !matches!(
                            query,
                            Query::Inheritance {
                                selection: MembershipSelection::Inheritable,
                                ..
                            }
                        )
                    {
                        self.remove_redefined(Some(h), &mut inherited, &mut true)?;
                    }
                    for (id, target) in inherited {
                        rows.push(self.listed(id, target)?);
                    }
                }
                Work::Enter(scope, via, recursive, include_all) => {
                    let imported = once.as_mut().filter(|_| via != Via::Root);
                    let mut read_before = false;
                    if let Some(reached) = imported {
                        read_before = !reached.enter(scope, recursive, include_all)?;
                        // Whether such an import matters depends on the route.
                        if query_model.is_some_and(|m| m.has_pending_imports(scope)) {
                            return Reached::give_up();
                        }
                    }
                    // Recursive lookup in a batch follows only explicit generals.
                    // Without children or imports this branch contributes nothing.
                    // It still counts against the route limit in traversal order.
                    if via == Via::Owner
                        && !enumerate
                        && query_model.is_some()
                        && self.store.get(scope)?.children.is_empty()
                        && self.scope_for(scope).is_none()
                    {
                        left = left.checked_sub(1).ok_or(Error::Limit)?;
                        continue;
                    }
                    let added = !read_before && active.insert(scope);
                    if !added && via == Via::Import {
                        continue;
                    }
                    left = left.checked_sub(1).ok_or(Error::Limit)?;
                    let mark = rows.len();
                    if via == Via::General {
                        // Its own generals may import from it.
                        work.push(Work::Generals(scope, recursive));
                    }
                    if added {
                        work.push(Work::Leave(scope));
                    }
                    if via != Via::General {
                        if batch.is_some()
                            && (via != Via::Root || matches!(query, Query::Visible { .. }))
                        {
                            work.push(Work::Visible(scope, mark, recursive, include_all));
                        } else {
                            if recursive {
                                work.push(Work::Children(scope, include_all));
                            }
                            if via != Via::Root {
                                work.push(Work::Reduce(mark, include_all));
                            }
                        }
                    }
                    let children = &self.store.narrow(scope, Kind::Namespace)?.children;
                    let index = (!enumerate).then(|| self.names_in(scope)).flatten();
                    let candidates = index
                        .as_deref()
                        .map(|index| index.candidates(names.iter().copied(), false));
                    let mut skip = Borrowed::new(subject.filter(|_| scope == root));
                    for &id in candidates.as_deref().unwrap_or(children) {
                        if aliases == Aliases::Open(Some(id)) {
                            continue;
                        }
                        if let Some(row) = self.membership(id)? {
                            if enumerate || (matches_name(&row, names) && !skip.covers(self, &row))
                            {
                                rows.push(row);
                            }
                        }
                    }
                    if !enumerate && self.kind(scope)?.is_a(Kind::Type) {
                        if let Some(model) = query_model.filter(|_| recursive) {
                            if explicit_names.may_match(self, scope, names)? {
                                let inherited =
                                    self.recursive_inherited(model, scope, &active, subject)?;
                                rows.extend(
                                    inherited.into_iter().filter(|row| matches_name(row, names)),
                                );
                            }
                        } else if inherited_names.may_match(self, scope, names)? {
                            for (membership, target) in self.inherited_for(scope, None, subject)? {
                                let row = self.listed(membership, target)?;
                                if matches_name(&row, names) {
                                    rows.push(row);
                                }
                            }
                        }
                    }
                    // A private import can hide a public one before visibility is applied.
                    if let Some(s) = self.scope_for(scope).filter(|s| {
                        include_all || s.imports.iter().any(|i| i.visibility == Visibility::Public)
                    }) {
                        work.push(Work::Hide(mark));
                        if s.needs_filter_evaluation() {
                            work.push(Work::Filter(scope, mark));
                        }
                        let few = index.as_deref().and_then(|index| index.imports.as_ref());
                        let few = few.map(|imports| imports.candidates(s, names.iter().copied()));
                        let follow = |import: &'a Import| {
                            work.push(Work::Import(import));
                            if via == Via::Root && once.is_some() {
                                work.push(Work::Route(import.visibility));
                            }
                        };
                        match few {
                            Some(few) => few.into_iter().rev().for_each(follow),
                            None => s.imports.iter().rev().for_each(follow),
                        }
                    }
                    // Only owned members mask imports in Namespace::importedMemberships.
                    // Inherited members also mask imports during lookup.
                    let imports_only = via == Via::Root && matches!(query, Query::Imports { .. });
                    if enumerate
                        && !imports_only
                        && via != Via::General
                        && self.kind(scope)?.is_a(Kind::Type)
                    {
                        let fresh = BTreeSet::from([scope]);
                        work.push(Work::Lineage(std::mem::replace(&mut lineage, fresh)));
                        work.push(Work::Generals(scope, recursive));
                    }
                }
                Work::Children(scope, include_all) => {
                    // Only owned namespaces participate. Never recursively
                    // follow a namespace alias or an imported namespace.
                    for &id in self
                        .store
                        .narrow(scope, Kind::Namespace)?
                        .children
                        .iter()
                        .rev()
                    {
                        let relation = self.store.get(id)?;
                        if relation.owned_as_related
                            || !relation.kind.is_a(Kind::OwningMembership)
                            || (!include_all && relation.visibility != Visibility::Public)
                        {
                            continue;
                        }
                        if let Some(target) = relation.target {
                            if self.kind(target)?.is_a(Kind::Namespace) {
                                work.push(Work::Enter(target, Via::Owner, true, include_all));
                            }
                        }
                    }
                }
                Work::Visible(scope, mark, recursive, include_all) => {
                    // Inherited members follow any recursive children in the
                    // visible result.
                    let local = &rows[mark..];
                    if let Some(model) = batch {
                        model.require_import_inputs(
                            scope,
                            (!include_all).then_some(Visibility::Public),
                            || {
                                local
                                    .iter()
                                    .any(|r| !r.owned && r.visibility == Visibility::Public)
                            },
                        )?;
                    }
                    let mut visible = Vec::new();
                    let mut inherited = Vec::new();
                    for row in local
                        .iter()
                        .filter(|r| r.owned && (include_all || r.visibility == Visibility::Public))
                    {
                        if self.store.get(row.membership)?.parent == Some(scope) {
                            visible.push(*row);
                        } else {
                            inherited.push(*row);
                        }
                    }
                    if local.iter().any(|r| !r.owned) {
                        visible.extend(distinct(local).into_iter().filter(|r| {
                            !r.owned && (include_all || r.visibility == Visibility::Public)
                        }));
                    }
                    rows.truncate(mark);
                    rows.extend(visible);
                    if recursive {
                        if !inherited.is_empty() {
                            work.push(Work::Append(inherited));
                        }
                        work.push(Work::Children(scope, include_all));
                    } else {
                        rows.extend(inherited);
                    }
                }
                Work::Append(inherited) => rows.extend(inherited),
                Work::Leave(scope) => {
                    active.remove(&scope);
                }
                Work::Hide(mark) => {
                    // A clash on either spelling hides both. A keyed lookup
                    // must also ask for the other spelling before it settles.
                    if !enumerate {
                        for row in rows[mark..].iter().filter(|r| !r.owned) {
                            for name in row.names {
                                if !name.is_empty()
                                    && !names.contains(&name)
                                    && !extra.contains(&name)
                                {
                                    extra.push(name);
                                }
                            }
                        }
                    }
                    crate::eligibility::hide_conflicts(&mut rows, mark);
                }
                Work::Reduce(mark, include_all) => {
                    let source = distinct(&rows[mark..]);
                    rows.truncate(mark);
                    rows.extend(
                        source
                            .into_iter()
                            .filter(|m| include_all || m.visibility == Visibility::Public),
                    );
                }
                Work::Filter(scope, mark) => {
                    // Rejected imports do not compete for a name.
                    let candidates = distinct(&rows[mark..]);
                    rows.truncate(mark);
                    for mut row in candidates {
                        if !row.owned {
                            let answer = match (filter_model, row.target) {
                                (Some(model), Some(target)) => {
                                    model.include_as_member(scope, target)
                                }
                                _ => Err(Error::Pending),
                            };
                            match answer {
                                Ok(true) => {}
                                Ok(false) => continue,
                                Err(Error::Pending) => row.gate = Gate::Pending,
                                Err(e) => return Err(e),
                            }
                        }
                        rows.push(row);
                    }
                }
                Work::Route(visibility) => {
                    if let Some(reached) = &mut once {
                        reached.visibility = Some(visibility);
                    }
                }
                Work::Import(import) => {
                    // A condition can leave rows undecided.
                    if once.is_some() && import.condition.is_some() {
                        return Reached::give_up();
                    }
                    if import.condition == Some(Gate::No) {
                        continue;
                    }
                    if subject.is_some()
                        && (import.resolved == subject || subject == Some(import.edge))
                    {
                        continue;
                    }
                    if let Some(id) = import.resolved {
                        // A bound import identifies the exact membership, even
                        // when its qualifier was itself a re-export.
                        let member = self.store.get(id)?;
                        if member.parent.is_none() || member.owned_as_related {
                            return Err(Error::Pending);
                        }
                        let m = self.membership(id)?.ok_or(Error::WrongKind)?;
                        work.push(Work::Named(m, import));
                    } else if !excluded.contains(&import.source) {
                        work.push(Work::Project(rows.len(), import, None));
                        work.push(Work::Enter(
                            import.source,
                            Via::Import,
                            import.recursive,
                            import.include_all,
                        ));
                    }
                }
                Work::Named(m, import) => {
                    work.push(Work::Project(rows.len(), import, m.dependency));
                    if enumerate || matches_name(&m, names) {
                        rows.push(m);
                    }
                    if import.recursive {
                        let target = m.target.ok_or(Error::Pending)?;
                        if !excluded.contains(&target) && self.kind(target)?.is_a(Kind::Namespace) {
                            work.push(Work::Enter(target, Via::Import, true, import.include_all));
                        }
                    }
                }
                Work::Project(mark, import, dependency) => {
                    for row in &mut rows[mark..] {
                        row.visibility = import.visibility;
                        row.owned = false;
                        row.dependency = row.dependency.or(dependency);
                    }
                }
            }
        }
        Ok(rows)
    }
}

// Skip the row of the feature or alias that makes a reference, and any later sibling
// named by a reference of its own. Two such siblings with one spelling
// would otherwise wait for each other. The first of them stays visible to
// the second.
struct Borrowed {
    subject: Option<Handle>,
    passed: bool,
}

impl Borrowed {
    fn new(subject: Option<Handle>) -> Self {
        Self {
            subject,
            passed: false,
        }
    }

    /// Call in declaration order, for rows with the requested spelling.
    fn covers(&mut self, model: &Session, row: &Member<'_>) -> bool {
        let Some(subject) = self.subject else {
            return false;
        };
        if row.membership == subject {
            return true;
        }
        let Some(target) = row.target else {
            return false;
        };
        if target == subject {
            self.passed = true;
            return true;
        }
        let nodes = model.store.nodes();
        let node = &nodes[target.slot()];
        let owns = |kind| {
            node.children.iter().any(|h| {
                let edge = &nodes[h.slot()];
                !edge.owned_as_related && edge.kind.is_a(kind)
            })
        };
        self.passed
            && !node.has_name
            && node.short.is_none()
            && owns(Kind::ReferenceSubsetting)
            && !owns(Kind::Redefinition)
    }
}
