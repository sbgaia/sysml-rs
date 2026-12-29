//! Resolve declarations through the binder and follow their values on the same
//! work stack as the enclosing expression. Nothing here survives a query.
use super::calculations::{Binding, Bodies};
use super::chains::{Context, Path};
use super::TransientFeature;
use super::{Answer, Batch, Budget, Error, Handle, Kind, Literal, Result, Sequence, Step, Stop};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

type Key = (Handle, Rc<[Handle]>, usize);

pub(super) fn arguments(
    inputs: Vec<Handle>,
    values: &mut Vec<Option<Sequence>>,
) -> Answer<Vec<(Handle, Sequence)>> {
    let offset = values
        .len()
        .checked_sub(inputs.len())
        .ok_or(Stop::Unsupported)?;
    inputs
        .into_iter()
        .zip(values.drain(offset..))
        .map(|(input, v)| Ok((input, v.ok_or(Stop::NotEvaluable)?)))
        .collect()
}

// Retain the receiver so its address cannot be recycled during this query.
#[derive(PartialEq)]
struct Instance(Arc<TransientFeature>);

impl Eq for Instance {}

impl std::hash::Hash for Instance {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(Arc::as_ptr(&self.0), state);
    }
}

enum Read {
    Active(Option<Instance>),
    Checked,
    Done(Sequence),
}

struct Scope {
    call: Handle,
    arguments: Vec<(Handle, Binding)>,
    mapped: Option<Literal>,
    caller: HashMap<Key, Read>,
}

pub(super) struct Reads {
    // The last tail read provides its own identity when its expression has no answer.
    pub(super) tail: Option<Handle>,
    // Operator calls require all arguments to be model-level evaluable.
    invocation: bool,
    pub(super) calculation: bool,
    scopes: Vec<Scope>,
    state: HashMap<Key, Read>,
    instances: HashMap<(Instance, Handle), Literal>,
    pub(super) context: Context,
    pub(super) bodies: Bodies,
}

impl Batch {
    /// Whether the name in this reference is not known, or can have another
    /// meaning through an unresolved general.
    pub(super) fn unresolved_reference(&self, reference: Handle) -> Result<bool> {
        let Some(member) = self.reference_member(reference)? else {
            return Ok(false);
        };
        Ok(
            self.session.store.get(member)?.target.is_none()
                || self.passes_unresolved(reference)?,
        )
    }

    fn needs_context(&self, feature: Handle) -> Result<bool> {
        if let Some(member) = self.parent(feature)? {
            if self.kind(member)?.is_a(Kind::FeatureMembership) {
                if let Some(owner) = self.parent(member)? {
                    let kind = self.kind(owner)?;
                    if kind.is_a(Kind::Metaclass) || kind.is_a(Kind::MetadataFeature) {
                        return Ok(false);
                    }
                    if kind.is_a(Kind::Type) {
                        return Ok(true);
                    }
                }
            }
        }
        for &id in self.children(feature)? {
            if self.kind(id)? == Kind::TypeFeaturing {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Budget {
    // A wide integer can be shared internally. Bindings still have to
    // materialize every occurrence in the result.
    pub(super) fn copy_value(&mut self, value: &Literal) -> Answer<()> {
        match value {
            Literal::String(s) => self.spend(s.len()),
            Literal::BigInteger(n) => self.spend(n.bits() as usize),
            _ => Ok(()),
        }
    }

    pub(super) fn copy_values(&mut self, values: &Sequence) -> Answer<Sequence> {
        self.spend(values.len())?;
        for value in values {
            self.copy_value(value)?;
        }
        Ok(values.clone())
    }
}

impl Reads {
    pub(super) fn new(
        batch: &Batch,
        root: Handle,
        execution: &super::Execution<'_>,
    ) -> Result<Self> {
        Ok(Self {
            tail: None,
            calculation: matches!(execution, super::Execution::Calculation),
            invocation: !matches!(execution, super::Execution::Calculation)
                && batch.kind(root)?.is_a(Kind::InvocationExpression),
            state: HashMap::new(),
            instances: HashMap::new(),
            context: Context::default(),
            bodies: Bodies::default(),
            scopes: Vec::new(),
        })
    }

    pub(super) fn invocation(&self) -> bool {
        self.invocation && self.scopes.is_empty() && self.context.links.is_empty()
    }

    // A cached read can depend on the argument. Each application has a fresh
    // cache, while references to outer parameters use their original handles.
    pub(super) fn enter(
        &mut self,
        call: Handle,
        body: Handle,
        input: Option<Handle>,
        locals: &[(Handle, Handle)],
        argument: Literal,
        budget: &mut Budget,
    ) -> Answer<()> {
        budget.spend(self.scopes.len())?;
        if self.scopes.iter().any(|scope| scope.call == call) {
            return Err(Stop::Unbounded);
        }
        budget.copy_value(&argument)?;
        let invocation = super::TransientFeature::Invocation {
            body,
            argument: argument.clone(),
        };
        self.context
            .enter(Literal::Transient(invocation.into()), budget)?;
        budget.spend(locals.len())?;
        let mut arguments = Vec::with_capacity(locals.len() + 1);
        if let Some(input) = input {
            budget.copy_value(&argument)?;
            arguments.push((input, Binding::Value(vec![argument.clone()])));
        }
        arguments.extend(locals.iter().map(|&(h, expr)| (h, Binding::Deferred(expr))));
        self.scopes.push(Scope {
            call,
            arguments,
            mapped: Some(argument),
            caller: std::mem::take(&mut self.state),
        });
        Ok(())
    }

    pub(super) fn leave(&mut self) -> Answer<Literal> {
        let scope = self.scopes.pop().ok_or(Stop::Unsupported)?;
        self.context.leave()?;
        self.state = scope.caller;
        scope.mapped.ok_or(Stop::Unsupported)
    }

    pub(super) fn enter_call(
        &mut self,
        call: Handle,
        inputs: Vec<Handle>,
        defaults: Vec<(Handle, Handle)>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let arguments = arguments(inputs, values)?
            .into_iter()
            .map(|(h, v)| (h, Binding::Value(v)))
            .chain(defaults.into_iter().map(|(h, e)| (h, Binding::Deferred(e))))
            .collect();
        budget.spend(self.scopes.len())?;
        if self.scopes.iter().any(|s| s.call == call) {
            return Err(Stop::Unsupported);
        }
        self.scopes.push(Scope {
            call,
            arguments,
            mapped: None,
            caller: std::mem::take(&mut self.state),
        });
        Ok(())
    }

    // A reference to an expression passes the declaration. An invocation
    // of an expression parameter applies it using the current arguments.
    pub(super) fn supplied_expression(
        &self,
        batch: &Batch,
        feature: Handle,
        budget: &mut Budget,
    ) -> Answer<Option<Handle>> {
        for scope in self.scopes.iter().rev() {
            budget.spend(1)?;
            if let Some((_, binding)) = batch.frame_binding(&scope.arguments, feature, budget)? {
                let values = match binding {
                    Binding::Value(values) => values,
                    Binding::Deferred(expr) => return Ok(Some(*expr)),
                };
                let [Literal::Element(expression)] = values.as_slice() else {
                    return Err(Stop::Unsupported);
                };
                return Ok(Some(*expression));
            }
        }
        Ok(None)
    }

    pub(super) fn leave_call(&mut self) -> Answer<()> {
        let scope = self.scopes.pop().ok_or(Stop::Unsupported)?;
        self.state = scope.caller;
        Ok(())
    }

    pub(super) fn follow(
        &mut self,
        batch: &Batch,
        reference: Handle,
        check: bool,
        work: &mut Vec<Step<'_>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let Some(feature) = batch.feature_referent(reference)? else {
            if !check {
                let value = if batch.implicit_self_operand(reference)?
                    && batch
                        .standard_target(&["Base", "Anything", "self"])?
                        .is_some()
                {
                    Some(self.context.receiver(batch, budget)?)
                } else {
                    None
                };
                work.push(Step::Values(value.map(|v| vec![v])));
            }
            return Ok(());
        };
        // A named expression is also a feature. Reading its declaration
        // does not execute its body. Only a lazy operand owns its expression.
        let kind = batch.kind(feature)?;
        if kind.is_a(Kind::Expression)
            && kind != Kind::Expression
            && batch.structural_owner(feature) == Some(reference)
        {
            work.push(if check {
                Step::Check(feature)
            } else {
                Step::Visit(feature)
            });
            return Ok(());
        }
        self.read_feature(batch, feature, check, work, budget)
    }

    // A selected metadata role can inherit a value even if the redefining
    // feature has no valuation of its own.
    fn valuation(&self, batch: &Batch, feature: Handle, check: bool) -> Result<Option<Handle>> {
        match batch.first_target(feature, Kind::FeatureValue) {
            Ok(expr) => return Ok(Some(expr)),
            Err(Error::Pending) if check => return Ok(None),
            Err(Error::Pending) => (),
            Err(e) => return Err(e),
        }
        for &receiver in self.context.links.iter().chain(self.context.target.iter()) {
            if batch.kind(receiver)?.is_a(Kind::MetadataFeature) {
                if let Some(value) = batch.metadata_value(receiver, feature)? {
                    return Ok(Some(value));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn read_feature(
        &mut self,
        batch: &Batch,
        feature: Handle,
        check: bool,
        work: &mut Vec<Step<'_>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        if (check || self.context.has_receiver()) && batch.conforms_to_self(feature)? {
            if !check {
                work.push(Step::Values(Some(vec![self
                    .context
                    .receiver(batch, budget)?])));
            }
            return Ok(());
        }
        let selected = self.context.select(batch, feature, budget)?;
        let feature = selected.unwrap_or(feature);
        if let Some(values) = self.context.supplied(feature, budget)? {
            work.push(Step::Values(Some(budget.copy_values(values)?)));
            return Ok(());
        }
        let mut feature = feature;
        let mut default = None;
        let mut inner = 0;
        for (depth, scope) in self.scopes.iter().enumerate().rev() {
            budget.spend(1)?;
            let found = if self.calculation {
                batch.frame_binding(&scope.arguments, feature, budget)?
            } else {
                scope
                    .arguments
                    .iter()
                    .find(|(h, _)| *h == feature)
                    .map(|(h, value)| (*h, value))
            };
            match found {
                Some((_, Binding::Value(arg))) => {
                    work.push(Step::Values(Some(budget.copy_values(arg)?)));
                    return Ok(());
                }
                Some((input, Binding::Deferred(expr))) => {
                    feature = input;
                    default = Some(*expr);
                    inner = depth + 1;
                    break;
                }
                None => {}
            }
        }
        // Test the parameter that holds the value, not the redefined one
        // named by an inherited body.
        let key = self.context.key(feature);
        if self.scopes[inner..]
            .iter()
            .any(|scope| matches!(scope.caller.get(&key), Some(Read::Active(_))))
        {
            return Err(Stop::Unbounded);
        }
        match self.state.get(&key) {
            Some(Read::Active(_)) => {
                return Err(if self.invocation() {
                    Stop::NotEvaluable
                } else {
                    Stop::Unbounded
                });
            }
            Some(_) if check => return Ok(()),
            Some(Read::Done(_)) => {
                work.push(Step::Recall(feature));
                return Ok(());
            }
            None | Some(Read::Checked) => {}
        }
        // An invocation needs eligible arguments. A standalone reference
        // reads the declaration in the absence of an overriding context.
        // What the target itself declares for the referent has its context.
        if self.invocation() && selected.is_none() && batch.needs_context(feature)? {
            return Err(Stop::NotEvaluable);
        }
        let links = batch.chain_links(feature)?;
        if let Some((&first, tail)) = links.split_first() {
            if check {
                return Ok(());
            }
            self.state.insert(key, Read::Active(None));
            work.push(Step::Remember(feature, false));
            if !tail.is_empty() {
                work.push(Step::Chain(Path::new(tail)));
            }
            work.push(Step::Read(first));
            return Ok(());
        }
        let value = match default {
            Some(expr) => Some(expr),
            None => self.valuation(batch, feature, check)?,
        };
        let expr = match value {
            Some(expr) => expr,
            None if check => return Ok(()),
            None => {
                let value = if batch.name(feature)? == "pi"
                    && batch.standard_target(&["TrigFunctions", "pi"])? == Some(feature)
                {
                    super::ratios::pi()
                } else {
                    Literal::Element(feature)
                };
                work.push(Step::Values(Some(vec![value])));
                return Ok(());
            }
        };
        // A visit has its own context key, but a fixed binding belongs
        // to the constructed receiver even across calls.
        let mut binding = None;
        if self.calculation
            && !check
            && key.2 != 0
            && batch.kind(expr)? == Kind::ConstructorExpression
        {
            if let Some(parent) = self.bound_receiver(batch, feature, expr)? {
                let slot = (parent, feature);
                if let Some(value) = self.instances.get(&slot) {
                    budget.spend(1)?;
                    work.push(Step::Values(Some(vec![value.clone()])));
                    return Ok(());
                }
                binding = Some(slot.0);
            }
        }
        self.state.insert(key, Read::Active(binding));
        // A tail read is still active until the query ends. No later caller
        // can reuse its value, so avoid copying it once per link in an alias chain.
        if work.is_empty() && !check {
            self.tail = Some(feature);
        } else {
            work.push(Step::Remember(feature, check));
        }
        work.push(if check {
            Step::Check(expr)
        } else {
            Step::Visit(expr)
        });
        Ok(())
    }

    fn bound_receiver(
        &self,
        batch: &Batch,
        feature: Handle,
        expr: Handle,
    ) -> Result<Option<Instance>> {
        let Some(parent) = self.context.constructed_receiver() else {
            return Ok(None);
        };
        let TransientFeature::Constructed { result, .. } = parent.as_ref() else {
            return Ok(None);
        };
        let (Some(owner), Some(child), Some(call)) = (
            batch.structural_owner(feature),
            batch.instantiated_type(expr)?,
            batch.constructor_of(*result)?,
        ) else {
            return Ok(None);
        };
        let (Some(value), Some(class)) = (
            batch.owned_feature_value(feature)?,
            batch.instantiated_type(call)?,
        ) else {
            return Ok(None);
        };
        if !batch.kind(owner)?.is_a(Kind::Class)
            || !batch.kind(child)?.is_a(Kind::Class)
            || batch.flag(value, super::Field::IsInitial)
            || batch.flag(feature, super::Field::IsVariable)
            || (class != owner && batch.specializes_type(class, owner) != Ok(true))
        {
            return Ok(None);
        }
        Ok(Some(Instance(Arc::clone(parent))))
    }

    pub(super) fn remember(
        &mut self,
        feature: Handle,
        check: bool,
        result: Option<&mut Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let key = self.context.key(feature);
        let read = if check {
            Read::Checked
        } else {
            let values = result
                .ok_or(Stop::Unsupported)?
                .get_or_insert_with(|| vec![Literal::Element(feature)]);
            // A constructed value belongs to this feature in this scope.
            // A transient receiver chain also retains the unnormalized path.
            if values.iter().any(|value| {
                matches!(value, Literal::Transient(t)
                    if !matches!(t.as_ref(), super::TransientFeature::Constructed { .. }))
            }) {
                self.state.remove(&key);
                return Ok(());
            }
            if let [value @ Literal::Transient(_)] = values.as_slice() {
                if let Some(Read::Active(Some(parent))) = self.state.remove(&key) {
                    self.instances.insert((parent, feature), value.clone());
                }
            }
            Read::Done(budget.copy_values(values)?)
        };
        self.state.insert(key, read);
        Ok(())
    }

    // An undecided value is not kept, and a later read finds it again.
    pub(super) fn forget(&mut self, feature: Handle) {
        self.state.remove(&self.context.key(feature));
    }

    pub(super) fn recall(&self, feature: Handle, budget: &mut Budget) -> Answer<Sequence> {
        let Some(Read::Done(values)) = self.state.get(&self.context.key(feature)) else {
            return Err(Stop::Unsupported);
        };
        budget.copy_values(values)
    }
}
