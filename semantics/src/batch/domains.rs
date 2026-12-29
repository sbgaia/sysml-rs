//! Installed featuring types and the domains they imply. The API and the
//! validator use the same readiness and specialization rules.
use super::{expand::specializes, Batch, Field};
use crate::{Error, Handle, Kind, Result};
use std::collections::HashSet;

// Embedded chains, generated features and features owned by implied
// relationships need no completion of their own.
fn ready(b: &Batch, h: Handle, chain: bool) -> Result<bool> {
    if b.undecided_context(h)? {
        return Ok(false);
    }
    if b.completion_deferred(h) {
        return Ok(b.installed(h));
    }
    if chain || h.slot() >= b.details.len() || b.is_completed(h)? {
        return Ok(true);
    }
    match b.owning_relationship(h) {
        Some(rel) => b.is_implied(rel),
        None => Ok(false),
    }
}

impl Batch {
    // A value or multiplicity shares the domain of the feature that owns
    // it. The domain of a member follows from whether it is variable.
    pub(super) fn undecided_context(&self, mut h: Handle) -> Result<bool> {
        if self.open_domain(h) {
            return Ok(true);
        }
        if !self.has_undecided() && !self.has_unresolved() {
            return Ok(false);
        }
        loop {
            if self.open_domain(h) || self.featuring_targets(h).any(|t| t.is_none()) {
                return Ok(true);
            }
            if self.owning_type(h)?.is_some() {
                return match self.is_variable(h) {
                    Err(Error::Pending) => Ok(true),
                    result => result.map(|_| false),
                };
            }
            let Some(member) = self.owning_relationship(h) else {
                return Ok(false);
            };
            if let Some(end) = self.crossed_end(h)? {
                return self.open_crossing(end);
            }
            let shared = self.kind(member)?.is_a(Kind::FeatureValue)
                || self.kind(h)?.is_a(Kind::Multiplicity);
            match self.owning_related_element(member) {
                Some(owner) if shared && self.kind(owner)?.is_a(Kind::Feature) => h = owner,
                _ => return Ok(false),
            }
        }
    }
}

impl Batch {
    fn crossed_end(&self, h: Handle) -> Result<Option<Handle>> {
        match self.structural_owner(h) {
            Some(end)
                if self.kind(end)?.is_a(Kind::Feature)
                    && self.owned_cross_feature(end)? == Some(h) =>
            {
                Ok(Some(end))
            }
            _ => Ok(None),
        }
    }

    // The types of the ends supply the domains of their cross features. None
    // of these is known without all the types.
    fn open_crossing(&self, end: Handle) -> Result<bool> {
        if let Some(owner) = self.owning_type(end)? {
            for end in self.owned_ends(owner)? {
                if self.open_types(end)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

// Feature::featuringType is an ordered set. Each feature contributes its
// direct types followed by those of only the first chaining feature.
#[doc(hidden)]
pub fn featuring_types(b: &Batch, feature: Handle) -> Result<Vec<Handle>> {
    let mut types = Vec::new();
    let mut seen = HashSet::new();
    let mut current = feature;
    loop {
        let mut direct = false;
        let withheld = b.withheld_domains(current).iter().map(|&t| Some(t));
        for target in b.featuring_targets(current).chain(withheld) {
            let t = target.ok_or(Error::Pending)?;
            direct = true;
            if !types.contains(&t) {
                types.push(t);
            }
        }
        let first = b.first_chaining_feature(current)?;
        let stated = b.omits_implied();
        if !stated && !ready(b, current, first.is_some())? {
            return Err(Error::Pending);
        }
        // A variable member also needs its snapshot when it already has
        // explicit featuring types. This context requires the library.
        let missing_snapshot = current.slot() < b.details.len()
            && b.flag(current, Field::IsVariable)
            && b.standard_target(&["Occurrences", "Occurrence", "snapshots"])?
                .is_none();
        // A variable can obtain its required snapshot from its first
        // chaining feature without owning a direct TypeFeaturing.
        if !stated
            && (!direct || missing_snapshot)
            && b.body_complete(current)
            && b.owning_type(current)?.is_some()
            && (missing_snapshot || first.is_none() || !b.is_variable(current)?)
        {
            return Err(Error::Pending);
        }
        let Some(next) = first else { break };
        if !seen.insert(current) {
            break;
        }
        current = next;
    }
    Ok(types)
}

fn variable_within(b: &Batch, feature: Handle, context: Handle) -> Result<bool> {
    let Some(owner) = b.owning_type(feature)? else {
        return Ok(false);
    };
    match b.is_variable(feature) {
        Ok(false) => Ok(false),
        Ok(true) => specializes(b, context, owner),
        Err(Error::Pending) if !specializes(b, context, owner)? => Ok(false),
        Err(e) => Err(e),
    }
}

#[doc(hidden)]
pub fn within(b: &Batch, feature: Handle, context: Option<Handle>) -> Result<bool> {
    within_path(b, feature, context, &mut Vec::new())
}

fn within_path(
    b: &Batch,
    feature: Handle,
    context: Option<Handle>,
    path: &mut Vec<(Handle, Handle)>,
) -> Result<bool> {
    let types = featuring_types(b, feature);
    if types.as_ref().is_ok_and(Vec::is_empty) {
        return Ok(true);
    }
    let Some(context) = context else {
        let anything = b.standard_target(&["Base", "Anything"])?;
        // The owning type or its snapshots feature it in any case.
        if b.owning_type(feature)?.is_some_and(|t| Some(t) != anything) {
            return Ok(false);
        }
        return Ok(types?.iter().all(|&t| Some(t) == anything));
    };
    let (types, mut pending) = match types {
        Ok(v) => (v, false),
        Err(Error::Pending) => (Vec::new(), true),
        Err(e) => return Err(e),
    };
    let mut compatible = true;
    for t in types {
        match b.compatible(context, t, path) {
            Ok(true) => (),
            Ok(false) => {
                compatible = false;
                pending = false;
                break;
            }
            Err(Error::Pending) => pending = true,
            Err(e) => return Err(e),
        }
    }
    if compatible && !pending {
        return Ok(true);
    }

    // A variable and a chain beginning with a variable are also featured
    // within the owner, independently of the snapshots feature.
    let first = match b.first_chaining_feature(feature) {
        Ok(first) => first,
        Err(Error::Pending) => None,
        Err(e) => return Err(e),
    };
    for f in [Some(feature), first].into_iter().flatten() {
        match variable_within(b, f, context) {
            Ok(true) => return Ok(true),
            Ok(false) => (),
            Err(Error::Pending) => pending = true,
            Err(e) => return Err(e),
        }
    }
    if pending {
        Err(Error::Pending)
    } else {
        Ok(false)
    }
}

impl Batch {
    /// Ordered featuring types, including those of the first chain link.
    pub fn featuring_types(&self, feature: Handle) -> Result<Vec<Handle>> {
        self.session.store.narrow(feature, Kind::Feature)?;
        self.require_bound()?;
        featuring_types(self, feature)
    }

    // Membership completion installs direct domains before nested bodies.
    fn installed_domain(&self, feature: Handle) -> Result<Vec<Handle>> {
        self.require_installed_type(feature)?;
        if self.is_variable(feature)? {
            return Err(Error::Pending);
        }
        let types = featuring_types(self, feature)?;
        if types.is_empty() {
            return Err(Error::Pending);
        }
        Ok(types)
    }

    // Feature-valued contexts can require snapshot compatibility or
    // another enclosing domain.
    fn scoped_domain(&self, feature: Handle, context: Option<Handle>) -> Result<Vec<Handle>> {
        let types = self.installed_domain(feature)?;
        for &t in &types {
            self.require_installed_type(t)?;
            // For a feature tested in its own context, a non-leaf
            // domain cannot match by a shared redefinition. The
            // specialization walk alone then decides compatibility.
            if self.kind(t)?.is_a(Kind::Feature)
                && (context != Some(feature)
                    || self.is_variable(t)?
                    || self
                        .owned_relationships(t, Kind::FeatureMembership)
                        .next()
                        .is_none())
            {
                return Err(Error::Pending);
            }
        }
        Ok(types)
    }

    fn require_installed_type(&self, t: Handle) -> Result<()> {
        if !self.installed(t)
            || self.completion_deferred(t)
            || self.is_conjugated(t)?
            || self.first_chaining_feature(t)?.is_some()
        {
            return Err(Error::Pending);
        }
        Ok(())
    }

    // Both sides have been checked for ordinary, installed domains.
    // all_supertypes checks installation and resolution at every step,
    // following the same edges as specialization. If a branch is missing,
    // the usual compatibility query can still prove a positive path.
    fn scoped_within(&self, feature: Handle, types: &[Handle], context: Handle) -> Result<bool> {
        match self.all_supertypes(context) {
            Ok(generals) => Ok(types.iter().all(|domain| generals.contains(domain))),
            Err(Error::Pending) => within(self, feature, Some(context)),
            Err(e) => Err(e),
        }
    }

    /// Check the domain of a feature in a type or in the universal context.
    pub fn is_featured_within(&self, feature: Handle, context: Option<Handle>) -> Result<bool> {
        self.session.store.narrow(feature, Kind::Feature)?;
        if let Some(t) = context {
            self.session.store.narrow(t, Kind::Type)?;
        }
        self.require_bound()?;
        if !self.body_complete(feature) {
            let types = self.scoped_domain(feature, context)?;
            if let Some(t) = context {
                self.require_installed_type(t)?;
                if self.kind(t)?.is_a(Kind::Feature) && self.is_variable(t)? {
                    return Err(Error::Pending);
                }
                return self.scoped_within(feature, &types, t);
            }
        }
        within(self, feature, context)
    }

    /// Can an enclosing context of this feature also feature the target?
    pub fn can_access(&self, source: Handle, target: Handle) -> Result<bool> {
        self.session.store.narrow(source, Kind::Feature)?;
        self.session.store.narrow(target, Kind::Feature)?;
        self.require_bound()?;
        // A single resolved domain witnesses self-access by reflexive
        // specialization. With multiple domains one must cover all the
        // others, and a variable may need an additional snapshot.
        if source == target && !self.body_complete(source) {
            if let [t] = self.installed_domain(source)?.as_slice() {
                self.require_installed_type(*t)?;
                if !self.kind(*t)?.is_a(Kind::Feature) || !self.is_variable(*t)? {
                    return self.specializes_type(*t, *t);
                }
            }
        }
        self.access(source, target, &mut Vec::new())
    }

    fn access(
        &self,
        source: Handle,
        target: Handle,
        path: &mut Vec<(Handle, Handle)>,
    ) -> Result<bool> {
        let scoped = !self.body_complete(source);
        let target_types = scoped
            .then(|| self.scoped_domain(target, None))
            .transpose()?;
        let mut pending = false;
        let mut seen = HashSet::new();
        let mut stack = vec![source];
        while let Some(h) = stack.pop() {
            if !seen.insert(h) {
                continue;
            }
            let domains = if scoped {
                self.scoped_domain(h, None)
            } else {
                featuring_types(self, h)
            };
            let contexts = match domains {
                Ok(v) => v,
                Err(Error::Pending) => {
                    pending = true;
                    continue;
                }
                Err(e) => return Err(e),
            };
            // An empty domain denotes the implicit Base::Anything.
            let universal = contexts.is_empty().then_some(None);
            for context in contexts.into_iter().map(Some).chain(universal) {
                let access = match (&target_types, context) {
                    (Some(types), Some(t)) => self.scoped_within(target, types, t),
                    _ => within_path(self, target, context, path),
                };
                match access {
                    Ok(true) => return Ok(true),
                    Ok(false) => (),
                    Err(Error::Pending) => pending = true,
                    Err(e) => return Err(e),
                }
                if let Some(t) = context {
                    if self.kind(t)?.is_a(Kind::Feature) {
                        stack.push(t);
                    }
                }
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }

    /// Check the required featuring type. Variable features are featured by
    /// snapshots of their owning type.
    pub fn is_featuring_type(&self, feature: Handle, candidate: Handle) -> Result<bool> {
        self.session.store.narrow(feature, Kind::Feature)?;
        let kind = self.session.store.narrow(candidate, Kind::Type)?.kind;
        self.require_bound()?;
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(false);
        };
        if !self.is_variable(feature)? {
            return Ok(candidate == owner);
        }
        let name = "Occurrences::Occurrence::snapshots";
        if self.standard_target(&["Occurrences", "Occurrence"])? == Some(owner) {
            let snapshots = ["Occurrences", "Occurrence", "snapshots"];
            return Ok(self.standard_target(&snapshots)? == Some(candidate));
        }
        Ok(kind.is_a(Kind::Feature)
            && self.featuring_types(candidate)?.contains(&owner)
            && self.redefines_from_library(candidate, name)?)
    }

    // A chain may expose its first domain before its terminal typing
    // has been installed. Generated product factors install together.
    fn product_contexts(&self, feature: Handle) -> Result<Vec<Handle>> {
        let contexts = self.featuring_types(feature)?;
        if !self.body_complete(feature)
            && feature.slot() < self.details.len()
            && (!self.installed(feature) || self.is_variable(feature)?)
        {
            return Err(Error::Pending);
        }
        Ok(contexts)
    }

    /// A Cartesian product has one type and one featuring type at every
    /// level of its owned context chain.
    pub fn is_cartesian_product(&self, mut feature: Handle) -> Result<bool> {
        loop {
            // Either size settles the answer, even while the other is open.
            let contexts = self.product_contexts(feature);
            let types = self.product_types(feature);
            if contexts.as_ref().is_ok_and(|v| v.len() != 1)
                || types.as_ref().is_ok_and(|v| v.len() != 1)
            {
                return Ok(false);
            }
            let (context, _) = (contexts?[0], types?);
            if self.structural_owner(context) != Some(feature) {
                return Ok(true);
            }
            if !self.kind(context)?.is_a(Kind::Feature) {
                return Ok(false);
            }
            feature = context;
        }
    }

    /// Expand nested owned featuring features before appending each
    /// feature's types. Repeated factors retain their positions.
    pub fn as_cartesian_product(&self, feature: Handle) -> Result<Vec<Handle>> {
        let mut product = Vec::new();
        let mut todo = vec![(feature, false)];
        while let Some((h, append_types)) = todo.pop() {
            if append_types {
                product.extend(self.product_types(h)?);
                continue;
            }
            todo.push((h, true));
            let start = todo.len();
            for context in self.product_contexts(h)? {
                if self.structural_owner(context) != Some(h) {
                    product.push(context);
                } else if self.kind(context)?.is_a(Kind::Feature) {
                    todo.push((context, false));
                }
            }
            todo[start..].reverse();
        }
        Ok(product)
    }

    /// Besides specialization, leaf features can share a redefined feature
    /// when the receiver can access the other feature.
    pub fn is_compatible_with(&self, receiver: Handle, other: Handle) -> Result<bool> {
        self.compatible(receiver, other, &mut Vec::new())
    }

    fn compatible(
        &self,
        receiver: Handle,
        other: Handle,
        path: &mut Vec<(Handle, Handle)>,
    ) -> Result<bool> {
        if self.specializes_in_scope(receiver, other)? {
            return Ok(true);
        }
        if !self.kind(receiver)?.is_a(Kind::Feature) || !self.kind(other)?.is_a(Kind::Feature) {
            return Ok(false);
        }
        for f in [receiver, other] {
            if self
                .owned_relationships(f, Kind::FeatureMembership)
                .next()
                .is_some()
                || (self.redefinitions_ready(f)? && self.redefinition_targets(f).next().is_none())
            {
                return Ok(false);
            }
        }
        let left = self.all_redefined_features(receiver)?;
        let right = self.all_redefined_features(other)?;
        if !left[1..].iter().any(|h| right[1..].contains(h)) {
            return Ok(false);
        }
        // Explicit featuring types can form cycles. A repeated pair
        // cannot establish access, but a different enclosing type may.
        if path.contains(&(receiver, other)) {
            return Ok(false);
        }
        // A shared ordinary domain proves access by reflexivity, even
        // when that domain is itself a feature. An unowned feature with
        // no domain is featured everywhere. Never assume an absent
        // snapshot or an uninstalled owner means universal access.
        if !self.body_complete(receiver) {
            for f in [receiver, other] {
                self.require_installed_type(f)?;
                if self.is_variable(f)? {
                    return Err(Error::Pending);
                }
            }
            let source = self.featuring_types(receiver)?;
            let target = self.featuring_types(other)?;
            if target.is_empty()
                && self.owning_type(other)?.is_none()
                && (!source.is_empty() || self.owning_type(receiver)?.is_none())
            {
                return Ok(true);
            }
            if let [t] = target.as_slice() {
                if source.contains(t) && !self.is_conjugated(*t)? {
                    return Ok(true);
                }
            }
        }
        path.push((receiver, other));
        let result = self.access(receiver, other, path);
        path.pop();
        result
    }
}

impl Batch {
    // Each related feature contributes direct domains first. Visit outer
    // features breadth first and stop at repeated domains, including cycles.
    fn enclosing_domains(&self, feature: Handle) -> Result<Vec<Handle>> {
        let mut domains = self.featuring_types(feature)?;
        let mut seen: HashSet<_> = domains.iter().copied().collect();
        let mut i = 0;
        while i < domains.len() {
            let t = domains[i];
            i += 1;
            if self.kind(t)?.is_a(Kind::Feature) {
                for parent in self.featuring_types(t)? {
                    if seen.insert(parent) {
                        domains.push(parent);
                    }
                }
            }
        }
        Ok(domains)
    }

    /// The innermost domain satisfying all related features of a connector.
    /// Ties follow related-feature order. This can differ from an explicitly
    /// declared featuring type or the type that owns the connector.
    pub fn default_featuring_type(&self, connector: Handle) -> Result<Option<Handle>> {
        use super::LinkProperty;
        self.session.store.narrow(connector, Kind::Connector)?;
        self.require_bound()?;
        if !self.installed(connector) || self.completion_deferred(connector) {
            return Err(Error::Pending);
        }
        let scoped = !self.body_complete(connector);
        let mut shared = None;
        let mut features = Vec::new();
        for end in self.links(connector, LinkProperty::EndFeature)? {
            if scoped && (!self.installed(end) || self.completion_deferred(end)) {
                return Err(Error::Pending);
            }
            let Some(edge) = self
                .owned_relationships(end, Kind::ReferenceSubsetting)
                .next()
            else {
                if self.completion_deferred(end) {
                    return Err(Error::Pending);
                }
                continue;
            };
            let feature = self.ends(edge)?.1.ok_or(Error::Pending)?;
            if !scoped {
                features.push(feature);
                continue;
            }
            // A single shared non-feature domain closes the entire
            // candidate set. It satisfies every participant by reflexivity.
            let domains = self.scoped_domain(feature, None)?;
            let &[domain] = domains.as_slice() else {
                return Err(Error::Pending);
            };
            if shared.is_some_and(|t| t != domain) {
                return Err(Error::Pending);
            }
            shared = Some(domain);
        }
        if scoped {
            return shared.map(Some).ok_or(Error::Pending);
        }
        let mut seen = HashSet::new();
        let mut common = Vec::new();
        let mut outer = HashSet::new();
        for &feature in &features {
            'candidate: for context in self.enclosing_domains(feature)? {
                if !seen.insert(context) {
                    continue;
                }
                for &f in &features {
                    if !within(self, f, Some(context))? {
                        continue 'candidate;
                    }
                }
                common.push(context);
                if self.kind(context)?.is_a(Kind::Feature) {
                    outer.extend(
                        self.enclosing_domains(context)?
                            .into_iter()
                            .filter(|&t| t != context),
                    );
                }
            }
        }
        Ok(common.into_iter().find(|t| !outer.contains(t)))
    }
}
