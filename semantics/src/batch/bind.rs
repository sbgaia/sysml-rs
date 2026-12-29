mod arguments;
pub(super) mod changes;
mod imports;
mod incremental;
mod passed;
pub(super) use passed::PassedNames;
pub(super) mod queries;
mod recheck;
mod redefinitions;
mod rounds;
mod schedule;
mod supplied;
use super::{reference_route, Batch, Field, Site};
use crate::builder::ReferenceRoute;
use crate::inheritance::Aliases;
use crate::lookup::{ScopeNames, Search, Selection};
use crate::{Error, Handle, Kind, Result, Session};
use changes::{Changes, Previous};
pub(super) use rounds::Rounds;

impl Batch {
    pub fn inherited(&self, receiver: Handle) -> Result<Vec<(Handle, Handle)>> {
        if !self.bound {
            return Err(Error::Pending);
        }
        self.session.inherited(receiver)
    }

    /// Retain the identity of the membership as well as the element. A
    /// MembershipImport refers to the former even when the member is an alias.
    ///
    /// The global namespace depends on the root of the starting element. A
    /// model uses its libraries, but its own roots are not available to them
    /// (KerML 8.2.3.5.2). Without a start every root is searched.
    pub(super) fn global(
        &self,
        start: Option<Handle>,
        key: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        self.global_except(start, key, None)
    }

    // A reference can name its own root usage. That spelling cannot hide
    // the root member it was taken from, in this source or in another.
    pub(super) fn global_except(
        &self,
        start: Option<Handle>,
        key: &str,
        subject: Option<Handle>,
    ) -> Result<Option<(Handle, Handle)>> {
        let Some(members) = self.roots.get(key) else {
            return Ok(None);
        };
        // A library-only spelling needs no ownership walk. For a mixed
        // spelling select the available memberships before testing uniqueness.
        let models = match start {
            Some(h)
                if self.has_library
                    && !members.model.is_empty()
                    && self.in_library_source(h)? =>
            {
                &[][..]
            }
            _ => members.model.as_slice(),
        };
        let mut found = None;
        for &member in members.library.iter().chain(models) {
            let target = self.session.store.get(member)?.target;
            if target.is_some() && target == subject || Some(member) == subject {
                continue;
            }
            if found.replace((target, member)).is_some() {
                return Err(Error::Pending);
            }
        }
        let Some((target, member)) = found else {
            return Ok(None);
        };
        let target = target.ok_or(Error::Pending)?;
        Ok(Some((target, member)))
    }

    pub(super) fn local(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        subject: Option<Handle>,
    ) -> Result<Option<(Handle, Handle)>> {
        let selected = self.session.select_local(scope, key, search, Some(self))?;
        self.settled(scope, key, search, selected, subject)
    }

    /// The member of a scope for the reference that excludes this element.
    pub(super) fn local_except(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        excluded: Option<Handle>,
    ) -> Result<Option<(Handle, Handle)>> {
        let selected = self.select_other(scope, key, search, excluded)?;
        self.settled(scope, key, search, selected, None)
    }

    // An import or a general can lead back to the excluded feature.
    fn select_other(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        excluded: Option<Handle>,
    ) -> Result<Selection> {
        let session = &self.session;
        let found = session.select_except(scope, key, search, Some(self), excluded)?;
        let Some(h) = excluded else { return Ok(found) };
        let returns = match &found {
            Selection::Bound(target, _) => *target == h,
            Selection::Pending(targets) => targets.contains(&h),
            _ => false,
        };
        if !returns {
            return Ok(found);
        }
        let public = search == Search::Visible;
        let mut rows = session.rows_except(scope, key, public, Some(self), excluded)?;
        rows.retain(|row| row.target != excluded);
        Session::select_key(rows, key, public)
    }

    fn settled(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        selected: Selection,
        subject: Option<Handle>,
    ) -> Result<Option<(Handle, Handle)>> {
        match selected {
            // The caller handles the feature being defined. Its provisional
            // spelling can hide an inherited member of the same name.
            Selection::Bound(element, m) if Some(element) == subject => Ok(Some((element, m))),
            Selection::Bound(element, membership) => {
                self.check_member_name(membership, element, key)
            }
            Selection::Missing => {
                if self.bound {
                    let visibility =
                        (search == Search::Visible).then_some(crate::Visibility::Public);
                    self.require_import_inputs(scope, visibility, || false)?;
                }
                Ok(None)
            }
            Selection::Deferred(_) | Selection::Pending(_) => Err(Error::Pending),
        }
    }

    // A redefinition in a feature declaration names a member of its
    // owning type's generals. The local redefining feature can itself
    // have acquired this very spelling during construction.
    fn redefined(&self, edge: Handle, key: &str) -> Result<Option<(Handle, Handle)>> {
        let Some(feature) = self.parent(edge)? else {
            return Ok(None);
        };
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(None);
        };
        let find = |members: Vec<(Handle, Handle)>| {
            for (m, t) in members {
                let item = self.session.store.get(m)?;
                let open = m == t;
                if t != feature
                    && (open || self.kind(t)?.is_a(Kind::Feature))
                    && self.session.member_names(item, item.target)?.contains(&key)
                {
                    if open {
                        return Err(Error::Pending);
                    }
                    return self.check_member_name(m, t, key);
                }
            }
            Ok(None)
        };
        let open = Aliases::Open(None);
        let own = self.own_member_in_circle(owner, key, feature)?;
        if !own {
            if let Some(pair) = find(self.session.redefinition_candidates(owner, key)?)? {
                return Ok(Some(pair));
            }
        }
        // A rename can hide a spelling in the combined inherited list
        // while a different general still supplies it. KerML 8.2.3.5.1
        // searches the generals individually for a redefinition target.
        let generals = self.session.generals_for(owner, Some(self))?;
        if own || generals.len() > 1 {
            for general in generals {
                if let Some(pair) = find(self.session.inheritable_members(general, open)?)? {
                    return Ok(Some(pair));
                }
            }
        }
        // A directed feature may name an input or output of the feature
        // its owner redefines, even when the owner's type renamed that
        // parameter.
        if self.scalar_text(feature, Field::Direction).is_some()
            && self.kind(owner)?.is_a(Kind::Feature)
        {
            for &id in self.children(owner)? {
                let edge = self.session.store.get(id)?;
                if edge.kind != Kind::Redefinition || edge.source.is_some_and(|s| s != owner) {
                    continue;
                }
                if let Some(base) = edge.target {
                    if let Some(pair) = find(self.session.inheritable_members(base, open)?)? {
                        return Ok(Some(pair));
                    }
                }
            }
        }
        if self.session.store.get(feature)?.is_end {
            return self.default_end(owner, key);
        }
        Ok(None)
    }

    pub(super) fn enclosing_element(&self, h: Handle) -> Result<Option<Handle>> {
        match self.parent(h)? {
            Some(m) => self.parent(m),
            None => Ok(None),
        }
    }

    // Only the first link of a chain can reach lexical lookup, as if the
    // relationship that owns the chain named it (KerML 8.2.3.5.2). The chain
    // itself is no scope: it inherits from its last link.
    #[doc(hidden)]
    pub fn context_edge(&self, site: &Site) -> Result<Handle> {
        if site.field == Field::ChainingFeature {
            if let Some(edge) = self.enclosing_element(site.owner)? {
                return Ok(edge);
            }
        }
        Ok(site.owner)
    }

    pub(super) fn lexical_start(&self, relation: Kind, subject: Handle) -> Result<Option<Handle>> {
        if relation.is_a(Kind::Membership) && !relation.is_a(Kind::FeatureMembership) {
            let kind = self.kind(subject)?;
            if kind == Kind::FeatureReferenceExpression || kind.is_a(Kind::InstantiationExpression)
            {
                return self.expression_scope(subject);
            }
        }
        // Transition endpoints are named in the surrounding state or
        // action. The transition itself also inherits action features.
        if matches!(relation, Kind::Membership | Kind::OwningMembership)
            && self.kind(subject)? == Kind::TransitionUsage
        {
            return self.parent(subject);
        }
        if !relation.is_a(Kind::Specialization) && !relation.is_a(Kind::Conjugation) {
            return Ok(Some(subject));
        }
        // A specialization cannot supply the name of its own general.
        // An anonymous connector end also skips the connector itself.
        if !relation.is_a(Kind::ReferenceSubsetting) || !self.session.store.get(subject)?.is_end {
            return self.parent(subject);
        }
        let Some(connector) = self.enclosing_element(subject)? else {
            return Ok(None);
        };
        let kind = self.kind(connector)?;
        if !kind.is_a(Kind::Connector) {
            return self.parent(subject);
        }
        if matches!(kind, Kind::Succession | Kind::SuccessionAsUsage) {
            if let Some(owner) = self.enclosing_element(connector)? {
                if self.kind(owner)? == Kind::TransitionUsage {
                    return self.parent(owner);
                }
            }
        }
        self.parent(connector)
    }

    fn lexical(&self, site: &Site, key: &str) -> Result<Option<(Handle, Handle)>> {
        let edge = self.context_edge(site)?;
        let relation = self.kind(edge)?;
        let parent = self.parent(edge)?;
        let next = match parent {
            // A simple redefinition has already searched the general types.
            // A sibling cannot supply a missing inherited name. A qualified
            // reference still needs its first component looked up.
            Some(subject)
                if site.field == Field::RedefinedFeature && site.path.parts.len() == 1 =>
            {
                return self.redefined_outside(subject, edge, key);
            }
            Some(subject) => self.lexical_start(relation, subject)?,
            None => None,
        };
        let excluded = self.named_by_edge(edge, key)?;
        if let Some(feature) = excluded.filter(|_| relation == Kind::ReferenceSubsetting) {
            if let Some(pair) = self.own_action(feature, key)? {
                return Ok(Some(pair));
            }
        }
        self.search_outward(edge, next, key, excluded)
    }

    // What cannot supply the target of this relationship. That is an alias
    // itself and a redefining feature. Any other feature with a name remains
    // in scope for its own references, including through an alias. A name
    // derived from this same edge is no declaration.
    pub(super) fn named_by_edge(&self, edge: Handle, key: &str) -> Result<Option<Handle>> {
        let relation = self.kind(edge)?;
        if relation == Kind::Membership {
            let item = self.session.store.get(edge)?;
            let alias = !item.name.is_empty() || item.short.is_some();
            return Ok(alias.then_some(edge));
        }
        if !relation.is_a(Kind::Specialization) || relation.is_a(Kind::Subclassification) {
            return Ok(None);
        }
        let Some(feature) = self.parent(edge)? else {
            return Ok(None);
        };
        if relation.is_a(Kind::Redefinition) {
            return Ok(Some(feature));
        }
        let named = self.declared_name(feature)?.is_some()
            || self.declared_short_name(feature)?.is_some()
            || self.named_by_redefinition(feature, key)?;
        Ok((!named).then_some(feature))
    }

    // An explicit redefinition removes the inherited member and gives its name
    // to the redefining usage. The usage can then be its own performed action.
    fn own_action(&self, usage: Handle, key: &str) -> Result<Option<(Handle, Handle)>> {
        if self.session.store.get(usage)?.is_end || !self.redefinition_supplies(usage, key)? {
            return Ok(None);
        }
        match self.enclosing_element(usage)? {
            Some(scope) => self.local(scope, key, Search::Lexical, Some(usage)),
            None => Ok(None),
        }
    }

    /// The next namespace that a name is looked up in, going outward.
    #[doc(hidden)]
    pub fn next_scope(
        &self,
        next: &mut Option<Handle>,
        excluded: &mut Option<Handle>,
    ) -> Result<Option<Handle>> {
        while let Some(scope) = *next {
            *next = self.parent(scope)?;
            match self.kind(scope)? {
                // A feature valuation is expressed in the surrounding context.
                // Its value does not acquire the features of the assigned type.
                Kind::FeatureValue => {
                    if let Some(valued) = *next {
                        *next = self.parent(valued)?;
                    }
                }
                // The denoted feature is evaluated in the enclosing context,
                // outside the implicit performance of the reference expression.
                Kind::FeatureReferenceExpression => (),
                kind if kind.is_a(Kind::Namespace) => {
                    let Some(import) = *next else {
                        return Ok(Some(scope));
                    };
                    if kind != Kind::Package || !self.kind(import)?.is_a(Kind::Import) {
                        return Ok(Some(scope));
                    }
                    // The names in the condition of a filtered import do not
                    // come from that import (KerML 7.4.14).
                    *excluded = Some(import);
                }
                _ => (),
            }
        }
        Ok(None)
    }

    // The start selects the global namespace after the last scope.
    pub(super) fn search_outward(
        &self,
        start: Handle,
        mut next: Option<Handle>,
        key: &str,
        mut excluded: Option<Handle>,
    ) -> Result<Option<(Handle, Handle)>> {
        // A filter can still wait for this very name. Whatever it decides,
        // the name is known if the scopes outside supply the same element.
        // Another element under that name leaves it open (KerML 7.4.14).
        let mut undecided: Vec<Handle> = Vec::new();
        let agreed = |pair: Option<(Handle, Handle)>, undecided: &[Handle]| match pair {
            Some(pair) if undecided.iter().all(|&h| h == pair.0) => Ok(Some(pair)),
            None if undecided.is_empty() => Ok(None),
            _ => Err(Error::Pending),
        };
        while let Some(scope) = self.next_scope(&mut next, &mut excluded)? {
            let found = self.select_other(scope, key, Search::Lexical, excluded)?;
            if let Selection::Pending(targets) = &found {
                // An alias of an unknown element could be any of them.
                let rows = self
                    .session
                    .rows_except(scope, key, false, Some(self), excluded)?;
                if targets.is_empty() || rows.iter().any(|m| m.target.is_none()) {
                    return Err(Error::Pending);
                }
                undecided.extend(targets);
                continue;
            }
            if let Some(pair) = self.settled(scope, key, Search::Lexical, found, None)? {
                return agreed(Some(pair), &undecided);
            }
        }
        agreed(self.global_except(Some(start), key, excluded)?, &undecided)
    }

    // A qualified flow end selects the last feature on its related element.
    // Wait for that receiver rather than capturing a name outside the flow.
    fn flow_receiver(&self, edge: Handle) -> Result<Option<Handle>> {
        let Some(feature) = self.parent(edge)? else {
            return Ok(None);
        };
        let Some(end) = self.enclosing_element(feature)? else {
            return Ok(None);
        };
        if self.kind(end)? == Kind::FlowEnd {
            for &id in self.children(end)? {
                let relation = self.session.store.get(id)?;
                if relation.kind == Kind::ReferenceSubsetting {
                    return relation.target.map(Some).ok_or(Error::Pending);
                }
            }
        }
        Ok(None)
    }

    pub(super) fn lookup(&self, site: &Site) -> Result<Option<(Handle, Handle)>> {
        let Some((head, tail)) = site.path.parts.split_first() else {
            return Err(Error::Missing);
        };
        if site.field == Field::RedefinedFeature && !site.path.global && !tail.is_empty() {
            return self.qualified_redefinition(site, head, tail);
        }
        let pair = if site.path.global {
            let excluded = self.named_by_edge(self.context_edge(site)?, head)?;
            self.global_except(Some(site.owner), head, excluded)?
        } else if let Some(mut previous) = self.chain_receiver(site)? {
            let mut seen = std::collections::BTreeSet::new();
            let mut constructor = None;
            loop {
                if let Some(found) = self.local(previous, head, Search::Visible, None)? {
                    break Some(match constructor {
                        Some(call) => self.constructed_member(call, found)?,
                        None => found,
                    });
                }
                if let Some(slot) = self.positional_slot(previous)? {
                    if let Some(found) = self.local(slot, head, Search::Visible, None)? {
                        break Some(found);
                    }
                }
                constructor = self.constructor_of(previous)?;
                let Some(receiver) = self.value_receiver(previous)? else {
                    break None;
                };
                if !seen.insert(previous) {
                    return Err(Error::Cycle);
                }
                previous = receiver;
            }
        } else if site.field == Field::RedefinedFeature && tail.is_empty() {
            if let Some((call, callee)) = self.argument_scope(site.owner)? {
                self.argument_target(call, callee, head)?
            } else if let Some(receiver) = self.flow_receiver(site.owner)? {
                self.local(receiver, head, Search::Visible, None)?
            } else if let Some(pair) = self.redefined(site.owner, head)? {
                Some(pair)
            } else {
                self.lexical(site, head)?
            }
        } else {
            self.lexical(site, head)?
        };
        let Some(found) = pair else {
            return Ok(None);
        };
        let Some(found) = self.qualify(found, tail, Some(site))? else {
            return Ok(None);
        };
        if site.field == Field::ConjugatedPortDefinition
            && self.kind(found.0)?.is_a(Kind::PortDefinition)
        {
            for member in self.owned_relationships(found.0, Kind::OwningMembership) {
                if let Some(target) = self.session.store.get(member)?.target {
                    if self.kind(target)? == Kind::ConjugatedPortDefinition {
                        return Ok(Some((target, member)));
                    }
                }
            }
            return Ok(None);
        }
        Ok(Some(found))
    }

    // A namespace import must name a visible namespace. Its isImportAll
    // flag applies to the memberships read from that namespace. A membership
    // import names the imported membership directly.
    pub(super) fn qualification_search(&self, site: Option<&Site>) -> Search {
        if site.is_some_and(|s| {
            s.field == Field::ImportedMembership && self.flag(s.owner, Field::IsImportAll)
        }) {
            Search::All
        } else {
            Search::Visible
        }
    }

    pub(super) fn qualify(
        &self,
        mut found: (Handle, Handle),
        tail: &[String],
        site: Option<&Site>,
    ) -> Result<Option<(Handle, Handle)>> {
        let search = self.qualification_search(site);
        let redefinition = site.filter(|s| s.field == Field::RedefinedFeature);
        let subject = redefinition
            .map(|s| self.parent(s.owner))
            .transpose()?
            .flatten();
        let alias = site.filter(|s| s.field == Field::MemberElement);
        let alias = alias.map(|s| s.owner);
        let session = &self.session;
        for key in tail {
            if !self.kind(found.0)?.is_a(Kind::Namespace) {
                return Ok(None);
            }
            let selected = session.select_except(found.0, key, search, Some(self), alias)?;
            let Some(next) = self.settled(found.0, key, search, selected, subject)? else {
                return Ok(None);
            };
            if let Some(site) = redefinition {
                if subject == Some(next.0) {
                    let Some(inherited) = self.redefined(site.owner, key)? else {
                        return Ok(None);
                    };
                    found = inherited;
                    continue;
                }
            }
            found = next;
        }
        Ok(Some(found))
    }

    fn write(
        &mut self,
        index: usize,
        (element, membership): (Handle, Handle),
        route: ReferenceRoute,
    ) -> Result<bool> {
        let site = &self.sites[index];
        let value = if route.membership {
            membership
        } else {
            element
        };
        let kind = self.kind(value)?;
        if !kind.is_a(route.expected) || !kind.is_a(route.write_kind) {
            return Ok(false);
        }
        if route.many {
            use super::structure::Side;
            let side = match route.root {
                Field::Source => Side::Source,
                Field::Target => Side::Target,
                _ => return Err(Error::Unsupported),
            };
            if self
                .dependency_tails
                .get(&(site.owner, side))
                .is_some_and(|tail| tail.contains(&value))
            {
                return Ok(false);
            }
            // Repeated textual references bind independently. A retry must
            // neither skip an unresolved site nor repeat a target assigned to
            // a position whose text names something else.
            let mut prefix = self.sites[..index]
                .iter()
                .rev()
                .filter(|r| r.owner == site.owner && r.field == site.field)
                .take(site.position);
            if prefix
                .any(|r| r.target.is_none() || r.target == Some(value) && !self.names_target(r))
            {
                return Ok(false);
            }
        }
        let edge = site.owner;
        let node = &mut self.session.store.nodes_mut()[edge.slot()];
        let end = match route.root {
            Field::Source => &mut node.source,
            Field::Target => &mut node.target,
            _ => return Err(Error::Unsupported),
        };
        if route.computed && *end != Some(value) {
            return Ok(false);
        }
        if !route.many {
            if end.is_some_and(|existing| existing != value) {
                return Ok(false);
            }
            if end.is_none() {
                self.sites[index].installed = Some(route.root);
            }
            *end = Some(value);
        }
        if route.root == Field::Source {
            self.index_separate(edge)?;
        }
        self.sites[index].set_target(Some(value));
        self.typing_changed(edge);
        self.register_import(index, value)?;
        Ok(true)
    }

    // Look up the references that have no target.
    fn bind_open(&mut self, hints: &[u8]) -> Result<()> {
        if self.library_dirty || !self.model_dirty {
            self.library_plan = None;
        }
        self.settle_multiplicities()?;
        if self.model_dirty {
            self.refresh_member_names()?;
        }
        self.index_sources()?;
        // An edited or restored graph may retain every assigned endpoint.
        if self.sites.iter().any(|site| site.target.is_none()) {
            self.session.scope_names = ScopeNames::build(&self.session)?;
        }
        let result = self.bind_sites(hints);
        self.session.scope_names = ScopeNames::default();
        // An import filter can evaluate before every name is bound.
        self.ties.take();
        self.rules = Default::default();
        if result.is_err() {
            self.bound = false;
        } else {
            self.refresh_request = None;
            self.library_dirty = false;
        }
        result
    }

    fn bind_sites(&mut self, hints: &[u8]) -> Result<()> {
        let mut groups: [Vec<usize>; 5] = std::array::from_fn(|_| vec![]);
        for i in 0..self.sites.len() {
            let site = &self.sites[i];
            if let Some(target) = site.target {
                // A model edit keeps previously assigned endpoints. Rebuild
                // their import entries without repeating name resolution.
                self.register_import(i, target)?;
                continue;
            }
            let phase = match site.field {
                Field::ImportedMembership | Field::ImportedNamespace => {
                    // Preserve the lexical site while detached. There is no
                    // importing scope to resolve it in until reattachment.
                    if self.import_namespace(site.owner).is_none() {
                        continue;
                    }
                    0
                }
                Field::MemberElement if !self.name(site.owner)?.is_empty() => 0,
                // Resolve semantic metadata values before a dependent
                // redefinition can bind an unrelated enclosing name.
                Field::RedefinedFeature if self.metadata_role(site.owner)? => 1,
                Field::MemberElement if self.metadata_operand(site.owner) => 1,
                Field::MemberElement
                    if self.parent(site.owner)?.is_some_and(|h| {
                        self.session.store.nodes()[h.slot()].kind == Kind::MetadataAccessExpression
                    }) =>
                {
                    1
                }
                Field::AnnotatedElement
                    if self.parent(site.owner)?.is_some_and(|h| {
                        self.session.store.nodes()[h.slot()]
                            .kind
                            .is_a(Kind::MetadataFeature)
                    }) =>
                {
                    1
                }
                Field::Superclassifier
                | Field::OriginalType
                | Field::Type
                | Field::General
                | Field::ConjugatedPortDefinition => 1,
                Field::SubsettedFeature | Field::RedefinedFeature | Field::ReferencedFeature => 2,
                // A separate declaration changes the inherited members of
                // the type it names. Values are looked up after it.
                Field::RedefiningFeature
                | Field::SubsettingFeature
                | Field::TypedFeature
                | Field::Specific
                | Field::Subclassifier => 2,
                // A chained subsetting can supply the positional ends of its last
                // link, and a chained feature inherits its members.
                Field::ChainingFeature
                    if self.kind(self.context_edge(site)?)?.is_a(Kind::Subsetting)
                        || self
                            .parent(site.owner)?
                            .is_some_and(|h| self.declared_feature(h)) =>
                {
                    3
                }
                // The value of an untyped feature supplies its members and,
                // for a connector, its ends.
                Field::MemberElement | Field::ChainingFeature
                    if self.valued_by(site.owner)?.is_some() =>
                {
                    3
                }
                // Source kind selects the transition's default general before
                // positional parameters are matched against its features.
                Field::MemberElement | Field::ChainingFeature
                    if self.parent(self.context_edge(site)?)?.is_some_and(|owner| {
                        self.session.store.nodes()[owner.slot()].kind == Kind::TransitionUsage
                    }) =>
                {
                    3
                }
                _ => 4,
            };
            groups[phase].push(i);
        }
        let mut pending = self.bind_groups(&groups, hints)?;
        if self.rounds.refuted && !pending.is_empty() {
            pending = self.bind_in_rounds(&groups)?;
        }
        // Nonliteral package filters need bound predicates and metadata.
        self.bound = true;
        self.variability.take();
        if self
            .session
            .scopes
            .iter()
            .any(|s| s.needs_filter_evaluation())
        {
            let initial = pending.len();
            while !pending.is_empty() {
                let count = pending.len();
                pending = self.settle(pending)?;
                if pending.len() == count {
                    break;
                }
                self.refresh_roles()?;
                self.refresh_member_names()?;
            }
            if pending.len() < initial {
                // A filter can expose a superclass after local references
                // have selected an outer spelling. Include all consumers,
                // but preserve endpoints already bound before this refresh.
                self.retry_names(self.inherited_names(&groups[0])?, &mut pending)?;
                pending = self.stabilize(&groups.concat(), pending, false, &mut None)?;
            }
        }
        self.unresolved = !pending.is_empty();
        for index in pending {
            let site = &self.sites[index];
            if matches!(
                site.field,
                Field::ImportedMembership | Field::ImportedNamespace
            ) && self.import_pending(site)?
            {
                let owner = self.parent(site.owner)?.ok_or(Error::Missing)?;
                self.pending_imports
                    .entry(owner)
                    .or_default()
                    .push(site.owner);
            }
        }
        self.assignment_roles()?;
        if self.unresolved {
            self.passed = self.find_passed_names()?;
        }
        self.model_dirty = false;
        Ok(())
    }

    // The references without a target, by the phase that looks them up.
    fn bind_groups(&mut self, groups: &[Vec<usize>; 5], hints: &[u8]) -> Result<Vec<usize>> {
        let [names, parents, subsets, sources, other] = groups;
        let mut pending = self.stabilize(names, names.clone(), false, &mut None)?;
        let late_names = self.inherited_names(names)?;
        pending.extend(parents);
        pending = self.settle_with_hints(pending, hints)?;
        self.refresh_defaults()?;
        pending.extend(subsets);
        pending = self.settle(pending)?;
        self.recheck_redefinitions(subsets, &mut pending)?;
        if self.retry_names(late_names, &mut pending)? {
            let early = groups[..3].concat();
            pending = self.stabilize(&early, pending, false, &mut None)?;
        }
        // A newly bound naming reference can supply a second spelling.
        // Retry only open sites and stop as soon as no target is added.
        while !subsets.is_empty() && self.refresh_member_names()? {
            if pending.is_empty() {
                break;
            }
            let count = pending.len();
            pending = self.settle(pending)?;
            if pending.len() == count {
                break;
            }
        }
        pending.extend(self.settle(sources.clone())?);
        let early = groups[..4].concat();
        let chained = self.chained_members(sources);
        let mut changes: Option<Changes> = None;
        for _ in 0..=2 * chained.len() {
            let old = self.refresh_roles()?;
            if let Some(changes) = &mut changes {
                changes.inferred(old);
            }
            pending = self.stabilize(&early, pending, true, &mut changes)?;
            // A late target or the last feature of a chain can supply a second
            // spelling, with which another reference starts.
            let renamed = &mut changes.get_or_insert_default().renamed;
            let members = self.settled..self.session.store.nodes().len();
            if !self.refresh_names_of(members, renamed)? {
                break;
            }
            pending = self.stabilize(&early, pending, false, &mut changes)?;
            if changes.as_ref().is_some_and(|c| !c.moved) {
                break;
            }
        }
        let late = pending.clone();
        pending.extend(other);
        let pending = self.settle(pending)?;
        self.recheck_late(groups, late, pending)?;
        self.settle_open(groups)
    }

    fn provisional(&self, site: &Site) -> Result<Option<(Handle, Handle)>> {
        match self.lookup(site) {
            Err(Error::Missing | Error::Cycle | Error::Pending) => Ok(None),
            other => other,
        }
    }

    // A redefinition cannot hide the very member it names. Temporarily
    // remove both the explicit edge and the same feature's positional roles.
    fn candidate(&mut self, i: usize) -> Result<Option<(Handle, Handle)>> {
        let site = &self.sites[i];
        if site.field != Field::RedefinedFeature {
            return self.provisional(site);
        }
        let edge = site.owner;
        let Some(feature) = self.parent(edge)? else {
            return self.provisional(site);
        };
        let saved = self.session.store.nodes_mut()[edge.slot()].target.take();
        let roles = self.session.role_redefinitions.remove(&feature);
        let selected = self.provisional(site);
        self.session.store.nodes_mut()[edge.slot()].target = saved;
        if let Some(roles) = roles {
            self.session.role_redefinitions.insert(feature, roles);
        }
        selected
    }

    // A late import, or a positional redefinition, can invalidate an
    // earlier binding. Revisit aliases and their consumers together until
    // all retained choices agree with the resulting scopes. The changes since
    // the last such agreement limit the choices to revisit.
    fn stabilize(
        &mut self,
        indices: &[usize],
        mut pending: Vec<usize>,
        roles: bool,
        changes: &mut Option<Changes>,
    ) -> Result<Vec<usize>> {
        let mut rejected = std::collections::BTreeSet::new();
        let mut moved = false;
        loop {
            let initial = pending.clone();
            loop {
                let count = pending.len();
                pending = self.settle(pending)?;
                if !roles || pending.len() == count {
                    break;
                }
                // A bound value can expose the members that a reference
                // still open needs, and so on along a series of values.
                let old = self.refresh_roles()?;
                let settled = old.defaults == self.session.library_generals;
                if let Some(changes) = changes {
                    changes.inferred(old);
                }
                if settled {
                    break;
                }
            }
            let mut affected = match changes.take() {
                Some(mut changes) => {
                    let bound = |&i: &usize| self.sites[i].target.map(|target| (i, target));
                    changes.sites.extend(initial.iter().filter_map(bound));
                    self.reached_by(changes)?
                }
                None => None,
            };
            moved |= initial.iter().any(|&i| self.sites[i].target.is_some());
            let mut invalidated = Changes::default();
            let mut failed = Vec::new();
            let mut sweep = recheck::Sweep::new(self, indices, affected.is_none());
            while let Some(i) = sweep.next(self) {
                let Some(old) = self.sites[i].target else {
                    continue;
                };
                if let Some(reach) = &affected {
                    if !self.needs_recheck(i, reach)? {
                        continue;
                    }
                }
                if self.still_bound(i, old)? {
                    continue;
                }
                failed.push((i, old));
                if self.rounds.active {
                    continue;
                }
                // Give another answer at once, since the others may rest on it.
                pending.extend(self.revise(&failed, &mut rejected)?);
                sweep.revised();
                self.note_revised(&mut failed, &mut invalidated);
                affected = None;
            }
            if !failed.is_empty() {
                pending.extend(self.revise(&failed, &mut rejected)?);
                self.note_revised(&mut failed, &mut invalidated);
            }
            if invalidated.sites.is_empty() {
                invalidated.moved = moved;
                *changes = Some(invalidated);
                return Ok(pending);
            }
            moved = true;
            if roles {
                invalidated.inferred(self.refresh_roles()?);
            }
            *changes = Some(invalidated);
        }
    }

    fn withdraw(&mut self, i: usize) {
        self.typing_changed(self.sites[i].owner);
        self.invalidate_link(i);
    }

    fn refresh_roles(&mut self) -> Result<Previous> {
        let roles = std::mem::take(&mut self.session.role_redefinitions);
        let defaults = self.refresh_defaults()?;
        self.session.role_redefinitions = self.settled_part(&roles);
        self.infer_roles()?;
        Ok(Previous { roles, defaults })
    }

    fn settle(&mut self, pending: Vec<usize>) -> Result<Vec<usize>> {
        self.settle_with_hints(pending, &[])
    }
}
