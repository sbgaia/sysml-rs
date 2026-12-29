//! A default has no binding at its declaration. Bind the effective value
//! separately for each use that does not supply an overriding value.
use super::{Action, Anchors, Batch, Contexts, Error, Field, Handle, Kind, Result};
use crate::batch::{inferred::Deferred, MembershipExclusions};
use std::collections::{HashMap, HashSet};

impl Batch {
    fn default_generals(&self, feature: Handle, contexts: &Contexts<'_>) -> Result<Vec<Handle>> {
        let mut generals = Vec::new();
        for r in self.owned_relationships(feature, Kind::Redefinition) {
            generals.push(self.session.store.get(r)?.target.ok_or(Error::Pending)?);
        }
        if let Some(targets) = contexts.featuring.redefinitions.get(feature) {
            generals.extend_from_slice(targets);
        }
        Ok(generals)
    }

    // The bound graph keeps only the closest positional role for name lookup.
    // Completion redefines the parameter of every direct supertype. Use the
    // same positions here, so that a value does not change on expansion.
    pub(in crate::batch) fn resolved_generals(&self, parameter: Handle) -> Result<Vec<Handle>> {
        self.require_redefinitions(parameter)?;
        let mut generals = Vec::new();
        self.session
            .direct_redefinitions(parameter, |g| generals.push(g))?;
        if let Some(owner) = self.owning_type(parameter)? {
            let kind = self.kind(owner)?;
            if !self.installed(owner) && (kind.is_a(Kind::Behavior) || kind.is_a(Kind::Step)) {
                let mut pairs = Vec::new();
                let (deferred, positions) = (&mut Default::default(), &mut Default::default());
                self.expression_parameters(owner, None, &mut pairs, deferred, positions)?;
                for (feature, general) in pairs {
                    if feature == parameter && !generals.contains(&general) {
                        generals.push(general);
                    }
                }
            }
        }
        if let Some(target) = self.positional_target(parameter)? {
            if !generals.contains(&target) {
                generals.push(target);
            }
        }
        Ok(generals)
    }

    /// The effective default that an invocation binds to an omitted input.
    pub(in crate::batch) fn parameter_default(&self, input: Handle) -> Result<Option<Handle>> {
        self.effective_value(
            input,
            |edge| self.flag(edge, Field::IsDefault).then_some(edge),
            |h| self.resolved_generals(h),
            || Ok(None),
            &mut HashMap::new(),
        )
    }

    /// The value that applies to a parameter, whether bound or a default.
    /// Two inherited values are a conflict instead of an absent value.
    pub(in crate::batch) fn parameter_binding(&self, parameter: Handle) -> Result<Option<Handle>> {
        self.effective_value(
            parameter,
            Some,
            |h| self.resolved_generals(h),
            || Err(Error::Duplicate),
            &mut HashMap::new(),
        )
    }

    fn effective_default(
        &self,
        feature: Handle,
        contexts: &Contexts<'_>,
        resolved: &mut HashMap<Handle, Option<Handle>>,
    ) -> Result<Option<Handle>> {
        self.effective_value(
            feature,
            |edge| self.flag(edge, Field::IsDefault).then_some(edge),
            |h| self.default_generals(h, contexts),
            || Ok(None),
            resolved,
        )
    }

    // KerML 8.4.4.11. An owned value stops inheritance, even if it is
    // non-default. A diamond can share one value by identity. Compute the
    // unique answer at each join, without recursion on authored models.
    fn effective_value(
        &self,
        feature: Handle,
        own: impl Fn(Handle) -> Option<Handle>,
        generals: impl Fn(Handle) -> Result<Vec<Handle>>,
        conflict: impl Fn() -> Result<Option<Handle>>,
        resolved: &mut HashMap<Handle, Option<Handle>>,
    ) -> Result<Option<Handle>> {
        if let Some(&answer) = resolved.get(&feature) {
            return Ok(answer);
        }
        let mut work = vec![(feature, None)];
        let mut active = HashSet::new();
        while let Some((h, inputs)) = work.pop() {
            if resolved.contains_key(&h) {
                continue;
            }
            if let Some(inputs) = inputs {
                let mut unique = None;
                for g in inputs {
                    if let Some(value) = resolved[&g] {
                        if unique.replace(value).is_some_and(|prior| prior != value) {
                            unique = conflict()?;
                            break;
                        }
                    }
                }
                active.remove(&h);
                resolved.insert(h, unique);
            } else if let Some(edge) = self.owned_feature_value(h)? {
                resolved.insert(h, own(edge));
            } else {
                if !active.insert(h) {
                    return Err(Error::Pending);
                }
                let inputs = generals(h)?;
                let position = work.len();
                work.extend(inputs.iter().map(|&g| (g, None)));
                work.insert(position, (h, Some(inputs)));
            }
        }
        Ok(resolved[&feature])
    }

    // Consider the declared instantiation interface, including explicit
    // inheritance. Library defaults added to every Evaluation are not
    // declarations of arguments of the instantiated type.
    fn declared_defaults(
        &self,
        callee: Handle,
        contexts: &Contexts<'_>,
        resolved: &mut HashMap<Handle, Option<Handle>>,
    ) -> Result<Vec<(Handle, Handle)>> {
        let inherited = self.inherited_memberships(
            callee,
            MembershipExclusions {
                exclude_implied: true,
                ..MembershipExclusions::default()
            },
        )?;
        let mut features = [Vec::new(), Vec::new()];
        for id in self.owned_relationships(callee, Kind::FeatureMembership) {
            let item = self.session.store.get(id)?;
            features[0].push(item.target.ok_or(Error::Pending)?);
        }
        for id in inherited {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::FeatureMembership) {
                features[1].push(item.target.ok_or(Error::Pending)?);
            }
        }
        let mut defaults = [Vec::new(), Vec::new()];
        for (candidates, found) in features.iter().zip(&mut defaults) {
            for &candidate in candidates {
                if let Some(value) = self.effective_default(candidate, contexts, resolved)? {
                    found.push((candidate, value));
                }
            }
        }
        if !defaults[1].is_empty() {
            let hidden = self.redefined_members(&features, contexts);
            defaults[1].retain(|(feature, _)| !hidden.contains(feature));
        }
        Ok(defaults.concat())
    }

    // Type::removeRedefinedFeatures over the projected relationships.
    // Lookup does not mask positional redefinitions of a Step's parameters
    // until completion installs them. A masked parameter has no default of
    // its own, or one call would bind both the override and the original.
    fn redefined_members(
        &self,
        [owned, inherited]: &[Vec<Handle>; 2],
        contexts: &Contexts<'_>,
    ) -> HashSet<Handle> {
        // An unresolved target cannot identify a member to remove.
        let generals = |feature: Handle| {
            let implied = contexts.featuring.redefinitions.get(feature);
            self.redefinition_targets(feature)
                .flatten()
                .chain(implied.into_iter().flatten().copied())
        };
        let direct: HashSet<_> = owned.iter().flat_map(|&f| generals(f)).collect();
        let mut hidden = HashSet::new();
        for &feature in owned.iter().chain(inherited) {
            let mut visited = HashSet::from([feature]);
            let mut todo: Vec<_> = generals(feature).collect();
            while let Some(h) = todo.pop() {
                if visited.insert(h) {
                    // A sibling of the receiver's own redefinition is
                    // replaced along with the feature that both redefine.
                    if direct.contains(&h) {
                        hidden.insert(feature);
                    }
                    hidden.insert(h);
                    todo.extend(generals(h));
                }
            }
        }
        hidden
    }

    fn call_defaults(
        &self,
        owner: Handle,
        defaults: &[(Handle, Handle)],
        contexts: &Contexts<'_>,
        anchors: &Anchors,
        actions: &mut Vec<(Handle, Action)>,
    ) -> Result<()> {
        let mut supplied = Vec::new();
        for feature in self.owned_members_of_kind(owner, Kind::FeatureMembership, Kind::Feature) {
            if self.owned_feature_value(feature)?.is_some() {
                supplied.extend(self.default_generals(feature, contexts)?);
            }
        }
        for &(target, edge) in defaults {
            if supplied.contains(&target) {
                continue;
            }
            let value = self.session.store.get(edge)?.target.ok_or(Error::Pending)?;
            let result = self.effective_result(value)?.ok_or(Error::Pending)?;
            if let Some(binding) =
                contexts.value_binding(owner, target, edge, [value, result], anchors)?
            {
                actions.push((owner, Action::Binding(binding)));
            }
        }
        Ok(())
    }

    pub(super) fn default_bindings(
        &self,
        anchors: &Anchors,
        contexts: &Contexts<'_>,
        actions: &mut Vec<(Handle, Action)>,
        deferred: &mut Deferred,
    ) -> Result<()> {
        // Different callees can inherit the same feature. Its effective
        // default depends only on the declaration graph during this pass.
        let mut resolved = HashMap::new();
        let mut by_callee = HashMap::new();
        for h in self.explicit_elements().skip(self.settled) {
            let k = self.kind(h)?;
            if !k.is_a(Kind::InstantiationExpression) {
                continue;
            }
            let Some(callee) = self.instantiated_type(h)? else {
                continue;
            };
            let owner = if k == Kind::ConstructorExpression {
                let Some(result) = self.result_parameter(h)? else {
                    continue;
                };
                result
            } else {
                h
            };
            let values = by_callee
                .entry(callee)
                .or_insert_with(|| self.declared_defaults(callee, contexts, &mut resolved));
            let result = match values {
                Ok(defaults) if defaults.is_empty() => continue,
                Ok(defaults) => self.call_defaults(owner, defaults, contexts, anchors, actions),
                Err(error) => Err(*error),
            };
            match result {
                Err(Error::Pending | Error::Duplicate) => {
                    deferred.binding(owner);
                }
                other => other?,
            }
        }
        Ok(())
    }
}
