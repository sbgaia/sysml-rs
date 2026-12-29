//! Results of calculations and verdicts of constraints and requirements,
//! together with the declared limits on the values of their features.
use super::super::quantity::evidence;
use super::super::UnlimitedNatural;
use super::equations::Place;
use super::identity::lacks_number;
use super::*;
use crate::batch::LinkProperty;

const NOTHING: &str = "has no result";

#[derive(Default)]
struct Judgement {
    answer: Option<bool>,
    /// The result of a constraint led to the answer. Otherwise nothing was
    /// required, or an assumption does not hold.
    checked: bool,
}

/// The common results of all constraints of each role, unless open.
pub(super) struct Checks {
    pub(super) assumed: Option<bool>,
    pub(super) required: Option<bool>,
    checked: bool,
    failure: Option<Stop>,
}

impl Evaluator<'_> {
    pub(super) fn result(&mut self, performance: Instance) -> Answer<Values> {
        self.nested(|e| e.performed(performance))
    }

    fn performed(&mut self, performance: Instance) -> Answer<Values> {
        let b = self.batch;
        let usage = self.objects[performance].feature.ok_or(Stop::Unsupported)?;
        let Some(performance) = self.performer(performance)? else {
            return Ok(vec![Value::Unknown(usage)]);
        };
        let function = self.objects[performance].feature.ok_or(Stop::Unsupported)?;
        if self.is_requirement(function)? {
            return Ok(vec![match self.verdict(performance, function)?.answer {
                Some(answer) => Value::Data(Literal::Boolean(answer)),
                None => Value::Unknown(function),
            }]);
        }
        let interface = self.interface(function)?;
        let values = match (interface.expression, interface.output) {
            (Some(expression), output) => {
                if let Some(output) = output {
                    if b.parameter_binding(output)
                        .map_err(binding_error)?
                        .is_some()
                    {
                        return Err(Stop::Unsupported);
                    }
                }
                match output {
                    Some(output) if self.is_equated(performance, output)? => {
                        self.member(performance, output)?
                    }
                    _ => {
                        let context = self.scope(performance, expression)?;
                        self.eval(expression, context)?
                    }
                }
            }
            (None, Some(output)) => {
                let bound = b.parameter_binding(output).map_err(binding_error)?;
                if bound.is_none()
                    && b.chain_links(output)?.is_empty()
                    && !self.is_equated(performance, output)?
                {
                    return self.open(function, NOTHING).and(Err(Stop::Unsupported));
                }
                self.member(performance, output)?
            }
            (None, None) => return self.open(function, NOTHING).and(Err(Stop::Unsupported)),
        };
        let values = match interface.output {
            Some(output) => self.distinct(output, values)?,
            None => values,
        };
        if let Some(output) = interface.output {
            self.check_dimension(output, &values)?;
            self.check_count(performance, output, &values)?;
        }
        if self.contradicts_objective(performance, function, &values)? {
            return Ok(vec![Value::Unknown(function)]);
        }
        Ok(values)
    }

    // SysML 7.24.1. The verdict pass or fail tells whether the subject was
    // determined to satisfy the verified requirements. It cannot stand if
    // the objective of the case has the opposite answer.
    fn contradicts_objective(
        &mut self,
        performance: Instance,
        function: Handle,
        values: &[Value],
    ) -> Answer<bool> {
        let b = self.batch;
        let kind = b.kind(function)?;
        if !kind.is_a(Kind::VerificationCaseUsage) && !kind.is_a(Kind::VerificationCaseDefinition) {
            return Ok(false);
        }
        let [Value::Object(verdict)] = values else {
            return Ok(false);
        };
        let verdict = self.objects[*verdict].feature;
        let passes = |name| -> Answer<bool> {
            let kind = b.standard_target(&["VerificationCases", "VerdictKind", name])?;
            Ok(kind.is_some() && verdict == kind)
        };
        let passed = passes("pass")?;
        if !passed && !passes("fail")? {
            return Ok(false);
        }
        let Some(role) = b.standard_target(&["Cases", "Case", "obj"])? else {
            return Ok(false);
        };
        // The objective can itself be about the result of the case.
        if self.judged.contains(&performance) {
            return Ok(false);
        }
        self.judged.push(performance);
        let judgement = self.objective(performance, function, role);
        self.judged.pop();
        Ok(answered(judgement)?.is_some_and(|j| j.checked && j.answer == Some(!passed)))
    }

    fn objective(
        &mut self,
        performance: Instance,
        function: Handle,
        role: Handle,
    ) -> Answer<Judgement> {
        let Some(objective) = self.member_role(function, role)? else {
            return Err(Stop::Unsupported);
        };
        let context = self.scope(performance, objective)?;
        let objective = self.object(objective, context, Vec::new())?;
        self.nested(|e| e.judge(objective))
    }

    fn judge(&mut self, performance: Instance) -> Answer<Judgement> {
        let Some(performer) = self.performer(performance)? else {
            return Ok(Judgement::default());
        };
        let function = self.objects[performer].feature.ok_or(Stop::Unsupported)?;
        if self.is_requirement(function)? {
            return self.nested(|e| e.verdict(performer, function));
        }
        let answer = match self.result(performer)?.as_slice() {
            [Value::Data(Literal::Boolean(answer))] => Some(*answer),
            _ => None,
        };
        Ok(Judgement {
            answer,
            checked: answer.is_some(),
        })
    }

    // SysML 7.21.1 and Requirements::RequirementConstraintCheck::result. If
    // all assumptions are true, all required constraints must be true.
    fn verdict(&mut self, requirement: Instance, function: Handle) -> Answer<Judgement> {
        let checks = self.checks(requirement, function)?;
        let answer = match (checks.assumed, checks.required) {
            (Some(false), _) | (_, Some(true)) => Some(true),
            (Some(true), Some(false)) => Some(false),
            _ => None,
        };
        match checks.failure {
            Some(stop) if answer.is_none() => Err(stop),
            _ => Ok(Judgement {
                answer,
                checked: checks.checked && checks.required == answer,
            }),
        }
    }

    // The results of the assumptions, and those of the required constraints
    // and the composite nested requirements.
    pub(super) fn checks(&mut self, requirement: Instance, function: Handle) -> Answer<Checks> {
        let b = self.batch;
        let mut checks = Checks {
            assumed: Some(true),
            required: Some(true),
            checked: false,
            failure: None,
        };
        // An unknown general could state further constraints.
        if self.has_unknown_general(function)? {
            (checks.assumed, checks.required) = (None, None);
        }
        let mut stated = false;
        for edge in b.links(function, LinkProperty::FeatureMembership)? {
            self.budget.spend(1)?;
            let member = b.session.store.get(edge)?;
            let Some(check) = member.target else {
                return Err(Stop::Unsupported);
            };
            let kind = b.kind(check)?;
            let assumption = if member.kind.is_a(Kind::RequirementConstraintMembership) {
                // Until somebody sets its kind, it can be either.
                if b.unset_kind(edge)? {
                    (checks.assumed, checks.required) = (None, None);
                    continue;
                }
                b.enumeration_text(edge, Field::Kind, Some("assumption")) == Some("assumption")
            } else if kind.is_a(Kind::RequirementUsage)
                && b.flag(check, Field::IsComposite)
                && !b.in_language_library(check)?
            {
                false
            } else {
                continue;
            };
            let context = self.scope(requirement, check)?;
            // A constraint that need not exist cannot make the answer false,
            // and does not suffice for a true one.
            let bounds = self.declared_bounds(context, check)?;
            if matches!(bounds, Some((_, Some(0)))) {
                continue;
            }
            let certain = self.exact_count(context, check)?.is_some();
            let performance = self.object(check, context, Vec::new())?;
            let judgement = match self.judge(performance) {
                Ok(judgement) => judgement,
                Err(Stop::Unsupported) => Judgement::default(),
                Err(stop @ Stop::Error(_)) => return Err(stop),
                Err(stop) => {
                    checks.failure.get_or_insert(stop);
                    Judgement::default()
                }
            };
            let judgement = match judgement.answer {
                Some(false) if !certain => Judgement::default(),
                _ => judgement,
            };
            let total = if assumption {
                &mut checks.assumed
            } else {
                stated |= certain;
                checks.checked |= judgement.checked;
                &mut checks.required
            };
            *total = match (*total, judgement.answer) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        // SysML 7.21.1. A requirement contains at least one required
        // constraint. Without any it is incomplete, or only a text states it.
        if !stated {
            self.open(function, "requires nothing that can be checked")?;
            checks.required = None;
        }
        Ok(checks)
    }

    /// Whether a type can have members that are not known here: from an
    /// unresolved general, or from one that is written beside the type.
    pub(super) fn has_unknown_general(&mut self, ty: Handle) -> Answer<bool> {
        let b = self.batch;
        if b.has_unknown_general(ty)? {
            return Ok(true);
        }
        let mut todo = vec![ty];
        let mut seen = std::collections::HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) || b.in_language_library(h)? {
                continue;
            }
            self.budget.spend(1)?;
            for &edge in b.session.separate_edges(h) {
                if !b.kind(edge)?.is_a(Kind::Subsetting) {
                    return Ok(true);
                }
            }
            for edge in b.owned_relationships(h, Kind::Specialization) {
                todo.extend(b.session.store.get(edge)?.target);
            }
        }
        Ok(false)
    }

    // A quantity must have the dimension declared by the feature that it is
    // bound to. A plain number says nothing about its unit.
    pub(super) fn check_dimension(&self, role: Handle, values: &[Value]) -> Answer<()> {
        for value in values {
            let Value::Quantity(q) = value else { continue };
            if q.ratio().is_none() && !self.batch.accepts_quantity(role, Some(q))? {
                return Err(QuantityIssue::Dimension.into());
            }
        }
        Ok(())
    }

    // The values as written contradict their feature only if it declares
    // another dimension. Any other type is a matter of validation.
    pub(super) fn check_declared(&self, feature: Handle, values: &[Value]) -> Answer<()> {
        let Some(expected) = evidence(self.batch.scalar_quantity(feature))? else {
            return Ok(());
        };
        for value in values {
            if matches!(value, Value::Quantity(q) if q.ratio().is_none() && !q.fits(&expected)) {
                return Err(QuantityIssue::Dimension.into());
            }
        }
        Ok(())
    }

    // KerML 7.3.4.2 and 8.4.3.4, rule 6. A unique feature has the same thing
    // as a value only once, however many names lead to it. Equal data stays as
    // it is written: the library itself declares the numbers of a sum unique.
    pub(super) fn distinct(&mut self, feature: Handle, values: Values) -> Answer<Values> {
        let object = |v: &Value| matches!(v, Value::Object(_));
        if values.iter().filter(|v| object(v)).count() < 2 || !self.batch.is_unique(feature) {
            return Ok(values);
        }
        self.budget.spend(values.len())?;
        // Only values of one feature can be the same thing.
        let mut known: HashMap<(Handle, u32), Vec<Instance>> = HashMap::new();
        let mut steps: Vec<(Handle, Instance)> = Vec::new();
        let mut kept = Values::with_capacity(values.len());
        for value in values {
            if let Value::Object(object) = value {
                let source = &self.objects[object];
                let real = &self.objects[source.same.or(source.usage).unwrap_or(object)];
                let feature = real.feature.ok_or(Stop::Unsupported)?;
                // One performance of a step is also one occurrence.
                let step = self.batch.kind(feature)?.is_a(Kind::Step);
                if step || self.is_constructed_thing(real)? || self.is_thing(feature)? {
                    let others = known.entry((feature, real.index)).or_default();
                    if others.iter().any(|&other| self.same_object(other, object)) {
                        continue;
                    }
                    others.push(object);
                }
                // Performed actions that refer to one action can be the same.
                if step {
                    for &(other, instance) in &steps {
                        if other != feature
                            && (self.names(instance)?.contains(&feature)
                                || self.names(object)?.contains(&other))
                        {
                            return Ok(vec![Value::Unknown(feature)]);
                        }
                    }
                    steps.push((feature, object));
                }
            }
            kept.push(value);
        }
        // One of several values can be what another feature says is among them,
        // whatever the collection and the member are called here.
        for value in &kept {
            let &Value::Object(object) = value else {
                continue;
            };
            let source = &self.objects[object];
            if !source.vague || source.index > 0 {
                continue;
            }
            let collection = source.feature.ok_or(Stop::Unsupported)?;
            let mut users = self.users_of(collection)?;
            for &name in self.names(object)?.iter() {
                users.extend(self.users_of(name)?);
            }
            for other in &kept {
                let &Value::Object(other) = other else {
                    continue;
                };
                let own = self.objects[other].feature;
                let names = self.names(other)?;
                let mut names = names.iter().copied().chain(own);
                if own != Some(collection)
                    && names.any(|name| users.iter().any(|user| user.0 == name))
                {
                    return Ok(vec![Value::Unknown(feature)]);
                }
            }
        }
        // Two references that nothing sets can also name one thing.
        let (mut features, mut open) = (Vec::new(), self.can_be_one(&kept)?);
        for value in &kept {
            if let Value::Object(object) = *value {
                let real = &self.objects[self.objects[object].same.unwrap_or(object)];
                let known = real.constructed;
                if let Some(h) = real.feature.filter(|_| !known) {
                    let alone = !self.is_thing(h)? || self.batch.stands_alone(h)?;
                    open |= features
                        .iter()
                        .any(|&(other, sure)| other != h && !(sure && alone));
                    features.push((h, alone));
                }
            }
        }
        Ok(if open {
            vec![Value::Unknown(feature)]
        } else {
            kept
        })
    }

    // The result of a constructor says only through its type what it is.
    fn is_constructed_thing(&self, object: &Object) -> Answer<bool> {
        let b = self.batch;
        let result = object.feature.filter(|_| object.constructed);
        let Some(call) = result.map(|h| b.constructor_of(h)).transpose()?.flatten() else {
            return Ok(false);
        };
        Ok(match b.instantiated_type(call)? {
            Some(ty) => b.kind(ty)?.is_a(Kind::OccurrenceDefinition) || self.is_thing(ty)?,
            None => false,
        })
    }

    pub(super) fn check_count(
        &mut self,
        performance: Instance,
        role: Handle,
        values: &[Value],
    ) -> Answer<()> {
        self.check_number(performance, role, values, ONE)
    }

    // The same with this number for a usage that has only the default one.
    pub(super) fn check_number(
        &mut self,
        performance: Instance,
        role: Handle,
        values: &[Value],
        default: Range,
    ) -> Answer<()> {
        if values.iter().any(|v| matches!(v, Value::Unknown(_))) {
            return Ok(());
        }
        let Some((lower, upper)) = self.stated_bounds(performance, role, default)? else {
            return Ok(());
        };
        let count = values.len() as u128;
        if count < lower || upper.is_some_and(|upper| count > upper) {
            return Err(Stop::NotEvaluable);
        }
        Ok(())
    }

    // SysML 7.6.3. The multiplicity that the feature declares or else all those
    // that it inherits through redefinition, evaluated for this instance.
    pub(super) fn declared_bounds(&mut self, holder: Instance, role: Handle) -> Answer<Range> {
        self.stated_bounds(holder, role, ONE)
    }

    pub(super) fn stated_bounds(
        &mut self,
        holder: Instance,
        role: Handle,
        default: Range,
    ) -> Answer<Range> {
        let b = self.batch;
        let mut todo = vec![role];
        let mut seen = std::collections::HashSet::new();
        let mut all = None;
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            let Some(multiplicity) = b.multiplicity(h)? else {
                match b.resolved_generals(h) {
                    // What another of them redefines has no say of its own.
                    Ok(generals) => {
                        let hides = |h, g| h != g && b.redefines_role(h, g) == Ok(true);
                        let own = |&g: &Handle| !generals.iter().any(|&h| hides(h, g));
                        todo.extend(generals.iter().copied().filter(own));
                    }
                    Err(Error::Pending) => return Ok(None),
                    Err(error) => return Err(binding_error(error)),
                }
                continue;
            };
            if b.default_multiplicity(multiplicity)? {
                all = tighter(all, default);
                continue;
            }
            let range = match b.declared_range(h) {
                Err(Error::Pending) => None,
                range => range?,
            };
            let Some(range) = range else { return Ok(None) };
            let bounds = b.range_bounds(range, |bound| {
                bound.map_or(Ok(None), |bound| self.bound(range, bound, holder))
            })?;
            use UnlimitedNatural::*;
            let own = match (bounds.lower, bounds.upper) {
                (Some(Natural(low)), Some(Natural(high))) => (low, Some(high)),
                (Some(Natural(low)), Some(Infinity)) => (low, None),
                _ => return Ok(None),
            };
            all = tighter(all, Some(own));
        }
        Ok(all)
    }

    // None if the bound depends on a feature without a value.
    fn bound(
        &mut self,
        range: Handle,
        expression: Handle,
        holder: Instance,
    ) -> Answer<Option<UnlimitedNatural>> {
        if self.batch.kind(expression)?.is_a(Kind::LiteralExpression) {
            return Ok(self.batch.multiplicity_value_of(range, Some(expression))?);
        }
        match one(self.eval(expression, holder)?) {
            Some(Value::Data(Literal::Integer(n))) => match u128::try_from(n) {
                Ok(n) => Ok(Some(UnlimitedNatural::Natural(n))),
                Err(_) => Err(Stop::NotEvaluable),
            },
            Some(Value::Data(Literal::Infinity)) => Ok(Some(UnlimitedNatural::Infinity)),
            Some(Value::Unknown(_) | Value::Object(_)) => Ok(None),
            _ => Err(Stop::NotEvaluable),
        }
    }

    pub(super) fn exact_count(&mut self, holder: Instance, role: Handle) -> Answer<Option<u32>> {
        let bounds = self.bounds(holder, role)?;
        Ok(match bounds {
            Some((low, Some(high))) if low == high => u32::try_from(low).ok(),
            // In a collection without an upper bound it is still one member.
            Some((_, None)) if self.single(role)? => Some(1),
            _ => None,
        })
    }

    // SysML 7.6.3. A usage without a multiplicity has those of the usages that
    // it subsets. None if they are not known.
    pub(super) fn bounds(&mut self, holder: Instance, role: Handle) -> Answer<Range> {
        let mut bounds = self.inherited_bounds(holder, role, &mut Vec::new())?;
        // What is said about the same feature elsewhere holds as well.
        if let Some(of) = self.objects[holder].feature {
            for &h in self.same_features(of, role)?.iter().filter(|&&h| h != role) {
                let other = self.inherited_bounds(holder, h, &mut Vec::new())?;
                bounds = tighter(bounds, other);
            }
        }
        // An optional value bound to a required one cannot be absent.
        if bounds == Some((0, Some(1))) {
            let b = self.batch;
            for (tie, end) in self.equations_of(role, &[holder])? {
                if !tie.local
                    || tie.subsetting
                    || tie.holder(b) != b.structural_owner(role)
                    || !tie.value && !self.exists(tie.site)?
                {
                    continue;
                }
                let name = tie.ends[1 - end].links[0];
                if b.structural_owner(name) == tie.holder(b)
                    && matches!(
                        self.inherited_bounds(holder, name, &mut Vec::new())?,
                        Some((1, Some(1)))
                    )
                {
                    return Ok(Some((1, Some(1))));
                }
            }
        }
        Ok(bounds)
    }

    pub(super) fn inherited_bounds(
        &mut self,
        holder: Instance,
        role: Handle,
        seen: &mut Vec<Handle>,
    ) -> Answer<Range> {
        let b = self.batch;
        let declared = self.declared_bounds(holder, role)?;
        if declared.is_some() || !self.single(role)? {
            return Ok(declared);
        }
        // SysML 7.13.2. An end has one value.
        if b.is_end(role)? {
            return Ok(ONE);
        }
        // SysML 7.6.7. A variation of one thing has one value of a variant.
        if b.is_variant(role)? {
            if let Some(variation) = b.structural_owner(role) {
                if b.kind(variation)?.is_a(Kind::Feature)
                    && self.declared_bounds(holder, variation)? == ONE
                {
                    return Ok(ONE);
                }
            }
        }
        let mut all = Some((0, None));
        for &h in &self.roles(role)?.0 {
            for edge in b.owned_relationships(h, Kind::Subsetting) {
                self.budget.spend(1)?;
                let Some(target) = b.session.store.get(edge)?.target else {
                    continue;
                };
                if b.is_implied(edge)? {
                    continue;
                }
                let path = b.value_path(target)?;
                // The same feature as this holder has it.
                let general = match (path.as_slice(), self.objects[holder].feature) {
                    (&[feature], Some(of)) => self.member_role(of, feature)?.unwrap_or(feature),
                    _ => path[path.len() - 1],
                };
                if seen.contains(&general) {
                    continue;
                }
                seen.push(general);
                let bounds = match self.inherited_bounds(holder, general, seen)? {
                    // Each thing on the way has that many.
                    Some((_, Some(2..))) if path.len() > 1 => return Ok(None),
                    None => return Ok(None),
                    bounds => bounds,
                };
                all = tighter(all, bounds);
            }
        }
        Ok(all)
    }

    pub(super) fn has_one_value(&mut self, place: Place, reference: bool) -> Answer<bool> {
        Ok(self.count_of(place, reference)? == Some(1))
    }

    /// How many values the feature surely has. One that is only read as one thing
    /// (SysML 7.6.3) can be a collection, unless it is the same as one thing. What a
    /// reference names is one thing.
    pub(super) fn count_of(&mut self, place: Place, reference: bool) -> Answer<Option<u32>> {
        let (holder, field) = place;
        // SysML 7.13.2. The multiplicity of an end is that of its cross feature.
        if self.batch.is_end(field)? {
            return Ok(Some(1));
        }
        if reference && self.is_thing(field)? {
            return self.exact_count(holder, field);
        }
        // A snapshot that subsets a part is a portion of it, one of many.
        let portion = self.is_portion(field)?;
        let bounds = match portion {
            true => self.declared_bounds(holder, field)?,
            false => self.bounds(holder, field)?,
        };
        Ok(match bounds {
            Some((low, Some(high))) if low == high => u32::try_from(low).ok(),
            // Nothing says that an action without a number is ever performed.
            Some((_, None))
                if !portion
                    && !lacks_number(self.batch.kind(field)?)
                    && self.single(field)?
                    && self.is_at_most_one(place)? =>
            {
                Some(1)
            }
            _ => None,
        })
    }

    /// By its multiplicity, as an individual, or since it has the same values as one
    /// thing: `ref part one[1] = car;` or `bind car = garage.place;`.
    pub(super) fn is_at_most_one(&mut self, place: Place) -> Answer<bool> {
        let b = self.batch;
        if let Some(&known) = self.at_most_one.get(&place) {
            return Ok(known == Some(true));
        }
        // A place that waits for its answer says nothing new.
        self.at_most_one.insert(place, None);
        let cuts = self.cuts;
        // Places with the same values, each with the one that led to it.
        let mut same = vec![(place, 0)];
        let mut next = 0;
        let mut one = false;
        while let Some(&(at, _)) = same.get(next) {
            let known = self.at_most_one.get(&at) == Some(&Some(true));
            one = known
                || b.ties()?.lives.contains_key(&at.1)
                || matches!(self.bounds(at.0, at.1)?, Some((_, Some(..=1))));
            if one {
                break;
            }
            for other in self.same_values(at)? {
                let known = self.at_most_one.get(&other).copied();
                if matches!(known, None | Some(Some(true))) {
                    self.at_most_one.entry(other).or_insert(Some(false));
                    same.push((other, next));
                }
            }
            next += 1;
        }
        if one || self.cuts != cuts {
            // A "no" that was found on the way can come from a place that waited.
            self.at_most_one.retain(|_, one| *one != Some(false));
        }
        if one || self.cuts == cuts {
            self.at_most_one.insert(place, Some(one));
        } else {
            self.at_most_one.remove(&place);
        }
        let mut led = one.then_some(next);
        while let Some(at) = led {
            self.at_most_one.insert(same[at].0, Some(true));
            led = (at > 0).then_some(same[at].1);
        }
        Ok(one)
    }

    // What a binding or a value equates with the feature, on a path through one thing.
    fn same_values(&mut self, (holder, field): Place) -> Answer<Vec<Place>> {
        let b = self.batch;
        let mut found = Vec::new();
        for (tie, end) in self.equations_of(field, &[holder])? {
            self.budget.spend(1)?;
            if tie.subsetting || tie.default || tie.ends[end].links.len() != 1 {
                continue;
            }
            let Some(of) = self.instance_of(tie.holder(b), holder)? else {
                continue;
            };
            if !self.is_surely_there(of)? || !tie.value && !self.exists(tie.site)? {
                continue;
            }
            let other = &tie.ends[1 - end].links;
            if self.nested(|e| e.leads_to_one(other, of))? {
                found.extend(self.place(other, of)?);
            }
        }
        Ok(found)
    }

    // In `part bench { ref part dut = car; }` nothing says that there is a bench.
    fn is_surely_there(&mut self, mut object: Instance) -> Answer<bool> {
        while let Some(feature) = self.objects[object].feature {
            object = self.objects[object].owner;
            if !matches!(self.bounds(object, feature)?, Some((1.., _))) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether every holder on the way is one thing.
    pub(super) fn leads_to_one(&mut self, links: &[Handle], holder: Instance) -> Answer<bool> {
        for end in 1..links.len() {
            let Some(at) = self.place(&links[..end], holder)? else {
                return Ok(false);
            };
            if !self.is_at_most_one(at)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Whether there is exactly one link for each instance of its owner.
    pub(super) fn exists(&mut self, binding: Handle) -> Answer<bool> {
        let b = self.batch;
        let mut parts = vec![binding];
        parts.extend(b.links(
            binding,
            LinkProperty::OwnedMember(Kind::EndFeatureMembership),
        )?);
        for part in parts {
            // The multiplicity of an end belongs to its cross feature.
            for range in b.of_kind_in(part, Kind::MultiplicityRange)? {
                let Some(owner) = b.structural_owner(range) else {
                    continue;
                };
                let own = part == owner || b.structural_owner(owner) == Some(part);
                if own && self.declared_bounds(PACKAGE, owner)? != ONE {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    // Without a range of its own, a feature that subsets a collection still
    // names one of its members.
    pub(super) fn single(&self, role: Handle) -> Answer<bool> {
        let b = self.batch;
        Ok(!b.any_role(role, |h| Ok(b.multiplicity(h)?.is_some()))?)
    }
}

impl Batch {
    /// The common result of the assumptions or of the required constraints
    /// of a requirement. None if the model leaves it open.
    pub(in crate::batch::evaluation) fn requirement_checks(
        &self,
        requirement: Handle,
        required: bool,
    ) -> Answer<Option<bool>> {
        let mut evaluator = Evaluator::new(self);
        let context = evaluator.context(self.structural_owner(requirement))?;
        let performance = evaluator.object(requirement, context, Vec::new())?;
        let Some(performance) = evaluator.performer(performance)? else {
            return Ok(None);
        };
        let function = evaluator.objects[performance].feature;
        let checks = evaluator.checks(performance, function.ok_or(Stop::Unsupported)?)?;
        Ok(if required {
            checks.required
        } else {
            checks.assumed
        })
    }

    // The default of SysML 7.6.3 is a multiplicity without bounds. It subsets
    // exactlyOne unless the model names another multiplicity.
    fn default_multiplicity(&self, multiplicity: Handle) -> Answer<bool> {
        if self.kind(multiplicity)? != Kind::Multiplicity {
            return Ok(false);
        }
        for edge in self.owned_relationships(multiplicity, Kind::Specialization) {
            if !self.is_implied(edge)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Whether a feature or type can have this quantity, or a number if none
    // is given, as a value.
    pub(super) fn accepts_quantity(&self, role: Handle, value: Option<&Magnitude>) -> Answer<bool> {
        if let Some(expected) = evidence(self.scalar_quantity(role))? {
            return Ok(match value {
                Some(q) => q.fits(&expected),
                None => expected.dimensionless(),
            });
        }
        if value.is_none() {
            return Ok(false);
        }
        let Some(scalar) = self.standard_target(&["Quantities", "ScalarQuantityValue"])? else {
            return Err(Stop::Unsupported);
        };
        if !self.kind(role)?.is_a(Kind::Feature) {
            return Ok(self.specializes(scalar, role)?);
        }
        for ty in self.complete_types(role)? {
            if !self.specializes(scalar, ty)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

type Range = Option<(u128, Option<u128>)>;
const ONE: Range = Some((1, Some(1)));

// One that can be absent is at least one if it is there.
pub(super) fn least(bounds: Range) -> u128 {
    bounds.map_or(1, |b| b.0.max(1))
}

// What two known ranges allow together.
fn tighter(a: Range, b: Range) -> Range {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.into_iter().chain(b.1).min())),
        (known, other) => known.or(other),
    }
}
