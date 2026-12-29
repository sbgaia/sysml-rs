//! What an expression supplies, independently of the role it plays.
//! A guard redefines the Boolean result of its evaluation, which would
//! otherwise hide the type of the value bound to that result.
use super::multiplicity::Bounds;
use super::{Checks, Error, Field, Handle, Kind, Result, Severity};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;
use sysml_semantics::batch::evaluation::{EvaluatedValue, Evaluation, UnlimitedNatural};
use sysml_semantics::batch::LinkProperty;
use UnlimitedNatural::{Infinity, Natural};

/// The types of each input parameter of a function, None while unknown.
type Inputs = Rc<[Result<Option<Vec<Handle>>>]>;

/// All workers in one validation pass see the same function hierarchy.
pub(super) type Implementations = OnceLock<Result<HashMap<Handle, Vec<Handle>>>>;

/// Local to a worker within one immutable validation pass.
#[derive(Default)]
pub(super) struct Values {
    known: RefCell<HashMap<Handle, Supply>>,
    // Every call of an abstract function compares with the same candidates.
    inputs: RefCell<HashMap<Handle, Inputs>>,
    relations: RefCell<HashMap<(Handle, Handle), Option<bool>>>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Unknown,
    /// A feature or type that every value conforms to.
    Declared(Handle),
    /// An abstract function with this result. Its concrete subtypes that
    /// accept the arguments decide the values (KerML 8.4.4.9.6).
    Abstract {
        result: Handle,
        applicable: Rc<[Handle]>,
        // At least one subtype accepts every value of the arguments.
        certain: bool,
        // Without any concrete subtype the library has no verdict.
        known: bool,
    },
}

/// The alternatives for the values of one expression, and their number.
/// No alternatives remain when an expression never yields a value.
#[derive(Clone, PartialEq)]
struct Supply {
    // In declaration order, so that a finding that names only the first
    // function names the same one after each load.
    sources: BTreeSet<Source>,
    count: Bounds,
}

impl Supply {
    fn one(source: Source, count: Bounds) -> Self {
        Self {
            sources: BTreeSet::from([source]),
            count,
        }
    }

    fn unknown() -> Self {
        Self::one(Source::Unknown, Bounds::UNKNOWN)
    }

    /// What an open answer leaves. Other errors end the validation.
    fn undecided(error: Error) -> Result<Self> {
        match error {
            open!() | Error::Duplicate => Ok(Self::unknown()),
            error => Err(error),
        }
    }
}

enum Rule {
    /// The same values as the only operand.
    Same,
    /// A declared result bound to the only operand.
    Bound(Handle),
    /// Some of the values of the only operand.
    Some,
    Either,
    Coalesce,
    Sequence,
    Collect,
    Chain(Handle),
    Call {
        function: Handle,
        result: Handle,
        operator: bool,
    },
}

enum Step {
    Done(Supply),
    Combine(Vec<Handle>, Rule),
}

/// An expression with its operands.
type Combined = (Handle, Vec<Handle>, Rule);

// The last field tells whether some value could still conform.
struct Fit {
    holds: Option<bool>,
    possible: bool,
}

pub(super) fn literal_function(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::LiteralBoolean => Some("LiteralBooleanEvaluation"),
        Kind::LiteralInteger => Some("LiteralIntegerEvaluation"),
        Kind::LiteralRational => Some("LiteralRationalEvaluation"),
        Kind::LiteralString => Some("LiteralStringEvaluation"),
        _ => None,
    }
}

impl Checks<'_> {
    // A computed result can be narrower than the generic function's
    // return. Require agreement across branches and viable overloads.
    pub(super) fn binding_supply(&self, expr: Handle, required: &[Handle]) -> Result<bool> {
        let mut answer = None;
        for source in &self.supply(expr)?.sources {
            // The result of every implementation redefines the one declared by
            // the abstract function (KerML checkFeatureResultRedefinition).
            // A conforming declaration therefore covers all of them.
            if let Source::Abstract { result, .. } = source {
                let types = self.value_types(*result)?.unwrap_or_default();
                if self.computed_binding(&types, required) == Ok(true) {
                    if answer.replace(true) == Some(false) {
                        return Err(Error::Pending);
                    }
                    continue;
                }
            }
            let candidates = match source {
                Source::Declared(t) => std::slice::from_ref(t),
                Source::Abstract {
                    applicable,
                    certain: true,
                    ..
                } if !applicable.is_empty() => applicable.as_ref(),
                _ => return Err(Error::Pending),
            };
            for &t in candidates {
                let types = if self.batch.kind(t)?.is_a(Kind::Feature) {
                    self.value_types(t)?.ok_or(Error::Pending)?
                } else {
                    vec![t]
                };
                let fits = self.computed_binding(&types, required)?;
                if answer
                    .replace(fits)
                    .is_some_and(|previous| previous != fits)
                {
                    return Err(Error::Pending);
                }
            }
        }
        answer.ok_or(Error::Pending)
    }

    // The expression that a feature takes its value from, or the one that a
    // trigger watches.
    pub(super) fn bound_expression(&self, feature: Handle) -> Result<Option<Handle>> {
        let b = self.batch;
        let Some(edge) = b.owned_relationships(feature, Kind::FeatureValue).next() else {
            return Ok(None);
        };
        let Some(expr) = b.node(edge)?.target else {
            return Ok(None);
        };
        if b.kind(expr)? == Kind::FeatureReferenceExpression {
            if let Ok(Some(body)) = b.feature_referent(expr) {
                if b.structural_owner(body) == Some(expr) {
                    return Ok(Some(body));
                }
            }
        }
        Ok(Some(expr))
    }

    // Why the type of the expression is not known, if that is only for the
    // broad result that a function declares.
    pub(super) fn broad_message(&self, expr: Handle) -> Result<Option<String>> {
        let b = self.batch;
        if self.rests_on_open_name(expr)? {
            return Ok(None);
        }
        let supply = match self.supply(expr) {
            Err(open!() | Error::Duplicate) => return Ok(None),
            supply => supply?,
        };
        for source in &supply.sources {
            let Source::Abstract { result, .. } = source else {
                continue;
            };
            let Some(function) = b.owning_type(*result)? else {
                continue;
            };
            let mut names = Vec::new();
            for t in self.value_types(*result)?.unwrap_or_default() {
                names.extend(b.declared_name(t)?);
            }
            if let (Some(name), false) = (b.declared_name(function)?, names.is_empty()) {
                let types = names.join(" and ");
                return Ok(Some(format!("Only {types} is declared as the result of '{name}', so the type of this value is not known.")));
            }
        }
        Ok(None)
    }

    // Whether no type that the expression can supply is related to a required
    // one, as the declarations have it.
    pub(super) fn unrelated_supply(&self, expr: Handle, required: &[Handle]) -> Result<bool> {
        let supply = self.supply(expr)?;
        let mut open = false;
        for source in &supply.sources {
            let (t, broad) = match source {
                Source::Unknown => (None, true),
                Source::Declared(t) => (Some(*t), false),
                Source::Abstract { result, .. } => (Some(*result), true),
            };
            let types = match t {
                Some(t) if self.batch.kind(t)?.is_a(Kind::Feature) => self.value_types(t)?,
                t => t.map(|t| vec![t]),
            };
            let Some(types) = types else {
                open = true;
                continue;
            };
            match self.compare_types(&types, required)? {
                Some(Severity::Warning) => (),
                // One related type settles it, whatever the others are.
                None if !broad => return Ok(false),
                _ => open = true,
            }
        }
        if open {
            return Err(Error::Pending);
        }
        Ok(!supply.sources.is_empty())
    }

    // Refining an otherwise compatible generic return needs stronger
    // evidence than unrelated declarations. A broad return alone cannot
    // establish the result of a predicate either.
    fn computed_binding(&self, types: &[Handle], required: &[Handle]) -> Result<bool> {
        let b = self.batch;
        let mut incompatible = !types.is_empty();
        for &x in types {
            for &y in required {
                if x == y || b.specializes_type(x, y)? {
                    return Ok(true);
                }
                incompatible &= self.disjoint_values(x, y)?;
            }
        }
        if incompatible {
            Ok(false)
        } else {
            Err(Error::Pending)
        }
    }

    // KerML 7.4.6 and 9.3.2. Only the primitive scalar families have
    // these fixed interpretations. Other data types can overlap.
    fn disjoint_values(&self, x: Handle, y: Handle) -> Result<bool> {
        let b = self.batch;
        let family = |t| -> Result<Option<Handle>> {
            for name in ["Boolean", "String", "Number"] {
                if let Some(root) = b.standard_target(&["ScalarValues", name])? {
                    if b.specializes_type(t, root)? {
                        return Ok(Some(root));
                    }
                }
            }
            Ok(None)
        };
        for (a, c) in [(x, y), (y, x)] {
            if b.kind(a)?.is_a(Kind::DataType) && b.kind(c)?.is_a(Kind::Class) {
                return Ok(true);
            }
            for general in b.all_supertypes(a)? {
                for edge in b.owned_relationships(general, Kind::Disjoining) {
                    if let Some(t) = b.node(edge)?.target {
                        if b.specializes_type(c, t)? {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(matches!((family(x)?, family(y)?), (Some(a), Some(c)) if a != c))
    }

    pub(super) fn supplies(&self, expression: Handle, path: &[&str]) -> Result<bool> {
        let required = self.batch.standard_target(path)?.ok_or(Error::Pending)?;
        let supply = self.supply(expression)?;
        self.fit(&supply, required)?.holds.ok_or(Error::Pending)
    }

    // Operands precede the expression that uses them. Those that depend on
    // each other, in a recursive calculation, are found together (Tarjan).
    fn supply(&self, root: Handle) -> Result<Supply> {
        // The expressions without a value yet, and where each of them is.
        let mut open = Vec::<Combined>::new();
        let mut places = HashMap::<Handle, usize>::new();
        // The place of each expression on the way from the root, its next
        // operand and the first place that it leads back to.
        let mut path: Vec<(usize, usize, usize)> = Vec::new();
        let mut found = Some(root);
        loop {
            if let Some(h) = found.take() {
                if let Some(&place) = places.get(&h) {
                    if let Some((_, _, first)) = path.last_mut() {
                        *first = place.min(*first);
                    }
                } else if !self.values.known.borrow().contains_key(&h) {
                    match self.supply_step(h) {
                        Ok(Step::Combine(operands, rule)) => {
                            places.insert(h, open.len());
                            path.push((open.len(), 0, open.len()));
                            open.push((h, operands, rule));
                        }
                        Ok(Step::Done(value)) => self.know(h, value),
                        Err(error) => self.know(h, Supply::undecided(error)?),
                    }
                }
            }
            let Some((place, next, first)) = path.last_mut() else {
                break;
            };
            found = open[*place].1.get(*next).copied();
            *next += 1;
            if found.is_some() {
                continue;
            }
            let (place, first) = (*place, *first);
            path.pop();
            if let Some((_, _, before)) = path.last_mut() {
                *before = first.min(*before);
            }
            if first == place {
                let circle = open.split_off(place);
                for (h, ..) in &circle {
                    places.remove(h);
                }
                self.combine_together(&circle)?;
            }
        }
        let known = self.values.known.borrow();
        known.get(&root).cloned().ok_or(Error::Pending)
    }

    fn know(&self, h: Handle, value: Supply) {
        self.values.known.borrow_mut().insert(h, value);
    }

    // One expression, or all that depend on each other. These start unknown.
    // Each round takes only the values of the round before, so that the answer
    // does not depend on where the circle was entered. What an unknown operand
    // leaves is right for each of its values, so any round is a valid end.
    fn combine_together(&self, circle: &[Combined]) -> Result<()> {
        let mut values = vec![Supply::unknown(); circle.len()];
        let places: HashMap<_, _> = circle.iter().map(|(h, ..)| *h).zip(0..).collect();
        let mut users = vec![Vec::new(); circle.len()];
        for (i, (_, operands, _)) in circle.iter().enumerate() {
            for place in operands.iter().filter_map(|a| places.get(a)) {
                users[*place].push(i);
            }
        }
        let mut todo: BTreeSet<usize> = (0..circle.len()).collect();
        // Values only get narrower. Each round can rule out one more overload,
        // so a short circle can need many.
        for _ in 0..4 * circle.len() + 64 {
            let mut changed = Vec::new();
            for i in std::mem::take(&mut todo) {
                let (_, operands, rule) = &circle[i];
                let known = self.values.known.borrow();
                let value = |a| places.get(a).map_or_else(|| &known[a], |&i| &values[i]);
                let operands = operands.iter().map(|a| value(a).clone()).collect();
                drop(known);
                let value = self.combine(rule, operands).or_else(Supply::undecided)?;
                if value != values[i] {
                    changed.push((i, value));
                }
            }
            for (i, value) in changed {
                values[i] = value;
                todo.extend(&users[i]);
            }
            if todo.is_empty() {
                break;
            }
        }
        for ((h, ..), value) in circle.iter().zip(values) {
            self.know(*h, value);
        }
        Ok(())
    }

    fn supply_step(&self, h: Handle) -> Result<Step> {
        let b = self.batch;
        let kind = b.kind(h)?;
        if !b.body_complete(h) || b.completion_deferred(h) {
            return Err(Error::Pending);
        }
        let library = |name| -> Result<Step> {
            let function = b.standard_target(&["Performances", name])?;
            let result = b.effective_result(function.ok_or(Error::Pending)?)?;
            self.declared(result.ok_or(Error::Pending)?)
        };
        if let Some(name) = literal_function(kind) {
            return library(name);
        }
        Ok(match kind {
            Kind::MetadataAccessExpression => return library("MetadataAccessEvaluation"),
            Kind::NullExpression => Step::Done(Supply {
                sources: BTreeSet::new(),
                count: Bounds::exact(0),
            }),
            // The result is bound to the referent (KerML 8.4.4.9.3).
            Kind::FeatureReferenceExpression => {
                return self.declared(b.feature_referent(h)?.ok_or(Error::Pending)?)
            }
            Kind::FeatureChainExpression => {
                let target = b.feature_referent(h)?.ok_or(Error::Pending)?;
                // Only propagate products when the mounted dot function
                // supplies its chain as a result expression. A signature
                // alone does not establish a bound on the result.
                let dot = b.instantiated_type(h)?.ok_or(Error::Pending)?;
                if b.owned_relationships(dot, Kind::ResultExpressionMembership)
                    .next()
                    .is_none()
                {
                    Step::Done(Supply::one(Source::Declared(target), Bounds::UNKNOWN))
                } else {
                    Step::Combine(vec![b.first_argument(h)?], Rule::Chain(target))
                }
            }
            Kind::CollectExpression => {
                let args = b.arguments(h)?;
                let [source, mapper] = args.as_slice() else {
                    return Err(Error::Pending);
                };
                Step::Combine(vec![*source, self.body(*mapper)?], Rule::Collect)
            }
            Kind::SelectExpression => Step::Combine(vec![b.first_argument(h)?], Rule::Some),
            Kind::ConstructorExpression => {
                let t = b.instantiated_type(h)?.ok_or(Error::Pending)?;
                Step::Done(Supply::one(Source::Declared(t), Bounds::exact(1)))
            }
            Kind::IndexExpression => {
                let first = b.first_argument(h)?;
                let array = b
                    .standard_target(&["Collections", "Array"])?
                    .ok_or(Error::Pending)?;
                let sequence = b.effective_result(first)?.ok_or(Error::Pending)?;
                if b.array_argument(sequence, array)? {
                    return self.call(h, true);
                }
                Step::Combine(vec![first], Rule::Some)
            }
            Kind::OperatorExpression => match b.scalar_text(h, Field::Operator) {
                Some("if") => {
                    let arguments = b.arguments(h)?;
                    let [test, yes, no] = arguments.as_slice() else {
                        return Err(Error::Pending);
                    };
                    if let Evaluation::Values(v) = b.evaluate_immediate(*test)? {
                        if let [EvaluatedValue::Boolean(t)] = v.as_slice() {
                            let branch = self.body(if *t { *yes } else { *no })?;
                            return Ok(Step::Combine(vec![branch], Rule::Same));
                        }
                    }
                    Step::Combine(vec![self.body(*yes)?, self.body(*no)?], Rule::Either)
                }
                Some("??") => {
                    let arguments = b.arguments(h)?;
                    let [first, second] = arguments.as_slice() else {
                        return Err(Error::Pending);
                    };
                    Step::Combine(vec![*first, self.body(*second)?], Rule::Coalesce)
                }
                Some(",") => Step::Combine(b.arguments(h)?, Rule::Sequence),
                // The written type of a cast belongs to its own result.
                Some("as" | "meta") => {
                    let result = b.result_parameter(h)?.ok_or(Error::Pending)?;
                    let typing = b
                        .owned_relationships(result, Kind::FeatureTyping)
                        .next()
                        .ok_or(Error::Pending)?;
                    let t = b.node(typing)?.target.ok_or(Error::Pending)?;
                    Step::Done(Supply::one(Source::Declared(t), Bounds::UNKNOWN))
                }
                _ => return self.call(h, true),
            },
            Kind::InvocationExpression => return self.call(h, false),
            _ => return self.returned(h),
        })
    }

    fn declared(&self, feature: Handle) -> Result<Step> {
        Ok(Step::Done(Supply::one(
            Source::Declared(feature),
            self.feature_count(feature)?,
        )))
    }

    // Control functions receive an operand as the referent of a reference.
    fn body(&self, argument: Handle) -> Result<Handle> {
        let b = self.batch;
        if b.kind(argument)? != Kind::FeatureReferenceExpression {
            return Err(Error::Pending);
        }
        let body = b.feature_referent(argument)?.ok_or(Error::Pending)?;
        if b.kind(body)?.is_a(Kind::Expression) {
            Ok(body)
        } else {
            Err(Error::Pending)
        }
    }

    // A result parameter is bound to its own value or to the result
    // expression of its function (KerML 8.4.4.8.1, 8.4.4.11). That
    // expression supplies a type or a number the declaration omits.
    fn returned(&self, owner: Handle) -> Result<Step> {
        let b = self.batch;
        let result = b.effective_result(owner)?.ok_or(Error::Pending)?;
        let owned = b.owning_type(result)? == Some(owner);
        let value = b
            .owned_feature_value(result)?
            .filter(|&v| owned && !b.flag(v, Field::IsDefault) && !b.flag(v, Field::IsInitial));
        let body = value.or_else(|| {
            b.owned_relationships(owner, Kind::ResultExpressionMembership)
                .next()
        });
        let Some(body) = body else {
            return self.declared(result);
        };
        let body = b.node(body)?.target.ok_or(Error::Pending)?;
        let mut typed = false;
        for id in b.owned_relationships(result, Kind::Specialization) {
            typed |= owned && !b.is_implied(id)?;
        }
        let rule = if typed {
            Rule::Bound(result)
        } else {
            Rule::Same
        };
        Ok(Step::Combine(vec![body], rule))
    }

    fn call(&self, h: Handle, operator: bool) -> Result<Step> {
        use sysml_semantics::batch::queries::InvocationTarget;
        let b = self.batch;
        let callee = if operator {
            b.instantiated_type(h)?.ok_or(Error::Pending)?
        } else {
            match b.invocation_target(h)? {
                InvocationTarget::Function(callee) => callee,
                // A behavior returns its own performance.
                InvocationTarget::Performed(callee) => {
                    return Ok(Step::Done(Supply::one(
                        Source::Declared(callee),
                        Bounds::exact(1),
                    )))
                }
            }
        };
        if !b.kind(callee)?.is_a(Kind::Function) || !b.boolean(callee, Field::IsAbstract)? {
            return self.returned(callee);
        }
        let result = b.effective_result(callee)?.ok_or(Error::Pending)?;
        Ok(Step::Combine(
            b.arguments(h)?,
            Rule::Call {
                function: callee,
                result,
                operator,
            },
        ))
    }

    fn combine(&self, rule: &Rule, mut operands: Vec<Supply>) -> Result<Supply> {
        let count = match rule {
            Rule::Same => return Ok(operands.remove(0)),
            Rule::Bound(result) => {
                let declared = self.feature_count(*result)?;
                let count = if declared.exactly(1).is_some() {
                    declared
                } else {
                    operands[0].count
                };
                return Ok(Supply::one(Source::Declared(*result), count));
            }
            Rule::Collect => {
                let mut mapped = operands.remove(1);
                mapped.count = operands[0].count.times(mapped.count);
                return Ok(mapped);
            }
            Rule::Some => Bounds::UNKNOWN,
            Rule::Either => operands[0].count.either(operands[1].count),
            Rule::Coalesce => match operands[0].count {
                Bounds {
                    upper: Some(Natural(0)),
                    ..
                } => return Ok(operands.remove(1)),
                Bounds {
                    lower: Some(Natural(0)) | None,
                    ..
                } => operands[0].count.coalesce(operands[1].count),
                _ => return Ok(operands.remove(0)),
            },
            Rule::Sequence => operands
                .iter()
                .fold(Bounds::exact(0), |sum, s| sum.plus(s.count)),
            Rule::Chain(target) => {
                let b = self.batch;
                let mut count = operands[0].count;
                let mut links = b
                    .owned_relationships(*target, Kind::FeatureChaining)
                    .peekable();
                if links.peek().is_none() {
                    count = count.times(self.feature_count(*target)?);
                }
                for id in links {
                    let link = b.node(id)?.target.ok_or(Error::Pending)?;
                    count = count.times(self.feature_count(link)?);
                }
                return Ok(Supply::one(Source::Declared(*target), count));
            }
            Rule::Call {
                function,
                result,
                operator,
            } => return self.dispatch(*function, *result, *operator, &operands),
        };
        let sources = operands.into_iter().flat_map(|s| s.sources).collect();
        Ok(Supply { sources, count })
    }

    // The arguments select the most specialized subtypes of the function.
    fn dispatch(
        &self,
        function: Handle,
        result: Handle,
        operator: bool,
        arguments: &[Supply],
    ) -> Result<Supply> {
        let b = self.batch;
        let concrete = self.concrete(function)?;
        // Named calls can omit any parameter. arguments() has no gaps,
        // so positional matching would be unsound for such a call.
        let aligned = operator || arguments.len() == self.input_types(function)?.len();
        let mut candidates = Vec::new();
        'candidate: for &f in concrete.iter() {
            let inputs = self.input_types(f)?;
            let mut certain = aligned && inputs.len() >= arguments.len();
            if aligned {
                for (arg, types) in arguments.iter().zip(inputs.iter()) {
                    let Some(types) = types.as_ref().map_err(|e| *e)? else {
                        certain = false;
                        continue;
                    };
                    for &t in types {
                        let fit = self.fit(arg, t)?;
                        if !fit.possible {
                            continue 'candidate;
                        }
                        certain &= fit.holds == Some(true);
                    }
                }
            }
            candidates.push((f, certain));
        }
        // Only a definitely applicable specialization can displace a
        // candidate. Incomparable alternatives, and functions that specialize
        // each other, must agree on the result.
        let mut applicable = Vec::new();
        'select: for &(f, _) in &candidates {
            for &(g, certain) in &candidates {
                let specific = |f, g| Ok::<_, Error>(self.concrete(f)?.contains(&g));
                if certain && specific(f, g)? && !specific(g, f)? {
                    continue 'select;
                }
            }
            applicable.push(b.effective_result(f)?.ok_or(Error::Pending)?);
        }
        let count = self.feature_count(result)?;
        let source = Source::Abstract {
            result,
            applicable: applicable.into(),
            certain: candidates.iter().any(|&(_, certain)| certain),
            known: !concrete.is_empty(),
        };
        Ok(Supply::one(
            source,
            if count.fixed_for_one() {
                count
            } else {
                Bounds::UNKNOWN
            },
        ))
    }

    fn input_types(&self, function: Handle) -> Result<Inputs> {
        if let Some(known) = self.values.inputs.borrow().get(&function) {
            return Ok(known.clone());
        }
        let parameters = self.batch.links(function, LinkProperty::Input)?;
        let types: Inputs = parameters.iter().map(|&p| self.value_types(p)).collect();
        self.values
            .inputs
            .borrow_mut()
            .insert(function, types.clone());
        Ok(types)
    }

    // Index each concrete function under its generals once. Use the same
    // provisional inheritance edges as specializes(), including before expansion.
    fn concrete(&self, function: Handle) -> Result<&[Handle]> {
        let b = self.batch;
        let index = self
            .implementations
            .get_or_init(|| {
                let mut index = HashMap::<Handle, Vec<Handle>>::new();
                let mut seen = HashSet::new();
                let mut todo = Vec::new();
                for &slot in self.functions {
                    let f = b.handle_at(slot)?;
                    if b.boolean(f, Field::IsAbstract)? {
                        continue;
                    }
                    seen.clear();
                    todo.push(f);
                    while let Some(h) = todo.pop() {
                        if seen.insert(h) {
                            if b.kind(h)?.is_a(Kind::Function) {
                                index.entry(h).or_default().push(f);
                            }
                            todo.extend(b.inheritance_generals(h)?);
                        }
                    }
                }
                Ok(index)
            })
            .as_ref()
            .map_err(|e| *e)?;
        Ok(index.get(&function).map_or(&[], Vec::as_slice))
    }

    // A single failing alternative settles the answer. Otherwise one that
    // is unknown leaves it open.
    fn fit(&self, supply: &Supply, required: Handle) -> Result<Fit> {
        let mut holds = Some(!supply.sources.is_empty());
        let mut possible = false;
        for source in &supply.sources {
            let fit = match self.source_fit(source, required) {
                Err(open!()) => Fit {
                    holds: None,
                    possible: true,
                },
                fit => fit?,
            };
            possible |= fit.possible;
            holds = match (holds, fit.holds) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        Ok(Fit { holds, possible })
    }

    fn source_fit(&self, source: &Source, required: Handle) -> Result<Fit> {
        let t = match source {
            Source::Unknown => return Err(Error::Pending),
            Source::Declared(t) | Source::Abstract { result: t, .. } => *t,
        };
        let relation = self.related(t, required)?;
        if let Source::Abstract {
            applicable,
            certain,
            known,
            ..
        } = source
        {
            if relation == Some(false) {
                if !known || (*certain && applicable.is_empty()) {
                    return Err(Error::Pending);
                }
                let mut all = *certain;
                let mut possible = false;
                for &t in applicable.iter() {
                    let related = self.related(t, required)?;
                    all &= related == Some(true);
                    possible |= related.is_some();
                }
                // Subtypes that only may accept the arguments do not tell
                // what the value is, so their results exclude nothing.
                let settled = *certain || applicable.is_empty();
                return Ok(Fit {
                    holds: (all || (settled && !possible)).then_some(all),
                    possible,
                });
            }
        }
        Ok(Fit {
            holds: Some(relation == Some(true)),
            possible: relation.is_some(),
        })
    }

    // Completion of the model leaves library functions out that nothing
    // refers to. Their written types still tell which values they accept.
    pub(super) fn value_types(&self, feature: Handle) -> Result<Option<Vec<Handle>>> {
        let b = self.batch;
        if b.body_complete(feature) || b.completion_deferred(feature) {
            return self.final_types(feature);
        }
        let mut types = Vec::new();
        for id in b.owned_relationships(feature, Kind::Specialization) {
            let edge = b.node(id)?;
            let Some(t) = edge.target else {
                return Ok(None);
            };
            if edge.kind.is_a(Kind::FeatureTyping) {
                types.push(t);
            }
        }
        Ok((!types.is_empty()).then_some(types))
    }

    // Some(true) for a subtype of the required type, Some(false) for one of
    // its supertypes and None for an unrelated type.
    pub(super) fn related(&self, t: Handle, required: Handle) -> Result<Option<bool>> {
        let mut relations = self.values.relations.borrow_mut();
        if let Some(&known) = relations.get(&(t, required)) {
            return Ok(known);
        }
        let relation = self.type_relation(t, required)?;
        relations.insert((t, required), relation);
        Ok(relation)
    }

    fn type_relation(&self, t: Handle, required: Handle) -> Result<Option<bool>> {
        let b = self.batch;
        if b.specializes(t, required)? {
            return Ok(Some(true));
        }
        let types = if b.kind(t)?.is_a(Kind::Feature) {
            self.value_types(t)?.ok_or(Error::Pending)?
        } else {
            vec![t]
        };
        if types.is_empty() {
            return Err(Error::Pending);
        }
        for own in types {
            if b.specializes(required, own)? {
                return Ok(Some(false));
            }
        }
        // A missing general can still turn out to be the required type.
        Ok(b.specializes_type(t, required)?.then_some(true))
    }

    // A redefinition keeps an inherited [1]. Other inherited bounds can
    // still be narrowed, unless they exclude a single value.
    fn feature_count(&self, feature: Handle) -> Result<Bounds> {
        let b = self.batch;
        match b.declared_range(feature) {
            Ok(Some(range)) => return super::multiplicity::bounds(b, range),
            Ok(None) => (),
            Err(open!()) => return Ok(Bounds::UNKNOWN),
            Err(error) => return Err(error),
        }
        let mut count = Bounds::UNKNOWN;
        let inherited = match b.all_redefined_features(feature) {
            Ok(features) => features,
            Err(open!()) => return Ok(count),
            Err(e) => return Err(e),
        };
        for t in inherited.into_iter().skip(1) {
            let range = match b.declared_range(t) {
                Err(open!()) => None,
                range => range?,
            };
            if let Some(range) = range {
                let bounds = super::multiplicity::bounds(b, range)?;
                if bounds.fixed_for_one() {
                    if count.fixed_for_one() && count.exactly(1) != bounds.exactly(1) {
                        return Ok(Bounds::UNKNOWN);
                    }
                    count = bounds;
                }
            }
        }
        Ok(count)
    }
}

impl Bounds {
    pub(super) const UNKNOWN: Self = Self {
        lower: None,
        upper: None,
    };

    fn exact(n: u128) -> Self {
        Self {
            lower: Some(Natural(n)),
            upper: Some(Natural(n)),
        }
    }

    fn fixed_for_one(self) -> bool {
        self.exactly(1) == Some(true)
            || matches!(self.lower, Some(Infinity | Natural(2..)))
            || matches!(self.upper, Some(Natural(0)))
    }

    fn zip(
        self,
        other: Self,
        f: impl Fn(UnlimitedNatural, UnlimitedNatural) -> UnlimitedNatural,
    ) -> Self {
        Self {
            lower: self.lower.zip(other.lower).map(|(a, b)| f(a, b)),
            upper: self.upper.zip(other.upper).map(|(a, b)| f(a, b)),
        }
    }

    fn plus(self, other: Self) -> Self {
        self.zip(other, |a, b| match (a, b) {
            (Natural(a), Natural(b)) => Natural(a.saturating_add(b)),
            _ => Infinity,
        })
    }

    fn times(self, other: Self) -> Self {
        self.zip(other, |a, b| match (a, b) {
            (Natural(0), _) | (_, Natural(0)) => Natural(0),
            (Natural(a), Natural(b)) => Natural(a.saturating_mul(b)),
            _ => Infinity,
        })
    }

    fn either(self, other: Self) -> Self {
        Self {
            lower: self.lower.zip(other.lower).map(|(a, b)| least(a, b)),
            upper: self.upper.zip(other.upper).map(|(a, b)| greatest(a, b)),
        }
    }

    // The second operand replaces an empty first operand.
    fn coalesce(self, second: Self) -> Self {
        let lower = match self.lower {
            Some(Natural(0)) => second.lower.map(|n| least(n, Natural(1))),
            lower => lower,
        };
        let upper = match (self.lower, self.upper) {
            (Some(Natural(0)), Some(n)) => second.upper.map(|m| greatest(n, m)),
            (Some(_), upper) => upper,
            _ => None,
        };
        Self { lower, upper }
    }
}

fn least(a: UnlimitedNatural, b: UnlimitedNatural) -> UnlimitedNatural {
    match (a, b) {
        (Natural(a), Natural(b)) => Natural(a.min(b)),
        (Infinity, n) | (n, Infinity) => n,
    }
}

fn greatest(a: UnlimitedNatural, b: UnlimitedNatural) -> UnlimitedNatural {
    match (a, b) {
        (Natural(a), Natural(b)) => Natural(a.max(b)),
        _ => Infinity,
    }
}
