//! Membership projections preserve declaration order and membership identity.
//! Element projections coalesce aliases only after import eligibility is known.
use super::{Batch, Field, LinkProperty, Visibility};
use crate::{Error, Handle, Kind, Result};
use std::cell::OnceCell;
use std::collections::HashSet;

/// Limits on namespace imports and type inheritance for membership queries.
#[derive(Clone, Copy, Debug, Default)]
pub struct MembershipExclusions<'a> {
    pub namespaces: &'a [Handle],
    pub types: &'a [Handle],
    pub exclude_implied: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MembershipSelection {
    Inherited,
    Inheritable,
    NonPrivate,
}

/// What many properties of one element ask for. A caller that reads them all
/// keeps this for as long as it stays with the element.
#[derive(Default)]
pub struct Walks {
    imported: OnceCell<Result<Vec<Handle>>>,
    inherited: OnceCell<Inherited>,
}

/// The contributing types and the inherited members.
type Inherited = (Vec<Handle>, Result<Vec<(Handle, Handle)>>);

impl LinkProperty {
    /// Whether a list of directed features contains those of this direction.
    pub(super) fn selects(self, direction: &str) -> bool {
        match self {
            Self::DirectedFeature => true,
            Self::Input => matches!(direction, "in" | "inout"),
            Self::Output => matches!(direction, "out" | "inout"),
            _ => false,
        }
    }
}

impl Batch {
    /// Memberships inherited from supertypes after masking redefined features.
    pub fn inherited_memberships(
        &self,
        receiver: Handle,
        excluded: MembershipExclusions<'_>,
    ) -> Result<Vec<Handle>> {
        self.type_memberships(receiver, excluded, MembershipSelection::Inherited)
    }

    /// Non-private memberships of direct supertypes before the receiver's masking step.
    pub fn inheritable_memberships(
        &self,
        receiver: Handle,
        excluded: MembershipExclusions<'_>,
    ) -> Result<Vec<Handle>> {
        self.type_memberships(receiver, excluded, MembershipSelection::Inheritable)
    }

    /// Public and protected memberships, then the receiver's inherited ones.
    pub fn non_private_memberships(
        &self,
        receiver: Handle,
        excluded: MembershipExclusions<'_>,
    ) -> Result<Vec<Handle>> {
        self.type_memberships(receiver, excluded, MembershipSelection::NonPrivate)
    }

    fn type_memberships(
        &self,
        receiver: Handle,
        excluded: MembershipExclusions<'_>,
        selection: MembershipSelection,
    ) -> Result<Vec<Handle>> {
        self.session.store.narrow(receiver, Kind::Type)?;
        for &namespace in excluded.namespaces {
            self.session.store.narrow(namespace, Kind::Namespace)?;
        }
        for &ty in excluded.types {
            self.session.store.narrow(ty, Kind::Type)?;
        }
        self.require_bound()?;
        if !excluded.exclude_implied && !self.installed(receiver) {
            return Err(Error::Pending);
        }
        self.session
            .type_memberships(self, receiver, &excluded, selection)
    }

    /// Memberships visible through this namespace, preserving membership
    /// identity even when several aliases name the same element.
    pub fn visible_memberships(
        &self,
        receiver: Handle,
        excluded: &[Handle],
        is_recursive: bool,
        include_all: bool,
    ) -> Result<Vec<Handle>> {
        self.session.store.narrow(receiver, Kind::Namespace)?;
        for &h in excluded {
            self.session.store.narrow(h, Kind::Namespace)?;
        }
        self.require_bound()?;
        self.session
            .visible_memberships(self, receiver, excluded, is_recursive, include_all)
    }

    // A missing general may contribute a new name. A missing redefinition
    // may remove a name that otherwise appears inherited.
    #[doc(hidden)]
    pub fn inheritance_inputs_ready(&self, h: Handle) -> Result<bool> {
        for id in self.related_children(h, false) {
            let edge = self.session.store.get(id)?;
            if self.missing_general(id)? == Some(h) {
                return Ok(false);
            }
            if edge.kind.is_a(Kind::Import)
                && edge.visibility != Visibility::Private
                && edge.target.is_none()
            {
                return Ok(false);
            }
            if edge.kind.is_a(Kind::FeatureMembership) {
                let Some(t) = edge.target else {
                    return Ok(false);
                };
                for rel in self.related_children(t, false) {
                    let r = self.session.store.get(rel)?;
                    if r.kind.is_a(Kind::Redefinition) && r.target.is_none() {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    // Masking also visits targets outside the contributing types, for
    // example a redefined feature reached through an inherited alias.
    pub(super) fn require_redefinitions(&self, feature: Handle) -> Result<()> {
        if self.session.store.get(feature)?.may_redefine
            && self.redefinition_targets(feature).any(|t| t.is_none())
        {
            return Err(Error::Pending);
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn settled_inheritance(&self, h: Handle) -> Result<Option<Vec<(Handle, Handle)>>> {
        match self.session.walk_inheritance(
            h,
            |owner| {
                if self.inheritance_inputs_ready(owner)? {
                    Ok(())
                } else {
                    Err(Error::Pending)
                }
            },
            crate::inheritance::Projection::All,
            Some(&|feature| self.require_redefinitions(feature)),
        ) {
            Ok(members) => Ok(Some(members)),
            Err(Error::Pending) => Ok(None),
            Err(error) => Err(error),
        }
    }

    // A general contributes the bindings it owns. An incomplete expansion
    // may still add one, even when all the generals of h are settled.
    pub(crate) fn require_membership_inputs(&self, h: Handle) -> Result<()> {
        if self.completion_deferred(h) {
            return Err(Error::Pending);
        }
        self.require_general_inputs(h)
    }

    fn require_general_inputs(&self, h: Handle) -> Result<()> {
        // The last link supplies the chain's inherited memberships.
        if self.withheld_generals(h)
            || (self.kind(h)? == Kind::Feature && self.feature_target(h)?.is_none())
        {
            return Err(Error::Pending);
        }
        // An unfinished positional redefinition may still mask an inherited feature.
        if self.generated_flags.is_some() {
            for id in self.related_children(h, false) {
                let edge = self.session.store.get(id)?;
                if edge.kind.is_a(Kind::FeatureMembership) {
                    let Some(feature) = edge.target else {
                        continue;
                    };
                    if (edge.kind.is_a(Kind::ParameterMembership) || self.is_end(feature)?)
                        && self.withheld_redefinitions(feature)
                    {
                        return Err(Error::Pending);
                    }
                }
            }
        }
        Ok(())
    }

    /// Like [Batch::links] for a property of the element that `walks` is for.
    pub(super) fn links_from(
        &self,
        h: Handle,
        property: LinkProperty,
        walks: &Walks,
    ) -> Result<Vec<Handle>> {
        use LinkProperty::*;
        let kind = self.kind(h)?;
        match property {
            Membership | Member | ImportedMembership if kind.is_a(Kind::Namespace) => {
                self.namespace_links_from(h, property, Some(walks))
            }
            DirectedFeature | Input | Output if kind.is_a(Kind::Type) => {
                self.directed_features_from(h, property, Some(walks))
            }
            InheritedMembership | InheritedFeature | FeatureMembership | Feature | EndFeature
                if kind.is_a(Kind::Type) =>
            {
                self.type_links_from(h, property, Some(walks))
            }
            _ => self.links(h, property),
        }
    }

    pub(super) fn namespace_links(&self, h: Handle, property: LinkProperty) -> Result<Vec<Handle>> {
        self.namespace_links_from(h, property, None)
    }

    fn namespace_links_from(
        &self,
        h: Handle,
        property: LinkProperty,
        walks: Option<&Walks>,
    ) -> Result<Vec<Handle>> {
        use LinkProperty::*;
        self.require_bound()?;
        let imported = || self.session.imported_memberships(self, h, &[]);
        let mut rows = match walks {
            Some(walks) => walks.imported.get_or_init(imported).clone()?,
            None => imported()?,
        };
        if matches!(property, ImportedMembership) {
            return Ok(rows);
        }
        for id in self.related_children(h, false) {
            if self.kind(id)?.is_a(Kind::Membership) {
                rows.push(id);
            }
        }
        if self.kind(h)?.is_a(Kind::Type) {
            if self.completion_deferred(h) {
                return Err(Error::Pending);
            }
            rows.extend(self.type_links_from(h, InheritedMembership, walks)?);
        }
        let mut seen = HashSet::new();
        if matches!(property, Member) {
            let mut members = Vec::new();
            for id in rows {
                let target = self.session.store.get(id)?.target.ok_or(Error::Pending)?;
                if seen.insert(target) {
                    members.push(target);
                }
            }
            return Ok(members);
        }
        rows.retain(|&id| seen.insert(id));
        Ok(rows)
    }

    // Direction is relative to the receiver, including conjugation.
    pub(super) fn directed_features(
        &self,
        h: Handle,
        property: LinkProperty,
    ) -> Result<Vec<Handle>> {
        self.directed_features_from(h, property, None)
    }

    fn directed_features_from(
        &self,
        h: Handle,
        property: LinkProperty,
        walks: Option<&Walks>,
    ) -> Result<Vec<Handle>> {
        let mut selected = Vec::new();
        for feature in self.type_links_from(h, property, walks)? {
            let Some(direction) = self.direction_of(h, feature)? else {
                continue;
            };
            if property.selects(direction) {
                selected.push(feature);
            }
        }
        Ok(selected)
    }

    pub(super) fn type_links(&self, h: Handle, property: LinkProperty) -> Result<Vec<Handle>> {
        self.type_links_from(h, property, None)
    }

    fn type_links_from(
        &self,
        h: Handle,
        property: LinkProperty,
        walks: Option<&Walks>,
    ) -> Result<Vec<Handle>> {
        use LinkProperty::*;
        self.require_bound()?;
        // inheritedMembership includes implicit relationships, even when
        // a traversal of explicit generals already finds some members.
        if matches!(property, InheritedMembership | InheritedFeature) && !self.installed(h) {
            return Err(Error::Pending);
        }
        if matches!(property, EndFeature) && self.kind(h)?.is_a(Kind::Connector) {
            self.require_connector_inputs(h)?;
        }
        use crate::inheritance::Projection;
        let accept = |feature: Handle| match property {
            Input | Output | DirectedFeature => super::expand::direction(self, feature).is_some(),
            EndFeature => self.session.store.nodes()[feature.slot()].is_end,
            _ => true,
        };
        // The walk for one property lists these, the shared one lists all.
        let listed = |f: Handle| self.session.store.nodes()[f.slot()].may_redefine || accept(f);
        let selection = if matches!(property, InheritedMembership) {
            Projection::All
        } else {
            Projection::Features(&accept)
        };
        let mut contributors = HashSet::new();
        let mut visit = |t| {
            self.require_general_inputs(t)?;
            let inherited = matches!(property, InheritedMembership | InheritedFeature);
            let open = match property {
                InheritedMembership if t != h => self.completion_deferred(t),
                // A binding connector has no direction and is no end. The
                // feature in a flow end takes the direction of its target.
                Input | Output | DirectedFeature
                    if self.kind(t)? == Kind::FlowEnd
                        && matches!(self.flow_direction(t), Err(Error::Pending)) =>
                {
                    true
                }
                Input | Output | DirectedFeature | EndFeature => self.open_parameters(t),
                _ => (t != h || !inherited) && self.open_features(t),
            };
            if open {
                return Err(Error::Pending);
            }
            if !inherited {
                contributors.insert(t);
            }
            Ok(())
        };
        let inherited = match walks {
            Some(walks) => {
                let (types, members) = walks.inherited.get_or_init(|| {
                    let mut types = Vec::new();
                    let list = |t| {
                        types.push(t);
                        Ok(())
                    };
                    let members = self
                        .session
                        .walk_inheritance(h, list, Projection::All, None);
                    (types, members)
                });
                types.iter().try_for_each(|&t| visit(t))?;
                members.clone()?
            }
            None => self.session.walk_inheritance(h, visit, selection, None)?,
        };
        if matches!(property, InheritedMembership) {
            return Ok(inherited.into_iter().map(|(id, _)| id).collect());
        }
        let mut result = Vec::new();
        if !matches!(property, InheritedFeature) {
            for id in self.related_children(h, false) {
                let edge = self.session.store.get(id)?;
                if edge.kind.is_a(Kind::FeatureMembership) {
                    if matches!(property, FeatureMembership) {
                        result.push(id);
                    } else {
                        result.extend(edge.target);
                    }
                }
            }
        }
        for (id, target) in inherited {
            let edge = self.session.store.get(id)?;
            if !edge.kind.is_a(Kind::FeatureMembership) || (walks.is_some() && !listed(target)) {
                continue;
            }
            if matches!(property, InheritedFeature) {
                result.push(target);
                continue;
            }
            // A re-export can contribute membership without specialization.
            if let Some(owner) = edge.parent {
                if contributors.contains(&owner) {
                    result.push(if matches!(property, FeatureMembership) {
                        id
                    } else {
                        target
                    });
                }
            }
        }
        if matches!(property, EndFeature) {
            result.retain(|id| self.session.store.nodes()[id.slot()].is_end);
        }
        Ok(result)
    }

    pub(crate) fn has_pending_imports(&self, scope: Handle) -> bool {
        self.pending_imports.contains_key(&scope)
    }

    pub(crate) fn require_import_inputs(
        &self,
        scope: Handle,
        visibility: Option<Visibility>,
        has_competition: impl FnOnce() -> bool,
    ) -> Result<()> {
        if let Some(pending) = self.pending_imports.get(&scope) {
            if visibility.is_none_or(|v| {
                pending
                    .iter()
                    .any(|id| self.session.store.nodes()[id.slot()].visibility == v)
            }) || has_competition()
            {
                return Err(Error::Pending);
            }
        }
        Ok(())
    }

    /// The namespace's own declarations precede its imports. Inherited
    /// members are not part of this view.
    pub fn memberships_of_visibility(
        &self,
        receiver: Handle,
        visibility: Option<Visibility>,
        excluded: &[Handle],
    ) -> Result<Vec<Handle>> {
        self.session.store.narrow(receiver, Kind::Namespace)?;
        for &h in excluded {
            self.session.store.narrow(h, Kind::Namespace)?;
        }
        self.require_bound()?;
        let selected = |v| visibility.is_none_or(|wanted| wanted == v);
        let mut members = Vec::new();
        for id in self.related_children(receiver, false) {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::Membership) && selected(item.visibility) {
                members.push(id);
            }
        }
        for row in self
            .session
            .import_routes(self, receiver, excluded, visibility)?
        {
            // A named import can expose a local membership at another visibility.
            let item = self.session.store.get(row.membership)?;
            if self.owning_related_element(row.membership) != Some(receiver)
                || !selected(item.visibility)
            {
                members.push(row.membership);
            }
        }
        Ok(members)
    }

    pub fn visibility_of(&self, receiver: Handle, membership: Handle) -> Result<Visibility> {
        self.session.store.narrow(receiver, Kind::Namespace)?;
        let item = self.session.store.narrow(membership, Kind::Membership)?;
        self.require_bound()?;
        let routes = self.session.import_routes(self, receiver, &[], None)?;
        if let Some(route) = routes.iter().find(|r| r.membership == membership) {
            return Ok(route.visibility);
        }
        let inherited = self
            .session
            .inherited_with(receiver, |h| self.require_membership_inputs(h))?;
        if self.owning_related_element(membership) == Some(receiver)
            || inherited.iter().any(|&(m, _)| m == membership)
        {
            Ok(item.visibility)
        } else {
            Ok(Visibility::Private)
        }
    }

    /// Whether an import of this namespace, or of one that it imports in turn,
    /// can reach the implied members of a type.
    pub(super) fn imports_implied(&self, namespace: Handle) -> Result<bool> {
        let mut found = vec![namespace];
        let mut at = 0;
        while let Some(&h) = found.get(at) {
            at += 1;
            for edge in self.owned_relationships(h, Kind::Import) {
                let node = self.session.store.get(edge)?;
                if h != namespace && node.visibility != Visibility::Public {
                    continue;
                }
                let recursive = self.flag(edge, Field::IsRecursive);
                if node.kind.is_a(Kind::MembershipImport) && !recursive {
                    continue;
                }
                let Some(target) = self.imported_element(edge) else {
                    continue;
                };
                if recursive || self.kind(target)?.is_a(Kind::Type) {
                    return Ok(true);
                }
                if !found.contains(&target) {
                    found.push(target);
                }
            }
        }
        Ok(false)
    }

    /// One import returns its candidates. A namespace combines its imports,
    /// applies its filters and hides conflicting imported memberships.
    pub fn imported_memberships(
        &self,
        receiver: Handle,
        excluded: &[Handle],
    ) -> Result<Vec<Handle>> {
        let node = self.session.store.get(receiver)?;
        for &ns in excluded {
            self.session.store.narrow(ns, Kind::Namespace)?;
        }
        self.require_bound()?;
        if node.kind.is_a(Kind::Namespace) {
            return self.session.imported_memberships(self, receiver, excluded);
        }
        if !node.kind.is_a(Kind::Import) {
            return Err(Error::WrongKind);
        }
        let Some(target) = node.target else {
            if node
                .parent
                .and_then(|scope| self.pending_imports.get(&scope))
                .is_some_and(|edges| edges.contains(&receiver))
            {
                return Err(Error::Pending);
            }
            return Ok(Vec::new());
        };
        let recursive = self.flag(receiver, Field::IsRecursive);
        let named = node.kind.is_a(Kind::MembershipImport);
        // A named import always contributes the bound membership itself,
        // even if its namespace is excluded from further traversal.
        if named && !recursive {
            return Ok(vec![target]);
        }
        let namespace = self.imported_element(receiver).ok_or(Error::Pending)?;
        let mut rows =
            if !excluded.contains(&namespace) && self.kind(namespace)?.is_a(Kind::Namespace) {
                self.session.visible_memberships(
                    self,
                    namespace,
                    excluded,
                    recursive,
                    self.flag(receiver, Field::IsImportAll),
                )?
            } else {
                Vec::new()
            };
        if named {
            rows.insert(0, target);
        }
        Ok(rows)
    }
}
