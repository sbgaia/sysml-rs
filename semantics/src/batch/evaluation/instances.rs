//! Evaluate calculations, constraints and cases on the features of an
//! instance. An evaluation is itself an instance of its function: its inputs
//! are bound fields and its owner is the instance that performs it. A name is
//! read from the nearest enclosing instance that has the feature.
mod arrays;
mod census;
mod checks;
mod circles;
mod complex;
mod conversions;
mod equations;
mod frames;
mod functions;
mod identity;
mod members;
mod names;
mod operations;
mod reach;
mod reasons;
pub use reasons::{trace, OpenReason};
mod suppose;
mod tensors;
mod ties;
mod units;
mod usages;
mod vectors;
mod whichever;
pub(in crate::batch) use ties::Ties;

use super::calculations::{binding_error, Interface, Members};
use super::quantity::{Magnitude, QuantityError, QuantityIssue};
use super::{
    answered, Answer, Batch, Budget, Error, Field, Handle, Kind, Literal, Result, Stop,
    TransientFeature,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// A free quantity in the reference units declared by the model.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluatedQuantity {
    pub number: Literal,
    /// Reference unit identities with nonzero powers.
    pub units: Vec<(Handle, super::UnitPower)>,
}

// Evaluation recurses on the model's own nesting of calls and features.
const DEPTH: usize = 160;

type Instance = usize;

// Package members have no featuring instance.
const PACKAGE: Instance = 0;

struct Object {
    /// The feature or type that this instance is a value of.
    feature: Option<Handle>,
    owner: Instance,
    /// Separate values of one feature with an exact multiplicity.
    index: u32,
    fields: Vec<(Handle, Values)>,
    /// The value of a constructor instead of a declared feature.
    constructed: bool,
    /// The names of a constructed instance: the features that have it as value.
    named: Vec<Instance>,
    /// The same performance where the constraint that it refers to is
    /// declared. Whatever it inherits from there is read in that context.
    declaration: Option<Instance>,
    /// The other direction: the performance that refers to the constraint.
    usage: Option<Instance>,
    /// This is another name of that instance.
    same: Option<Instance>,
    /// One of several values that exist for certain, but a feature that can be
    /// one of them says more about it. Its own features are not known.
    vague: bool,
    /// One of several values that are none of those that these members have.
    apart: Rc<[Handle]>,
    /// What names it as an item of a collection, and the collection: the value in
    /// `part first :> wheels = wheels#(1)`.
    item: Option<(Handle, Handle)>,
}

impl Object {
    fn new(feature: Option<Handle>, owner: Instance, fields: Vec<(Handle, Values)>) -> Self {
        Self {
            feature,
            owner,
            index: 0,
            fields,
            constructed: false,
            named: Vec::new(),
            declaration: None,
            usage: None,
            same: None,
            vague: false,
            apart: Rc::default(),
            item: None,
        }
    }
}

#[derive(Clone)]
enum Value {
    Data(Literal),
    Quantity(Magnitude),
    /// The sum of no quantities. It has no unit of its own.
    Zero,
    Object(Instance),
    /// Values that the model does not determine, or their number.
    Unknown(Handle),
}

type Values = Vec<Value>;
/// One of the values that a feature has in an instance.
type Nth = (equations::Place, u32);
/// A feature of an instance, the members that the instance is none of, and whether
/// it is an item of its collection.
type Named = (Instance, Handle, Rc<[Handle]>, bool);

enum Slot {
    /// It is being computed, since this depth. Whether it was read meanwhile.
    Active(usize, bool),
    /// Left open, or without a value, by a circle that comes back to this depth.
    Open(usize, Option<(Values, bool)>),
    /// The values, and whether they rest on a default.
    Done(Values, bool),
}

struct Evaluator<'a> {
    batch: &'a Batch,
    budget: Budget,
    /// Refuse a sum that loses an exact offset instead of rounding it.
    strict: bool,
    /// The caller says that the model lists every member of a collection.
    listed: bool,
    depth: usize,
    /// The nesting once went too deep. A failure can come from that alone.
    exhausted: bool,
    objects: Vec<Object>,
    /// The calls that are being evaluated, from the outermost.
    calls: Vec<Instance>,
    /// The inputs of a call whose argument has several values in no order, and the
    /// collections whose values are the members that subset them (KerML 7.3.4.2).
    unordered: std::collections::HashSet<equations::Place>,
    /// What was read as one thing for a feature without a number, although what
    /// subsets it can be more things than that, and whether that counts now.
    several: Vec<Instance>,
    counting: bool,
    slots: HashMap<(Instance, Handle), Slot>,
    /// What contradicts each other in a collection. None while it is looked for.
    clashes: HashMap<equations::Asked, Option<equations::Clash>>,
    /// What the search for contradictions can cost, apart from the budget: without it
    /// an answer stands. None while it is searched.
    spare: Option<Budget>,
    /// How often a default was used.
    defaults: usize,
    /// The instances in the declared value of a feature.
    built: HashMap<equations::Place, Values>,
    contexts: HashMap<Handle, Instance>,
    features: HashMap<Handle, Rc<[Handle]>>,
    direct: Option<HashMap<Vec<Handle>, Handle>>,
    equations: HashMap<Handle, Option<Rc<[equations::Equation]>>>,
    /// A feature with all that it redefines, and whether every name among
    /// them is resolved.
    roles: HashMap<Handle, Rc<(Vec<Handle>, bool)>>,
    /// Features that can have the same instances as this one.
    names: HashMap<Named, Rc<[Handle]>>,
    /// The names of an instance that also hold for the thing that it is.
    shared_names: HashMap<(Instance, Instance), Rc<[Handle]>>,
    others: HashMap<Nth, circles::Names>,
    /// The features of which it is being asked what they are bound to.
    bound: Vec<(equations::Place, usize)>,
    /// The instance that stands for a feature as such a name.
    frames: HashMap<Nth, Instance>,
    /// The members of a type that redefine the same feature as another one.
    shared: HashMap<(Handle, Handle), Rc<[Handle]>>,
    /// Declarations of other types for the feature of an instance that can have both.
    elsewhere: HashMap<Handle, Rc<[Handle]>>,
    /// The usages of a definition at the end of a tie.
    tied_usages: HashMap<Handle, Rc<[Handle]>>,
    /// Whether the sides of a binding are being compared with its value.
    checking: bool,
    /// Whether the consequences of a default are being compared.
    supposing: bool,
    supposed: Vec<suppose::Supposed>,
    /// How often one feature had two fixed values that differ.
    conflicts: usize,
    /// How often a cycle was cut short. What was read meanwhile is not final.
    cuts: usize,
    /// The outermost depth that such a cycle came back to. An answer is final if
    /// nothing outside of its search was open then.
    reach: usize,
    /// What the open circles found so far.
    inside: Vec<circles::Inside>,
    /// Something was read while it was looked for, and more of it was found later.
    outdated: bool,
    /// Things that can be the same: a feature without a multiplicity, and the
    /// value of the one that subsets it.
    doubts: Vec<(Instance, Instance)>,
    /// Features of one instance of which each only names the others.
    equal: HashMap<equations::Place, Rc<equations::Equated>>,
    /// Whether a feature of an instance has no more than one value.
    /// It is not known yet for a place that waits for its answer.
    at_most_one: HashMap<equations::Place, Option<bool>>,
    /// The first classification that an unresolved name leaves undecided.
    lost: Option<Handle>,
    /// Whether a comparison was too close to decide.
    close: bool,
    /// The cases whose objective is being judged.
    judged: Vec<Instance>,
    members: HashMap<(Handle, Handle), Option<Handle>>,
    /// The collections of a feature that are declared again somewhere.
    redeclared: HashMap<Handle, Rc<[Handle]>>,
    interfaces: HashMap<Handle, Rc<Interface>>,
    /// A constructed instance is one public value, however it is reached.
    published: HashMap<Instance, Arc<TransientFeature>>,
    reasons: reasons::Reasons,
}

fn one<T>(mut values: Vec<T>) -> Option<T> {
    (values.len() == 1).then(|| values.remove(0))
}

/// A single evaluation keeps the object identities and the remaining work
/// budget while the caller selects successive features of its result.
pub struct InstanceQuery<'a> {
    evaluator: Evaluator<'a>,
    answer: Answer<Values>,
}

impl<'a> InstanceQuery<'a> {
    pub fn start(batch: &'a Batch, expression: Handle, members: Members) -> Answer<Self> {
        let mut evaluator = Evaluator::new(batch);
        evaluator.listed = members == Members::AllListed;
        let context = evaluator.lexical_context(expression)?;
        let answer = evaluator.start(expression, context);
        Ok(Self { evaluator, answer })
    }

    pub fn select(&mut self, index: usize, feature: Handle) {
        if let Ok(values) = &mut self.answer {
            let value = std::mem::take(values).into_iter().nth(index);
            self.answer = value
                .ok_or(Stop::NotEvaluable)
                .and_then(|value| self.evaluator.follow(vec![value], feature));
        }
    }

    /// Return the settled values and any unresolved classification.
    pub fn finish(mut self) -> (Answer<Option<Vec<Literal>>>, Option<Handle>) {
        let answer = self
            .answer
            .and_then(|values| self.evaluator.settled(values));
        let answer = match answer {
            Ok(None) if self.evaluator.close => Err(Stop::Quantity(QuantityError::Close)),
            answer => answer,
        };
        (answer, self.evaluator.lost)
    }
}

impl Batch {
    // A default can be replaced when a type is instantiated (KerML 8.4.4.11).
    // Only a test independent of defaults can decide a branch for validation.
    pub(super) fn fixed_test(&self, test: Handle) -> Answer<bool> {
        let mut evaluator = Evaluator::new(self);
        let context = evaluator.lexical_context(test)?;
        let values = evaluator.start(test, context)?;
        match values.as_slice() {
            [Value::Data(Literal::Boolean(t))] if evaluator.defaults == 0 => Ok(*t),
            _ => Err(Stop::Unsupported),
        }
    }

    /// Whether a feature surely has a value.
    pub(super) fn has_value(&self, feature: Handle) -> Answer<bool> {
        let mut evaluator = Evaluator::new(self);
        let holder = evaluator.context(self.structural_owner(feature))?;
        match answered(evaluator.bounds(holder, feature))?.flatten() {
            Some((1.., _)) => Ok(true),
            Some((_, None)) => evaluator.single(feature),
            _ => Ok(false),
        }
    }

    pub(super) fn evaluate_instance_quantity(&self, expression: Handle) -> Answer<Magnitude> {
        let mut evaluator = Evaluator::new(self);
        evaluator.strict = true;
        let context = evaluator.lexical_context(expression)?;
        match one(evaluator.start(expression, context)?) {
            Some(Value::Quantity(q)) => Ok(q),
            Some(Value::Unknown(_)) if evaluator.close => Err(Stop::Quantity(QuantityError::Close)),
            Some(Value::Data(_)) => Err(Error::WrongKind.into()),
            Some(Value::Unknown(_)) => Err(Stop::Quantity(QuantityError::NoValue)),
            _ => Err(Stop::Unsupported),
        }
    }
}

impl Batch {
    pub(super) fn enumerated(&self, feature: Handle) -> Result<bool> {
        Ok(match self.structural_owner(feature) {
            Some(owner) => self.kind(owner)? == Kind::EnumerationDefinition,
            None => false,
        })
    }
}

impl<'a> Evaluator<'a> {
    fn new(batch: &'a Batch) -> Self {
        Self {
            batch,
            budget: Budget(1 << 20),
            strict: false,
            listed: false,
            depth: DEPTH,
            exhausted: false,
            objects: vec![Object::new(None, PACKAGE, Vec::new())],
            calls: Vec::new(),
            unordered: std::collections::HashSet::new(),
            several: Vec::new(),
            counting: false,
            slots: HashMap::new(),
            clashes: HashMap::new(),
            spare: Some(Budget(1 << 18)),
            defaults: 0,
            built: HashMap::new(),
            contexts: HashMap::new(),
            features: HashMap::new(),
            direct: None,
            equations: HashMap::new(),
            roles: HashMap::new(),
            names: HashMap::new(),
            shared_names: HashMap::new(),
            others: HashMap::new(),
            bound: Vec::new(),
            frames: HashMap::new(),
            shared: HashMap::new(),
            elsewhere: HashMap::new(),
            tied_usages: HashMap::new(),
            checking: false,
            supposing: false,
            supposed: Vec::new(),
            conflicts: 0,
            cuts: 0,
            reach: 0,
            inside: Vec::new(),
            outdated: false,
            doubts: Vec::new(),
            equal: HashMap::new(),
            at_most_one: HashMap::new(),
            lost: None,
            close: false,
            judged: Vec::new(),
            members: HashMap::new(),
            redeclared: HashMap::new(),
            interfaces: HashMap::new(),
            published: HashMap::new(),
            reasons: Default::default(),
        }
    }

    fn start(&mut self, expression: Handle, context: Instance) -> Answer<Values> {
        let kind = self.batch.kind(expression)?;
        if kind.is_a(Kind::CalculationUsage)
            || kind.is_a(Kind::ConstraintUsage)
            || matches!(
                kind,
                Kind::Expression | Kind::BooleanExpression | Kind::Invariant
            )
        {
            let performance = self.object(expression, context, Vec::new())?;
            let values = self.result(performance)?;
            let boolean = |v: &Value| match v {
                Value::Data(value) => matches!(value, Literal::Boolean(_)),
                Value::Quantity(_) | Value::Zero => false,
                Value::Object(_) | Value::Unknown(_) => true,
            };
            let truth = kind != Kind::Expression && !kind.is_a(Kind::CalculationUsage);
            if truth && !values.iter().all(boolean) {
                return Err(Stop::NotEvaluable);
            }
            return Ok(values);
        }
        let values = self.eval(expression, context)?;
        if self.batch.member_kind(expression)? == Some(Kind::FeatureValue) {
            if let Some(feature) = self.batch.structural_owner(expression) {
                self.check_declared(feature, &values)?;
            }
        }
        Ok(values)
    }

    fn object(
        &mut self,
        feature: Handle,
        owner: Instance,
        fields: Vec<(Handle, Values)>,
    ) -> Answer<Instance> {
        self.budget.spend(1 + fields.len())?;
        self.objects.push(Object::new(Some(feature), owner, fields));
        Ok(self.objects.len() - 1)
    }

    // An expression outside a call is evaluated for an arbitrary instance of
    // each enclosing type.
    fn lexical_context(&mut self, expression: Handle) -> Answer<Instance> {
        let b = self.batch;
        let owner = b.structural_owner(expression);
        // The feature binds its value in the instance that has the feature.
        let owner = match b.member_kind(expression)? {
            // A filter applies to elements of the model, not to instances.
            Some(Kind::ElementFilterMembership) => return Err(Stop::Unsupported),
            Some(Kind::FeatureValue) => owner.and_then(|feature| b.structural_owner(feature)),
            _ => owner,
        };
        self.context(owner)
    }

    fn context(&mut self, mut innermost: Option<Handle>) -> Answer<Instance> {
        let b = self.batch;
        let mut types = Vec::new();
        let mut context = PACKAGE;
        while let Some(h) = innermost {
            self.budget.spend(1)?;
            if let Some(&known) = self.contexts.get(&h) {
                context = known;
                break;
            }
            let kind = b.kind(h)?;
            let performs = !kind.is_a(Kind::Expression)
                || kind == Kind::Expression
                || kind.is_a(Kind::CalculationUsage)
                || kind.is_a(Kind::BooleanExpression);
            if kind.is_a(Kind::Type) && performs {
                types.push(h);
            }
            innermost = b.structural_owner(h);
        }
        for h in types.into_iter().rev() {
            context = self.object(h, context, Vec::new())?;
            self.contexts.insert(h, context);
        }
        Ok(context)
    }

    fn roles(&mut self, feature: Handle) -> Answer<Rc<(Vec<Handle>, bool)>> {
        if let Some(known) = self.roles.get(&feature) {
            return Ok(Rc::clone(known));
        }
        let roles = Rc::new(self.batch.value_roles(feature)?);
        self.roles.insert(feature, Rc::clone(&roles));
        Ok(roles)
    }

    fn member_role(&mut self, of: Handle, role: Handle) -> Answer<Option<Handle>> {
        if let Some(&known) = self.members.get(&(of, role)) {
            return Ok(known);
        }
        self.budget.spend(1)?;
        let found = self.instance_feature(of, role)?;
        self.members.insert((of, role), found);
        Ok(found)
    }

    // Own and inherited features, without those that a redefinition hides, or
    // the members of a package.
    fn features(&mut self, of: Handle) -> Answer<Rc<[Handle]>> {
        if let Some(known) = self.features.get(&of) {
            return Ok(Rc::clone(known));
        }
        let b = self.batch;
        let wanted = if b.kind(of)?.is_a(Kind::Type) {
            Kind::FeatureMembership
        } else {
            Kind::OwningMembership
        };
        let mut features = Vec::new();
        let inherited = if wanted == Kind::FeatureMembership {
            b.inherited(of)?
        } else {
            Vec::new()
        };
        let inherited = inherited.into_iter().map(|(id, _)| id);
        for id in b.children(of)?.iter().copied().chain(inherited) {
            let member = b.session.store.get(id)?;
            if member.kind.is_a(wanted) {
                features.push(member.target.ok_or(Stop::Unsupported)?);
            }
        }
        self.budget.spend(features.len())?;
        let features: Rc<[Handle]> = features.into();
        self.features.insert(of, Rc::clone(&features));
        Ok(features)
    }

    // The most specific feature with the role. The parameters of a
    // calculation can also redefine those of its generals by position.
    fn instance_feature(&mut self, of: Handle, role: Handle) -> Answer<Option<Handle>> {
        let b = self.batch;
        let kind = b.kind(of)?;
        let positional = kind.is_a(Kind::Behavior) || kind.is_a(Kind::Step);
        let has_role = |field, role| -> Answer<bool> {
            if positional {
                return b.calculation_role(field, role);
            }
            b.redefines_role(field, role).map_err(binding_error)
        };
        let mut found: Vec<Handle> = Vec::new();
        for &field in self.features(of)?.iter() {
            if found.contains(&field) || !has_role(field, role)? {
                continue;
            }
            let mut hidden = false;
            for &other in &found {
                hidden |= has_role(other, field)?;
            }
            if hidden {
                continue;
            }
            let mut kept = vec![field];
            for other in found {
                if !has_role(field, other)? {
                    kept.push(other);
                }
            }
            found = kept;
        }
        match found.as_slice() {
            [field] => Ok(Some(*field)),
            // A constructed instance has the other features of its type.
            [] => match b.constructor_of(of)? {
                Some(call) => {
                    let ty = b.instantiated_type(call)?.ok_or(Stop::Unresolved(call))?;
                    Ok(b.effective_feature(of, role)?
                        .or(self.member_role(ty, role)?))
                }
                None => self.stand_in(of, role),
            },
            // Features of two generals that redefine this one are equal.
            _ => match self.stand_in(of, role)? {
                None => Err(Stop::Unsupported),
                found => Ok(found),
            },
        }
    }

    // Find the nearest enclosing instance that has the feature.
    fn holder(
        &mut self,
        role: Handle,
        mut context: Instance,
    ) -> Answer<Option<(Instance, Handle)>> {
        while let Some(feature) = self.objects[context].feature {
            if let Some(field) = self.member_role(feature, role)? {
                return Ok(Some((
                    self.objects[context].usage.unwrap_or(context),
                    field,
                )));
            }
            context = self.objects[context].owner;
        }
        Ok(None)
    }

    // Without an enclosing instance, any instance of the owner has the feature.
    fn locate(&mut self, role: Handle, context: Instance) -> Answer<(Instance, Handle)> {
        if let Some(found) = self.holder(role, context)? {
            return Ok(found);
        }
        let home = self.context(self.batch.owning_type(role)?)?;
        Ok(match self.objects[home].feature {
            Some(owner) => (home, self.member_role(owner, role)?.unwrap_or(role)),
            None => (PACKAGE, role),
        })
    }

    fn read(&mut self, role: Handle, context: Instance) -> Answer<Values> {
        let (holder, field) = self.locate(role, context)?;
        self.member(holder, field)
    }

    // The value given by a call or a constructor.
    fn supplied(&self, holder: Instance, field: Handle) -> Option<Values> {
        let mut fields = self.objects[holder].fields.iter();
        fields.find(|(h, _)| *h == field).map(|(_, v)| v.clone())
    }

    // The values of a feature that belongs to this instance.
    fn member(&mut self, holder: Instance, field: Handle) -> Answer<Values> {
        let known = self.actual_place((holder, field))?;
        if known != (holder, field) {
            return self.member(known.0, known.1);
        }
        if self.objects[holder].vague && !self.is_new_here((holder, field))? {
            // Nothing can replace a value that the type fixes.
            let b = self.batch;
            let value = b.parameter_binding(field).map_err(binding_error)?;
            if value.is_none_or(|e| b.flag(e, Field::IsDefault) || b.flag(e, Field::IsInitial)) {
                return Ok(vec![Value::Unknown(field)]);
            }
        }
        let holds = &self.objects[holder];
        // Another feature of the type can contradict an argument, but nothing
        // is equated with a feature of the library.
        if holds.constructed && holds.named.is_empty() && self.batch.in_language_library(field)? {
            if let Some(values) = self.supplied(holder, field) {
                self.budget.spend(values.len())?;
                return Ok(values);
            }
        }
        let place = (holder, field);
        match self.slots.get_mut(&place) {
            Some(Slot::Active(depth, read)) => {
                *read = true;
                self.reach = self.reach.max(*depth);
                return Err(Stop::Unbounded);
            }
            Some(Slot::Open(depth, values)) => {
                self.cuts += 1;
                self.reach = self.reach.max(*depth);
                let (values, rests) = values.clone().ok_or(Stop::Unbounded)?;
                self.defaults += usize::from(rests);
                self.budget.spend(values.len())?;
                return Ok(values);
            }
            Some(Slot::Done(values, rests)) => {
                self.defaults += usize::from(*rests);
                self.budget.spend(values.len())?;
                return Ok(values.clone());
            }
            None => (),
        }
        let start = self.inside.len();
        let before = self.defaults;
        let (answer, reach) = self.circle(|e| {
            e.slots.insert(place, Slot::Active(e.depth, false));
            let answer = e.noted(field, |e| e.nested(|e| e.compute(holder, field)));
            let read = matches!(e.slots.remove(&place), Some(Slot::Active(_, true)));
            // A value that a cycle left open can be known to another reader.
            let known = matches!(&answer, Ok(values)
                if !values.iter().any(|v| matches!(v, Value::Unknown(_))));
            (answer, read && known)
        });
        let used = self.defaults;
        match answer {
            Ok(values) => {
                self.budget.spend(values.len())?;
                if reach > 0 && values.iter().any(|v| matches!(v, Value::Unknown(_))) {
                    self.inside.push(circles::Inside::Slot(place));
                    let open = Slot::Open(reach, Some((values.clone(), used != before)));
                    self.slots.insert(place, open);
                    return Ok(values);
                }
                self.name_constructed(holder, field, &values)?;
                let slot = Slot::Done(values.clone(), used != before);
                self.slots.insert(place, slot);
                // The names that waited for this value can be found now.
                let waited = match reach {
                    0 => self.inside.split_off(start),
                    _ => Vec::new(),
                };
                for of in self.close(waited, false) {
                    answered(self.names_of(of))?;
                }
                self.defaults = used;
                Ok(values)
            }
            Err(Stop::Unbounded) => {
                if reach > 0 {
                    self.inside.push(circles::Inside::Slot(place));
                }
                self.slots.insert(place, Slot::Open(reach, None));
                Err(Stop::Unbounded)
            }
            Err(stop) => Err(stop),
        }
    }

    // The constructed instance that has this name.
    fn constructed(&self, name: Instance) -> Option<Instance> {
        let real = self.objects[name].same?;
        self.objects[real].constructed.then_some(real)
    }

    // A constructed instance has one place for each feature, whatever its name.
    fn actual_place(&mut self, (holder, field): (Instance, Handle)) -> Answer<(Instance, Handle)> {
        let Some(object) = self.constructed(holder) else {
            return Ok((holder, field));
        };
        let result = self.objects[object].feature.ok_or(Stop::Unsupported)?;
        let known = self.same_role(result, field)?;
        Ok(known.map_or((holder, field), |field| (object, field)))
    }

    // The feature of another description of the same instance. Each of them can
    // redefine what they have in common.
    fn same_role(&mut self, of: Handle, field: Handle) -> Answer<Option<Handle>> {
        let b = self.batch;
        let mut roles = vec![field];
        // Before completion the positions of the arguments are not yet
        // redefinitions.
        roles.extend(b.positional_target(field)?);
        let mut next = 0;
        while let Some(&role) = roles.get(next) {
            if let Some(known) = self.member_role(of, role)? {
                return Ok(Some(known));
            }
            next += 1;
            b.session.direct_redefinitions(role, |general| {
                if !roles.contains(&general) {
                    roles.push(general);
                }
            })?;
        }
        Ok(None)
    }

    // What a feature declares about its value also holds for an instance that
    // a constructor gives it.
    fn name_constructed(
        &mut self,
        holder: Instance,
        field: Handle,
        values: &[Value],
    ) -> Answer<()> {
        for value in values {
            let &Value::Object(object) = value else {
                continue;
            };
            if !self.objects[object].constructed {
                continue;
            }
            let mut places = vec![(holder, field)];
            for name in self.objects[holder].named.clone() {
                let feature = self.objects[name].feature.ok_or(Stop::Unsupported)?;
                places.extend(self.same_role(feature, field)?.map(|field| (name, field)));
            }
            for place in places {
                self.named_as(place, object)?;
            }
        }
        Ok(())
    }

    fn compute(&mut self, holder: Instance, field: Handle) -> Answer<Values> {
        let b = self.batch;
        let links = b.chain_links(field)?;
        if !links.is_empty() {
            let values = self.along(&links, holder)?;
            return self.distinct(field, values);
        }
        if self.declared_unit(field)? {
            return Ok(vec![Value::Object(self.object(
                field,
                holder,
                Vec::new(),
            )?)]);
        }
        self.equated_value(holder, field)
    }

    fn follow(&mut self, source: Values, role: Handle) -> Answer<Values> {
        // KerML 9.2.2.2.1. The feature `self` relates each thing to itself only.
        if self.batch.name(role)? == "self" {
            let own = self.batch.standard_target(&["Base", "Anything", "self"])?;
            if own.is_some_and(|own| self.batch.redefines_role(role, own) == Ok(true)) {
                return Ok(source);
            }
        }
        let mut result = Vec::new();
        for value in source {
            self.budget.spend(1)?;
            match value {
                Value::Object(object) => {
                    let feature = self.objects[object].feature;
                    if let Some(elements) = self.batch.annotated_values(feature, role)? {
                        result.extend(self.reflected(elements)?);
                        continue;
                    }
                    match self.named_member(object, role)? {
                        Some((object, field)) => {
                            let values = self.member(object, field)?;
                            self.budget.spend(values.len())?;
                            result.extend(values);
                        }
                        None => result.push(Value::Unknown(role)),
                    }
                }
                Value::Unknown(_) => result.push(Value::Unknown(role)),
                Value::Data(Literal::Metaclass(element)) => {
                    let budget = &mut self.budget;
                    let values = self.batch.reflected_value(element, role, false, budget)?;
                    result.extend(self.reflected(values)?);
                }
                Value::Quantity(q) => {
                    let Some(roles) = self.vector_roles()? else {
                        return Err(Stop::Unsupported);
                    };
                    let is = |known| {
                        Ok::<_, Stop>(
                            self.batch.redefines_role(role, known)?
                                || self.batch.redefines_role(known, role)?,
                        )
                    };
                    if is(roles.reference)? {
                        result.extend(self.written_unit(&q, role)?);
                        continue;
                    }
                    if !is(roles.num)? {
                        return Err(Stop::Unsupported);
                    }
                    // A computed quantity has no unit in which it is written.
                    let number = q.reading().cloned();
                    result.push(number.map_or(Value::Unknown(role), Value::Data));
                }
                _ => return Err(Stop::Unsupported),
            }
        }
        Ok(result)
    }

    fn nested<T>(&mut self, run: impl FnOnce(&mut Self) -> Answer<T>) -> Answer<T> {
        let Some(depth) = self.depth.checked_sub(1) else {
            self.exhausted = true;
            return Err(Stop::Unsupported);
        };
        self.depth = depth;
        let answer = run(self);
        self.depth += 1;
        answer
    }

    fn interface(&mut self, function: Handle) -> Answer<Rc<Interface>> {
        if let Some(known) = self.interfaces.get(&function) {
            return Ok(Rc::clone(known));
        }
        self.budget.spend(1)?;
        let interface = Rc::new(self.batch.calculation_interface(function, false)?);
        self.interfaces.insert(function, Rc::clone(&interface));
        Ok(interface)
    }

    // Convert to public values unless one of them is undetermined. A part
    // or an enumerated value denotes itself, an attribute without a value
    // does not.
    fn settled(&mut self, values: Values) -> Answer<Option<Vec<Literal>>> {
        self.budget.spend(values.len())?;
        let mut result = Vec::with_capacity(values.len());
        for value in values {
            let value = match value {
                Value::Unknown(_) => return Ok(None),
                Value::Data(value) => Self::published_number(value)?,
                Value::Zero => Literal::Integer(0),
                // A computed ratio is a number, a written one keeps its unit.
                Value::Quantity(q) => match q.ratio() {
                    Some(number) if q.reading().is_none() => {
                        Self::published_number(number.clone())?
                    }
                    _ => {
                        let mut q = q.projected()?;
                        q.number = Self::published_number(q.number)?;
                        Literal::Quantity(q.into())
                    }
                },
                Value::Object(object) => {
                    if !self.denotes_itself(object)? {
                        let source = &self.objects[object];
                        let (owner, feature) = (source.owner, source.feature);
                        let feature = feature.ok_or(Stop::Unsupported)?;
                        if !self.declared_unit(feature)? {
                            return Ok(None);
                        }
                        // Outside, a unit stands for the value it is given.
                        let given = self.nested(|e| {
                            let given = e.equated_value(owner, feature)?;
                            // A base unit is its own value.
                            if let [Value::Object(value)] = given[..] {
                                let value = &e.objects[value];
                                if (value.owner, value.feature) == (owner, Some(feature)) {
                                    return Err(Stop::Unsupported);
                                }
                            }
                            // A product of units has no value but its name.
                            if e.is_product(&given)? {
                                return Ok(Some(vec![Literal::Element(feature)]));
                            }
                            e.settled(given)
                        })?;
                        let Some(value) = given.and_then(one) else {
                            return Ok(None);
                        };
                        result.push(value);
                        continue;
                    }
                    match self.public_object(object)? {
                        Some(value) => value,
                        None => return Ok(None),
                    }
                }
            };
            result.push(value);
        }
        Ok(Some(result))
    }

    fn public_object(&mut self, mut object: Instance) -> Answer<Option<Literal>> {
        // The thing itself, and not a reference to it.
        if !self.is_step(object)? {
            object = self.objects[object].same.unwrap_or(object);
        }
        if let Some(known) = self.published.get(&object) {
            return Ok(Some(Literal::Transient(Arc::clone(known))));
        }
        let source = &self.objects[object];
        let feature = source.feature.ok_or(Stop::Unsupported)?;
        if !source.constructed {
            return Ok(Some(Literal::Element(feature)));
        }
        // Nested deeper than a caller can be expected to follow.
        if self.depth == 0 {
            return Err(Error::Limit.into());
        }
        let mut fields = Vec::with_capacity(source.fields.len());
        let mut open = Vec::new();
        let supplied: Vec<_> = source.fields.iter().map(|&(field, _)| field).collect();
        for field in supplied {
            // Something else can contradict the argument.
            let values = match self.member(object, field) {
                Err(Stop::Unsupported) if self.exhausted => return Err(Error::Limit.into()),
                values => values?,
            };
            match self.nested(|e| e.settled(values))? {
                Some(values) => fields.push((field, values)),
                None => open.push(field),
            }
        }
        let result = Arc::new(TransientFeature::Constructed {
            result: feature,
            fields,
            open,
        });
        self.published.insert(object, Arc::clone(&result));
        Ok(Some(Literal::Transient(result)))
    }

    fn denotes_itself(&self, object: Instance) -> Answer<bool> {
        let b = self.batch;
        let source = &self.objects[object];
        let feature = source.feature.ok_or(Stop::Unsupported)?;
        Ok(source.constructed || b.enumerated(feature)? || self.is_thing(feature)?)
    }

    // Whether the values are things with an identity, and not data.
    fn is_thing(&self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        let kind = b.kind(feature)?;
        Ok(!kind.is_a(Kind::Step)
            && (kind.is_a(Kind::OccurrenceUsage)
                || b.specializes_standard(feature, &["Occurrences", "Occurrence"])?))
    }

    fn quantity_stop(error: QuantityError) -> Stop {
        match error {
            QuantityError::Model(Error::Unsupported | Error::Pending) => Stop::Unsupported,
            QuantityError::Model(Error::WrongKind) => Stop::NotEvaluable,
            QuantityError::Model(Error::Cycle) => Stop::Unbounded,
            QuantityError::Model(error) => Stop::Error(error),
            other => Stop::Quantity(other),
        }
    }

    fn construct(&mut self, call: Handle, context: Instance) -> Answer<Values> {
        let (result, arguments) = self.batch.constructor_fields(call, &mut self.budget)?;
        let mut fields = Vec::with_capacity(arguments.len());
        for (field, expression) in arguments {
            let values = match self.eval(expression, context) {
                // An endless recursion has no result, not an open argument.
                Err(Stop::Quantity(QuantityError::Close)) => {
                    self.close = true;
                    vec![Value::Unknown(field)]
                }
                Err(Stop::Unsupported) if !self.exhausted => vec![Value::Unknown(field)],
                values => values?,
            };
            fields.push((field, values));
        }
        let object = self.object(result, PACKAGE, fields)?;
        self.objects[object].constructed = true;
        Ok(vec![Value::Object(object)])
    }
}
