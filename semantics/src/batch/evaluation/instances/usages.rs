//! A usage such as require c, satisfy r by p or assert not x refers to a
//! constraint that is declared elsewhere. It performs that constraint where
//! it is declared, with the values that the usage adds.
use super::ties::Tie;
use super::*;
use crate::batch::LinkProperty;

impl Evaluator<'_> {
    // The performance that decides the result of this one. None if the model
    // does not determine which one is meant.
    pub(super) fn performer(&mut self, performance: Instance) -> Answer<Option<Instance>> {
        if self.objects[performance].declaration.is_some()
            || self.objects[performance].usage.is_some()
        {
            return Ok(Some(performance));
        }
        let b = self.batch;
        let usage = self.objects[performance].feature.ok_or(Stop::Unsupported)?;
        let Some(links) = self.referenced(usage)? else {
            return Ok(Some(performance));
        };
        let owner = self.objects[performance].owner;
        let Some((home, target)) = self.place(&links, owner)? else {
            return Ok(None);
        };
        if self.exact_count(home, target)? != Some(1) {
            return Ok(None);
        }
        if self.declares(usage)? {
            // The usage and another declaration both change the constraint.
            if links.last() != Some(&target) || self.referenced(target)?.is_some() {
                return Ok(None);
            }
            let declaration = self.object(usage, home, Vec::new())?;
            self.objects[declaration].usage = Some(performance);
            self.objects[performance].declaration = Some(declaration);
            return Ok(Some(performance));
        }
        let mut fields = Vec::new();
        if let Some(subject) = self.enclosing_subject(performance)? {
            let role = self.subject(target)?.ok_or(Stop::Unsupported)?;
            let edge = b.parameter_binding(role).map_err(binding_error)?;
            if edge.is_none_or(|e| b.flag(e, Field::IsDefault)) {
                let subject = self.conforming(subject, role)?;
                let plain = self.object(target, home, Vec::new())?;
                let satisfied = self.satisfies(performance)?;
                if satisfied || !self.is_bound((plain, role))? {
                    // The default of the target gives way to a binding as well.
                    let contested = !satisfied && self.is_contested((performance, role))?;
                    let open = vec![Value::Unknown(role)];
                    fields.push((role, if contested { open } else { subject }));
                }
            } else if self.satisfies(performance)? {
                let subjects = (self.member(home, target)?, role);
                let own = self.follow(subjects.0, subjects.1)?;
                if self.sequences_equal(&own, &subject)? != Some(true) {
                    return Ok(None);
                }
            }
        }
        let target = self.object(target, home, fields)?;
        self.nested(|e| e.performer(target))
    }

    fn referenced(&self, usage: Handle) -> Answer<Option<Vec<Handle>>> {
        let b = self.batch;
        if !b.kind(usage)?.is_a(Kind::Expression) {
            return Ok(None);
        }
        for edge in b.owned_relationships(usage, Kind::ReferenceSubsetting) {
            if b.is_implied(edge)? {
                continue;
            }
            return b.value_path(b.target_of(edge)?).map(Some);
        }
        Ok(None)
    }

    // The instance whose names an element of the function can use.
    pub(super) fn scope(&mut self, performance: Instance, element: Handle) -> Answer<Instance> {
        let b = self.batch;
        let function = self.objects[performance].feature;
        let Some(function) = function else {
            return Ok(performance);
        };
        if self.referenced(function)?.is_none() {
            return Ok(performance);
        }
        let mut inner = Some(element);
        while let Some(h) = inner {
            if h == function {
                return Ok(performance);
            }
            inner = b.structural_owner(h);
        }
        let performer = self.performer(performance)?.ok_or(Stop::Unsupported)?;
        Ok(self.objects[performer].declaration.unwrap_or(performer))
    }

    pub(super) fn is_requirement(&self, function: Handle) -> Answer<bool> {
        let b = self.batch;
        let kind = b.kind(function)?;
        if kind.is_a(Kind::RequirementUsage) || kind.is_a(Kind::RequirementDefinition) {
            return Ok(true);
        }
        let Some(links) = self.referenced(function)? else {
            return Ok(false);
        };
        Ok(b.kind(links[links.len() - 1])?.is_a(Kind::RequirementUsage))
    }

    pub(super) fn is_subject(&self, feature: Handle) -> Answer<bool> {
        Ok(self.batch.member_kind(feature)? == Some(Kind::SubjectMembership))
    }

    // Whether this is the subject of a requirement, or something in it, and nothing
    // is bound to that. Then it can be anything of its type.
    pub(super) fn is_unbound_subject(&self, mut object: Instance) -> Answer<bool> {
        while let Some(feature) = self.objects[object].feature {
            if self.objects[object].same.is_some() || self.objects[object].constructed {
                return Ok(false);
            }
            object = self.objects[object].owner;
            if self.is_subject(feature)? {
                let owner = self.objects[object].feature;
                return owner.map_or(Ok(false), |owner| self.is_requirement(owner));
            }
        }
        Ok(false)
    }

    pub(super) fn subject(&mut self, function: Handle) -> Answer<Option<Handle>> {
        let b = self.batch;
        for edge in b.links(function, LinkProperty::FeatureMembership)? {
            let member = b.session.store.get(edge)?;
            if member.kind.is_a(Kind::SubjectMembership) {
                let subject = member.target.ok_or(Stop::Unsupported)?;
                return Ok(self.member_role(function, subject)?.or(Some(subject)));
            }
        }
        Ok(None)
    }

    // SysML 7.21.2, 7.21.4, 7.24.2 and 7.25.3. A subrequirement, a verified
    // requirement and an included use case have the subject of their container
    // by default, and an instance satisfies the requirements that it contains.
    pub(super) fn implied_subject(
        &mut self,
        holder: Instance,
        field: Handle,
    ) -> Answer<Option<Values>> {
        if !self.is_subject(field)? {
            return Ok(None);
        }
        let Some(subject) = self.enclosing_subject(holder)? else {
            return Ok(None);
        };
        // A written binding replaces the default. That of the usage itself is
        // about another instance than that of its declaration.
        if !self.satisfies(holder)? {
            let places = [Some(holder), self.objects[holder].usage];
            for place in places.into_iter().flatten() {
                if self.is_contested((place, field))? {
                    return Ok(None);
                }
            }
        }
        self.conforming(subject, field).map(Some)
    }

    fn satisfies(&self, performance: Instance) -> Answer<bool> {
        Ok(match self.objects[performance].feature {
            Some(function) => (self.batch.kind(function)?).is_a(Kind::SatisfyRequirementUsage),
            None => false,
        })
    }

    fn enclosing_subject(&mut self, performance: Instance) -> Answer<Option<Values>> {
        let b = self.batch;
        let owner = self.objects[performance].owner;
        let owner = self.objects[owner].usage.unwrap_or(owner);
        let function = self.objects[performance].feature;
        let (Some(function), Some(container)) = (function, self.objects[owner].feature) else {
            return Ok(None);
        };
        if self.satisfies(performance)? {
            return Ok(Some(vec![Value::Object(owner)]));
        }
        // An included use case is always referential.
        let enclosing = b.kind(container)?;
        let requirement = b.kind(function)?.is_a(Kind::RequirementUsage);
        let nested = if requirement {
            b.flag(function, Field::IsComposite)
                && (enclosing.is_a(Kind::RequirementUsage)
                    || enclosing.is_a(Kind::RequirementDefinition))
        } else {
            b.kind(function)?.is_a(Kind::IncludeUseCaseUsage)
                && (enclosing.is_a(Kind::UseCaseUsage) || enclosing.is_a(Kind::UseCaseDefinition))
        };
        if !nested || b.flag(function, Field::IsAbstract) {
            return Ok(None);
        }
        // The declared subject of a subrequirement is another one. Elsewhere it
        // is another one if it has a value, which can be a default.
        let verified = b.member_kind(function)? == Some(Kind::RequirementVerificationMembership);
        let mut declared = b.owned_members_of_kind(function, Kind::SubjectMembership, Kind::Usage);
        if let Some(own) = declared.next() {
            let mut values = b.owned_relationships(own, Kind::FeatureValue);
            if requirement && !verified || values.next().is_some() {
                return Ok(None);
            }
        }
        let Some(subject) = self.subject(container)? else {
            return Ok(None);
        };
        // Nothing is known about a subject that the container does not declare.
        if b.in_language_library(subject)?
            && self.supplied(owner, subject).is_none()
            && b.parameter_binding(subject)
                .map_err(binding_error)?
                .is_none()
            && self.enclosing_subject(owner)?.is_none()
        {
            return Ok(None);
        }
        self.member(owner, subject).map(Some)
    }

    // An instance of another type cannot be the subject.
    fn conforming(&self, subject: Values, role: Handle) -> Answer<Values> {
        let b = self.batch;
        for value in &subject {
            let Value::Object(object) = value else {
                continue;
            };
            let feature = self.objects[*object].feature.ok_or(Stop::Unsupported)?;
            for ty in b.complete_types(role)? {
                if !b.specializes(feature, ty)? {
                    return Ok(vec![Value::Unknown(role)]);
                }
            }
        }
        Ok(subject)
    }

    // SysML 7.23.2. The objective of an analysis is always about its result.
    // The library states it as a default only.
    pub(super) fn contradicts_analysis(
        &mut self,
        holder: Instance,
        field: Handle,
        values: &Values,
    ) -> Answer<bool> {
        let b = self.batch;
        let Some(objective) = self.objects[holder].feature else {
            return Ok(false);
        };
        if b.member_kind(objective)? != Some(Kind::ObjectiveMembership)
            || !self.is_subject(field)?
            || b.in_language_library(field)?
        {
            return Ok(false);
        }
        let owner = self.objects[holder].owner;
        let case = self.objects[owner].usage.unwrap_or(owner);
        let Some(function) = self.objects[case].feature else {
            return Ok(false);
        };
        let kind = b.kind(function)?;
        if !kind.is_a(Kind::AnalysisCaseUsage) && !kind.is_a(Kind::AnalysisCaseDefinition) {
            return Ok(false);
        }
        match answered(self.result(case))? {
            Some(bound) if !bound.iter().any(|v| matches!(v, Value::Unknown(_))) => {
                Ok(!self.agree(values, &bound)?)
            }
            // The case itself has no answer.
            _ => Ok(false),
        }
    }

    // The result of a performance that nothing binds explicitly.
    pub(super) fn computed_result(
        &mut self,
        performance: Instance,
        field: Handle,
    ) -> Answer<Option<Values>> {
        let b = self.batch;
        let Some(function) = self.objects[performance].feature else {
            return Ok(None);
        };
        if b.member_kind(field)? != Some(Kind::ReturnParameterMembership) {
            return Ok(None);
        }
        if self.is_requirement(function)? {
            return self.result(performance).map(Some);
        }
        let interface = self.interface(function)?;
        match interface.expression {
            Some(expression) if interface.output.is_none_or(|output| output == field) => {
                let context = self.scope(performance, expression)?;
                self.eval(expression, context).map(Some)
            }
            _ => Ok(None),
        }
    }

    // Whether there can be several performances of an action, or of one around
    // this feature (SysML 7.6.3, 7.17.6). What the action says holds for each of
    // them, but what one of them says does not hold for the others. The names of
    // something that is there at most once are not several, wherever they are.
    pub(super) fn is_repeated(&mut self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        let mut todo = vec![feature];
        let mut next = 0;
        while let Some(&named) = todo.get(next) {
            next += 1;
            let mut around = Some(named);
            while let Some(h) = around {
                self.budget.spend(1)?;
                if b.kind(h)?.is_a(Kind::Step)
                    && matches!(self.bounds(PACKAGE, h)?, Some((_, None)))
                {
                    break;
                }
                around = b.structural_owner(h);
            }
            if around.is_none() {
                return Ok(false);
            }
            for edge in b.owned_relationships(named, Kind::Subsetting) {
                let target = b.session.store.get(edge)?.target;
                if let Some(target) = target.filter(|_| !matches!(b.is_implied(edge), Ok(true))) {
                    let path = b.value_path(target)?;
                    todo.extend(path.last().filter(|h| !todo.contains(h)));
                }
            }
        }
        Ok(true)
    }

    // The usage around this that refers to an action.
    pub(super) fn usage_around(&self, feature: Handle) -> Answer<Option<Handle>> {
        let b = self.batch;
        let performed = &b.ties()?.performed;
        let mut around = std::iter::successors(Some(feature), |&h| b.structural_owner(h));
        Ok(around.find(|h| performed.contains_key(h)))
    }

    // The usage that says something about a feature of its own with this path.
    pub(super) fn usage_of(&mut self, tie: &Tie, end: usize) -> Answer<Option<Handle>> {
        let b = self.batch;
        if tie.reference && end == 1 {
            return self.usage_around(tie.ends[0].links[0]);
        }
        let Some(&first) = tie.ends[end].links.first() else {
            return Ok(None);
        };
        let mut scope = Some(tie.scope);
        while let Some(h) = scope {
            if b.kind(h)?.is_a(Kind::Type) && self.member_role(h, first)?.is_some() {
                return self.usage_around(h);
            }
            scope = b.structural_owner(h);
        }
        Ok(None)
    }

    // Whether these are different performances of one action.
    pub(super) fn are_separate(
        &mut self,
        one: Option<Handle>,
        other: Option<Handle>,
    ) -> Answer<bool> {
        let b = self.batch;
        let (Some(one), Some(other)) = (one, other) else {
            return Ok(false);
        };
        let is_in = |h, scope| {
            let mut around = std::iter::successors(Some(h), |&h| b.structural_owner(h));
            around.any(|h| h == scope)
        };
        if is_in(one, other) || is_in(other, one) {
            return Ok(false);
        }
        let performed = &b.ties()?.performed;
        let (one, other) = (performed[&one], performed[&other]);
        let related = is_in(one, other) || is_in(other, one);
        Ok(related && self.is_repeated(one)? && self.is_repeated(other)?)
    }
}
