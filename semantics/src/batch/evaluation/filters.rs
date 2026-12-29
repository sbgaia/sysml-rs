//! Package and view filters test each condition independently against the candidate.
//! A known false condition decides the conjunction despite pending siblings.
use std::collections::{HashMap, HashSet};

use super::{Batch, Budget, Error, Handle, Kind, Literal, Result, Stop};
use crate::batch::{metadata::reflective_metaclass, LinkProperty};

/// What a condition is for every candidate alike.
#[derive(Clone, Copy)]
enum Condition {
    Constant(bool),
    Evaluate,
}

/// The conditions of one query. What does not depend on the candidate is
/// found when the first candidate needs it. So a condition that no candidate
/// reaches still has no error.
struct Filters {
    conditions: Vec<(Handle, Option<Result<Condition>>)>,
    /// Whether the library has a metaclass for elements of this kind.
    reflected: HashMap<Kind, Result<bool>>,
}

impl Filters {
    fn new(conditions: Vec<Handle>) -> Self {
        Self {
            conditions: conditions.into_iter().map(|h| (h, None)).collect(),
            reflected: HashMap::new(),
        }
    }
}

impl Batch {
    /// Whether a candidate satisfies this package's own filters, independently
    /// of which imports make it visible or whether it is an owned member.
    pub fn include_as_member(&self, package: Handle, element: Handle) -> Result<bool> {
        self.session.store.narrow(package, Kind::Package)?;
        self.session.store.get(element)?;
        if !self.bound {
            return Err(Error::Dirty);
        }
        let filters = self.links(
            package,
            LinkProperty::OwnedMember(Kind::ElementFilterMembership),
        )?;
        let holds = self.conditions_hold(&mut Filters::new(filters), element)?;
        // An edit can take a condition away. Nothing says what it lets through.
        let open = |h: Handle| {
            let item = &self.session.store.nodes()[h.slot()];
            item.kind == Kind::ElementFilterMembership && item.target.is_none()
        };
        let mut members = self.related_children(package, false);
        if holds && members.any(open) {
            return Err(Error::Pending);
        }
        Ok(holds)
    }

    /// Test the view's own and inherited conditions independently of the
    /// imports that supply candidates. Requires completed membership.
    pub fn include_as_exposed(&self, view: Handle, element: Handle) -> Result<bool> {
        self.session.store.get(element)?;
        let conditions = self.exposure_conditions(view)?;
        self.conditions_hold(&mut Filters::new(conditions), element)
    }

    fn exposure_conditions(&self, view: Handle) -> Result<Vec<Handle>> {
        self.session.store.narrow(view, Kind::ViewUsage)?;
        if !self.bound {
            return Err(Error::Dirty);
        }
        if !self.is_expanded() {
            return Err(Error::Pending);
        }
        let mut conditions = Vec::new();
        for membership in self.links(view, LinkProperty::Membership)? {
            let item = self.session.store.get(membership)?;
            if !item.kind.is_a(Kind::ElementFilterMembership) {
                continue;
            }
            // The filter of a package that is imported or exposed selects
            // what that package imports.
            let owner = self.parent(membership)?.ok_or(Error::Pending)?;
            if owner == view
                || self.kind(owner)?.is_a(Kind::Type) && self.specializes(view, owner)?
            {
                conditions.push(item.target.ok_or(Error::Pending)?);
            }
        }
        Ok(conditions)
    }

    /// The first unresolved name in the filters of a package or view.
    pub fn unresolved_filter(&self, namespace: Handle) -> Result<Option<&str>> {
        let filters = if self.kind(namespace)?.is_a(Kind::ViewUsage) {
            self.exposure_conditions(namespace)?
        } else {
            let filters = LinkProperty::OwnedMember(Kind::ElementFilterMembership);
            self.links(namespace, filters)?
        };
        for filter in filters {
            if let Some(name) = self.unresolved_name(filter)? {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    /// Expose relationships contribute candidates separately, in source
    /// order. Ordinary imports may aid lookup but do not expose elements.
    pub fn exposed_elements(&self, view: Handle) -> Result<Vec<Handle>> {
        let mut filters = Filters::new(self.exposure_conditions(view)?);
        let mut included = Vec::new();
        let mut seen = HashSet::new();
        for expose in self.related_children(view, false) {
            if !self.kind(expose)?.is_a(Kind::Expose) {
                continue;
            }
            for membership in self.imported_memberships(expose, &[])? {
                let item = self.session.store.get(membership)?;
                let element = item.target.ok_or(Error::Pending)?;
                // The condition of a filter only says what is shown.
                if item.kind == Kind::ElementFilterMembership {
                    continue;
                }
                if seen.insert(element) && self.conditions_hold(&mut filters, element)? {
                    included.push(element);
                }
            }
        }
        Ok(included)
    }

    fn conditions_hold(&self, filters: &mut Filters, element: Handle) -> Result<bool> {
        let mut pending = false;
        // Each candidate has a budget of its own, shared by the conditions.
        let mut budget = Budget(1 << 20);
        let mut receivers = None;
        let reflected = &mut filters.reflected;
        for (condition, prepared) in &mut filters.conditions {
            let condition = *condition;
            let prepared = *prepared.get_or_insert_with(|| self.prepare_condition(condition));
            let answer = match prepared {
                Ok(Condition::Constant(value)) => Ok(value),
                Ok(Condition::Evaluate) => {
                    let receivers =
                        receivers.get_or_insert_with(|| self.filter_receivers(element, reflected));
                    match receivers {
                        Ok(all) => self.filter_condition_holds(condition, all, &mut budget),
                        Err(error) => Err(*error),
                    }
                }
                Err(error) => Err(error),
            };
            match answer {
                Ok(false) => return Ok(false),
                Ok(true) => (),
                Err(Error::Pending | Error::Cycle | Error::Limit | Error::Unsupported) => {
                    pending = true
                }
                Err(e) => return Err(e),
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(true)
        }
    }

    fn prepare_condition(&self, condition: Handle) -> Result<Condition> {
        if self.kind(condition)? == Kind::LiteralBoolean {
            return match self.boolean(condition, super::Field::Value) {
                Err(Error::Missing) => Err(Error::Pending),
                value => value.map(Condition::Constant),
            };
        }
        if !self.is_model_level_evaluable(condition)? {
            return Err(Error::Pending);
        }
        Ok(Condition::Evaluate)
    }

    // `@` asks all of these at once, so `not @Safety` rules out what has
    // that annotation.
    fn filter_receivers(
        &self,
        element: Handle,
        reflected: &mut HashMap<Kind, Result<bool>>,
    ) -> Result<Vec<Literal>> {
        let mut receivers = self.metadata_features(element)?;
        let kind = self.kind(element)?;
        let known = reflected
            .entry(kind)
            .or_insert_with(|| Ok(reflective_metaclass(self, kind)?.is_some()));
        if (*known)? {
            receivers.push(Literal::Metaclass(element));
        } else if receivers.is_empty() {
            // A partial library can still answer context-free conditions.
            receivers.push(Literal::Transient(
                super::TransientFeature::EmptyTarget.into(),
            ));
        }
        Ok(receivers)
    }

    // Of two annotations with the same feature, one that makes the condition
    // true is enough.
    fn filter_condition_holds(
        &self,
        condition: Handle,
        receivers: &[Literal],
        budget: &mut Budget,
    ) -> Result<bool> {
        let mut answer = Ok(false);
        for receiver in receivers {
            match self.evaluate_values(
                condition,
                budget,
                super::Execution::Filter(receivers, receiver),
            ) {
                // Nothing, a feature without a value or a call that does not
                // apply to its operands is not true (KerML 8.4.4.14).
                Ok(values) if matches!(values.as_slice(), [Literal::Boolean(true)]) => {
                    return Ok(true)
                }
                Ok(_) => (),
                Err(Stop::Error(
                    Error::Pending | Error::Cycle | Error::Limit | Error::Unsupported,
                ))
                | Err(
                    Stop::NotEvaluable
                    | Stop::Unbounded
                    | Stop::Unsupported
                    | Stop::Quantity(_)
                    | Stop::Unresolved(_),
                ) => answer = Err(Error::Pending),
                Err(Stop::Error(e)) => return Err(e),
            }
        }
        answer
    }

    // A direct reference to a metadata role has the same receiver as an
    // implicit self followed by a feature chain (KerML 7.4.14, 8.4.4.14).
    pub(super) fn filter_role(&self, reference: Handle) -> Result<Option<(Handle, Handle)>> {
        let feature = self.feature_referent(reference)?.ok_or(Error::Pending)?;
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(None);
        };
        let kind = self.kind(owner)?;
        Ok(
            (kind.is_a(Kind::Metaclass) || kind.is_a(Kind::MetadataFeature))
                .then_some((feature, owner)),
        )
    }

    /// Whether the classification that omits this operand holds if any value
    /// fits (KerML 7.4.9.2). `istype` and `hastype` need all, so they take one.
    pub(super) fn asks_any(&self, operand: Handle) -> bool {
        let parameter = self.structural_owner(operand);
        let call = parameter.and_then(|p| self.structural_owner(p));
        call.is_some_and(|call| self.scalar_text(call, super::Field::Operator) == Some("@"))
    }

    /// Whose feature a name in a condition is: that of the preferred receiver,
    /// or else that of the only one that has it.
    pub(super) fn filter_receiver<'a>(
        &self,
        receivers: &'a [Literal],
        preferred: &'a Literal,
        owner: Handle,
    ) -> super::Answer<Option<&'a Literal>> {
        if self.filter_receiver_matches(preferred, owner)? {
            return Ok(Some(preferred));
        }
        let mut found = None;
        for receiver in receivers {
            if self.filter_receiver_matches(receiver, owner)? && found.replace(receiver).is_some() {
                return Ok(None);
            }
        }
        Ok(found)
    }

    fn filter_receiver_matches(&self, receiver: &Literal, owner: Handle) -> super::Answer<bool> {
        match receiver {
            Literal::Element(tag) if *tag == owner => Ok(true),
            Literal::Element(_) | Literal::Metaclass(_) => self.classified(receiver, owner),
            // Without the reflective library only context-free reads are safe.
            _ => Err(Stop::Unsupported),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(members: &str, filters: &str) -> Batch {
        let text = format!("package P {{ {members} }} view v {{ expose P::*; {filters} }}");
        let batch = Batch::parse("v.sysml", text).unwrap();
        batch.expand().unwrap()
    }

    #[test]
    fn shared_preparation_agrees_with_single_candidates() {
        // Number of the two candidates that pass, None while it is pending.
        for (filters, passing) in [
            ("", Some(2)),
            ("filter true;", Some(2)),
            ("filter false;", Some(0)),
            ("filter true; filter false;", Some(0)),
            // An evaluated condition that is not a Boolean is not true.
            ("filter 1;", Some(0)),
            ("filter true; filter 1;", Some(0)),
            // A false condition decides, before or after a pending one.
            ("filter missing; filter false;", Some(0)),
            ("filter false; filter missing;", Some(0)),
            ("filter missing; filter 1;", Some(0)),
            ("filter missing; filter true;", None),
        ] {
            let batch = view("part a; attribute b;", filters);
            let find = |name: &str| batch.find(name).unwrap().unwrap();
            let v = find("v");
            let single: Result<Vec<_>> = [find("P::a"), find("P::b")]
                .into_iter()
                .filter_map(|h| match batch.include_as_exposed(v, h) {
                    Ok(true) => Some(Ok(h)),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect();
            let exposed = batch.exposed_elements(v);
            assert_eq!(exposed, single, "{filters}");
            let count = exposed.map(|rows| rows.len());
            assert_eq!(count, passing.ok_or(Error::Pending), "{filters}");
        }
    }

    #[test]
    fn a_condition_without_candidates_is_never_prepared() {
        let batch = view("", "filter missing;");
        let v = batch.find("v").unwrap().unwrap();
        assert_eq!(batch.exposed_elements(v), Ok(Vec::new()));
    }
}
