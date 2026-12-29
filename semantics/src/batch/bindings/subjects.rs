use super::contexts::{Context, Contexts};
use super::{Action, Anchors, Batch, Binding, Endpoint, Field, Handle, Inferred, Kind, Result};
use crate::batch::{inferred::Deferred, LinkProperty};
use crate::handles::HandleSet;
use crate::Error;
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy)]
struct Subject {
    child: Handle,
    parent: Handle,
    outer: Handle,
    inner: Handle,
    domain: Context,
}

impl Batch {
    // An unresolved specialization could hide another inherited subject.
    fn known_scope(&self, owner: Handle) -> Result<bool> {
        Ok(self.owned_ancestors(owner)?.is_some())
    }

    fn subject_candidates(&self, owner: Handle) -> Result<Option<Vec<Handle>>> {
        if !self.known_scope(owner)? {
            return Ok(None);
        }
        // A public import can supply an inherited membership without
        // making the imported subject a parameter of this type.
        let features = match self.type_links(owner, LinkProperty::FeatureMembership) {
            Err(Error::Pending) => return Ok(None),
            features => features?,
        };
        let mut subjects = Vec::new();
        for id in features {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::SubjectMembership) {
                let Some(t) = item.target else {
                    return Ok(None);
                };
                if !subjects.contains(&t) {
                    subjects.push(t);
                }
            }
        }
        Ok(Some(subjects))
    }

    fn owned_subject(&self, owner: Handle) -> Option<Handle> {
        self.owned_members_of_kind(owner, Kind::SubjectMembership, Kind::Usage)
            .next()
    }

    // The subjects that a written binding is about, each as the type that
    // declares it and the one whose instances are meant.
    pub(in crate::batch) fn subjects_at(&self, binding: Handle) -> Result<Vec<(Handle, Handle)>> {
        let mut found = Vec::new();
        for end in self.binding_ends(binding)? {
            let chain = self.owned_relationships(end, Kind::FeatureChaining);
            let mut path: Vec<_> = chain
                .filter_map(|edge| self.session.store.nodes()[edge.slot()].target)
                .collect();
            let subject = path.pop().unwrap_or(end);
            let holder = path.pop().or_else(|| self.structural_owner(binding));
            let (Some(edge), Some(holder)) = (self.owning_relationship(subject), holder) else {
                continue;
            };
            if self.kind(edge)?.is_a(Kind::SubjectMembership) && self.kind(holder)?.is_a(Kind::Type)
            {
                found.extend(self.owning_type(subject)?.map(|owner| (owner, holder)));
            }
        }
        Ok(found)
    }

    // The same for all of them, and for each fixed value of a subject.
    pub(in crate::batch) fn bound_subjects(&self) -> Result<Vec<(Handle, Handle)>> {
        let mut found = Vec::new();
        for binding in self.of_kind(Kind::BindingConnector) {
            found.extend(self.subjects_at(binding)?);
        }
        for value in self.of_kind(Kind::FeatureValue) {
            let Some(subject) = self.owning_related_element(value) else {
                continue;
            };
            let owner = self.owner_through(subject, Kind::SubjectMembership, Kind::Type);
            if !self.flag(value, Field::IsDefault) {
                found.extend(owner.map(|owner| (owner, owner)));
            }
        }
        Ok(found)
    }

    // The ends that are known, also where another one is unresolved.
    fn binding_ends(&self, binding: Handle) -> Result<Vec<Handle>> {
        let related = self.binding_participants(binding)?;
        if !related.is_empty() {
            return Ok(related);
        }
        let ends = self.owned_ends(binding)?.into_iter();
        Ok(ends
            .filter_map(|end| self.first_target(end, Kind::ReferenceSubsetting).ok())
            .collect())
    }

    // The subject of the container is a default (SysML 7.21.2 and 7.25.3). It
    // gives way to a written binding, whether the usage owns or inherits it or
    // a chain through the usage leads to its subject.
    fn has_subject_binding(&self, child: Handle, bound: &[(Handle, Handle)]) -> Result<bool> {
        // A search for one target can succeed before it meets an error. If the
        // full walk fails, search for each target to keep that outcome.
        let generals = match bound.len() {
            0 | 1 => None,
            _ => self.subject_binding_generals(child).ok(),
        };
        let leads_to = |target: Handle| match &generals {
            Some(all) => Ok(all.contains(&target)),
            None => self.specializes(child, target),
        };
        for &(owner, holder) in bound {
            if leads_to(owner)? && (leads_to(holder)? || self.specializes(holder, child)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Every target that `specializes` finds from here, including itself.
    fn subject_binding_generals(&self, from: Handle) -> Result<HandleSet> {
        let mut seen = HandleSet::default();
        let mut todo = vec![from];
        while let Some(h) = todo.pop() {
            if seen.insert(h) {
                todo.extend(self.session.inheritance_generals(h)?);
            }
        }
        Ok(seen)
    }

    // A declared, unvalued subject of an included use case is bound to the
    // enclosing subject (SysML 7.25.3). A default is already a value. The
    // declared subject of a subrequirement is another one (7.21.2).
    pub(in crate::batch) fn owned_subject_binding(
        &self,
        child: Handle,
        bound: &OnceCell<Vec<(Handle, Handle)>>,
        rows: &mut Vec<Inferred>,
    ) -> Result<()> {
        let Some(inner) = self.owned_subject(child) else {
            return Ok(());
        };
        if self.flag(child, Field::IsAbstract)
            || self
                .owned_relationships(inner, Kind::FeatureValue)
                .next()
                .is_some()
        {
            return Ok(());
        }
        let Some(parent) = self.owning_type(child)? else {
            return Ok(());
        };
        let enclosing = self.kind(parent)?;
        if !enclosing.is_a(Kind::UseCaseDefinition) && !enclosing.is_a(Kind::UseCaseUsage) {
            return Ok(());
        }
        // A local subject precedes inherited memberships even if a general
        // is missing. Otherwise an incomplete ancestry could hide the answer.
        let outer = match self.owned_subject(parent) {
            Some(subject) => Some(subject),
            None => self
                .subject_candidates(parent)?
                .and_then(|v| v.first().copied()),
        };
        let bound = match bound.get() {
            Some(known) => known,
            None => {
                let found = self.bound_subjects()?;
                bound.get_or_init(|| found)
            }
        };
        if self.has_subject_binding(child, bound)? {
            return Ok(());
        }
        if let Some(source) = outer {
            self.propose_binding(inner, source, inner, rows)?;
        }
        Ok(())
    }

    // A by-clause supplies an owned subject with its own value. An omitted
    // subject binds the inherited slot to the satisfying occurrence.
    pub(in crate::batch) fn satisfy_binding(
        &self,
        owner: Handle,
        rows: &mut Vec<Inferred>,
    ) -> Result<()> {
        for &id in self.children(owner)? {
            if self.kind(id)?.is_a(Kind::SubjectMembership) {
                return Ok(());
            }
        }
        let Some(that) = self.standard_target(&["Base", "things", "that"])? else {
            return Ok(());
        };
        let Some(subjects) = self.subject_candidates(owner)? else {
            return Ok(());
        };
        let [subject] = subjects.as_slice() else {
            return Ok(());
        };
        if *subject != that && self.kind(that)?.is_a(Kind::Feature) && self.known_scope(*subject)? {
            self.propose_binding(owner, *subject, that, rows)?;
        }
        Ok(())
    }

    // None if there is not just one. Pending if a missing name can add one.
    fn single_subject(&self, owner: Handle, contexts: &Contexts<'_>) -> Result<Option<Handle>> {
        let mut subjects = self.subject_candidates(owner)?.ok_or(Error::Pending)?;
        // The resolver has already applied explicit masks. A new role can
        // hide additional inherited parameters through a chain of masks.
        let mut hidden = HashSet::new();
        for &subject in &subjects {
            self.subject_masks(subject, contexts, &mut hidden)?;
        }
        subjects.retain(|t| !hidden.contains(t));
        let [subject] = subjects.as_slice() else {
            return Ok(None);
        };
        if !self.known_scope(*subject)? {
            return Err(Error::Pending);
        }
        Ok(Some(*subject))
    }

    fn subject_masks(
        &self,
        subject: Handle,
        contexts: &Contexts<'_>,
        hidden: &mut HashSet<Handle>,
    ) -> Result<()> {
        let mut todo = vec![subject];
        while let Some(h) = todo.pop() {
            if let Some(extra) = contexts.featuring.redefinitions.get(h) {
                todo.extend(extra.iter().copied().filter(|&t| hidden.insert(t)));
            }
            for edge in self.related_children(h, false) {
                let r = self.session.store.get(edge)?;
                if r.kind.is_a(Kind::Redefinition) && r.source == Some(h) {
                    if let Some(t) = r.target.filter(|t| hidden.insert(*t)) {
                        todo.push(t);
                    }
                }
            }
        }
        Ok(())
    }

    fn same_subject(&self, slot: Handle, base: Handle, contexts: &Contexts<'_>) -> Result<bool> {
        if slot == base {
            return Ok(true);
        }
        let mut hidden = HashSet::new();
        self.subject_masks(slot, contexts, &mut hidden)?;
        Ok(hidden.contains(&base))
    }

    // Pending without the subject of either usage or the domain of the outer
    // one.
    fn omitted_subject(
        &self,
        child: Handle,
        bound: &[(Handle, Handle)],
        contexts: &Contexts<'_>,
        enclosing: &mut HashMap<Handle, Option<Handle>>,
    ) -> Result<Option<Subject>> {
        let kind = self.kind(child)?;
        // An include is referential, but inherits its container's subject
        // by default (SysML 7.25.3), for both inclusion notations.
        let include = kind == Kind::IncludeUseCaseUsage;
        if kind.is_a(Kind::SatisfyRequirementUsage)
            || (!include && !self.flag(child, Field::IsComposite))
            || self.flag(child, Field::IsAbstract)
        {
            return Ok(None);
        }
        let Some(m) = self.parent(child)? else {
            return Ok(None);
        };
        let membership = self.session.store.get(m)?;
        if membership.target != Some(child)
            || !(membership.kind == Kind::FeatureMembership
                || (membership.kind.is_a(Kind::FramedConcernMembership)
                    && kind.is_a(Kind::ConcernUsage)))
        {
            return Ok(None);
        }
        let Some(parent) = membership.parent else {
            return Ok(None);
        };
        let parent_kind = self.kind(parent)?;
        if include {
            if !parent_kind.is_a(Kind::UseCaseDefinition) && !parent_kind.is_a(Kind::UseCaseUsage) {
                return Ok(None);
            }
        } else if !parent_kind.is_a(Kind::RequirementDefinition)
            && !parent_kind.is_a(Kind::RequirementUsage)
        {
            return Ok(None);
        }
        for &id in self.children(child)? {
            if self.kind(id)?.is_a(Kind::SubjectMembership) {
                return Ok(None);
            }
        }
        let outer = match enclosing.entry(parent) {
            std::collections::hash_map::Entry::Occupied(e) => *e.get(),
            std::collections::hash_map::Entry::Vacant(e) => {
                *e.insert(self.single_subject(parent, contexts)?)
            }
        };
        let Some(outer) = outer else {
            return Ok(None);
        };
        let Some(inner) = self.single_subject(child, contexts)? else {
            return Ok(None);
        };
        if self.has_subject_binding(child, bound)? {
            return Ok(None);
        }
        let domains = contexts.direct(outer)?;
        let [domain] = domains.as_slice() else {
            return Ok(None);
        };
        Ok(Some(Subject {
            child,
            parent,
            outer,
            inner,
            domain: *domain,
        }))
    }

    pub(super) fn subject_bindings(
        &self,
        anchors: &Anchors,
        contexts: &Contexts<'_>,
        actions: &mut Vec<(Handle, Action)>,
        deferred: &mut Deferred,
    ) -> Result<()> {
        let (Some(that), Some(_)) = (anchors.that, anchors.things) else {
            return Ok(());
        };
        let bound = self.bound_subjects()?;
        let mut enclosing = HashMap::new();
        let mut candidates = BTreeMap::new();
        for (i, n) in self.session.store.nodes().iter().enumerate() {
            if n.kind.is_a(Kind::RequirementUsage) || n.kind == Kind::IncludeUseCaseUsage {
                let h = self.session.store.at(i)?;
                match self.omitted_subject(h, &bound, contexts, &mut enclosing) {
                    Ok(subject) => candidates.extend(subject.map(|s| (h, s))),
                    Err(Error::Pending) => deferred.undecided_binding(h),
                    Err(error) => return Err(error),
                }
            }
        }
        // Only a general on the child's own ancestry can contribute a
        // binding. Siblings with a shared domain are independent.
        let open = |s: &&Subject| s.child.slot() >= self.settled;
        'child: for s in candidates.values().filter(open) {
            let mut seen = HashSet::from([s.child]);
            let mut todo = self.session.inheritance_generals(s.child)?;
            while let Some(h) = todo.pop() {
                if !seen.insert(h) {
                    continue;
                }
                if let Some(base) = candidates.get(&h) {
                    if self.specializes(s.parent, base.parent)?
                        && self.same_subject(s.outer, base.outer, contexts)?
                        && self.same_subject(s.inner, base.inner, contexts)?
                    {
                        continue 'child;
                    }
                }
                todo.extend(self.session.inheritance_generals(h)?);
            }
            actions.push((
                s.child,
                Action::Binding(Binding {
                    source: Endpoint::Subject {
                        outer: s.outer,
                        that,
                        domain: s.domain,
                    },
                    target: s.inner,
                    contexts: vec![Context::Direct(s.child)],
                    initial: false,
                }),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_search_per_target(
        batch: &Batch,
        child: Handle,
        bound: &[(Handle, Handle)],
    ) -> Result<bool> {
        for &(owner, holder) in bound {
            if batch.specializes(child, owner)?
                && (batch.specializes(child, holder)? || batch.specializes(holder, child)?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[test]
    fn subject_binding_matches_separate_searches() {
        let mut batch = Batch::parse(
            "test.sysml",
            "package P { part def A; part def B :> A; part def C :> B; part def D;
             part def Broken :> D, B; }",
        )
        .unwrap();
        let all = ["P", "P::A", "P::B", "P::C", "P::D", "P::Broken"]
            .map(|name| batch.find(name).unwrap().unwrap());
        let [package, a, b, c, d, broken] = all;
        // A package has no generals, so the walk fails there after B and A.
        let edge = batch
            .owned_relationships(broken, Kind::Specialization)
            .next()
            .unwrap();
        batch.session.store.nodes_mut()[edge.slot()].target = Some(package);

        let check = |child, bound: &[_]| {
            let found = batch.has_subject_binding(child, bound);
            assert_eq!(found, one_search_per_target(&batch, child, bound));
            found
        };
        assert_eq!(check(b, &[(d, d), (a, d), (a, c)]), Ok(true));
        assert_eq!(check(b, &[(d, d), (a, d), (c, c)]), Ok(false));
        assert_eq!(check(broken, &[(b, a), (d, d)]), Ok(true));
        assert_eq!(check(broken, &[(d, d), (b, a)]), Err(Error::WrongKind));
        assert_eq!(check(b, &[(a, package), (a, a)]), Err(Error::WrongKind));

        let pairs: Vec<_> = all
            .iter()
            .flat_map(|&owner| all.map(|holder| (owner, holder)))
            .collect();
        for child in all {
            let _ = check(child, &[]);
            for &first in &pairs {
                let _ = check(child, &[first]);
                for &second in &pairs {
                    let _ = check(child, &[first, second]);
                }
            }
        }
    }
}
