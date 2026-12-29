//! Execute explicit user function bodies without changing model-level eligibility.
use super::references::Reads;
use super::{Answer, Batch, Budget, Error, Field, Handle, Kind, Result, Sequence, Step, Stop};
use std::collections::{HashMap, HashSet};

pub(super) enum Argument {
    Supplied(Handle),
    Default(Handle),
    Empty,
}

pub(super) enum Binding {
    Value(Sequence),
    Deferred(Handle),
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    Expression(Handle),
    Feature(Handle),
}

impl Source {
    pub(super) fn step(self) -> Step<'static> {
        match self {
            Self::Expression(h) => Step::Visit(h),
            Self::Feature(h) => Step::Read(h),
        }
    }
}

#[derive(Clone)]
pub(super) struct Body {
    pub(super) inputs: Vec<Handle>,
    pub(super) result: Source,
    pub(super) locals: Vec<(Handle, Handle)>,
}

/// Selected bodies of one query. A function called for every item of a
/// sequence walks its generals once.
#[derive(Default)]
pub(super) struct Bodies(HashMap<Handle, Body>);

impl Bodies {
    pub(super) fn get(&mut self, batch: &Batch, function: Handle) -> Answer<Body> {
        if let Some(body) = self.0.get(&function) {
            return Ok(body.clone());
        }
        let body = batch.calculation_body(function)?;
        self.0.insert(function, body.clone());
        Ok(body)
    }
}

// Declared and inherited roles after applying redefinitions.
#[derive(Default)]
pub(super) struct Interface {
    pub(super) inputs: Vec<Handle>,
    pub(super) output: Option<Handle>,
    pub(super) expression: Option<Handle>,
    locals: Vec<Handle>,
    connectors: Vec<Handle>,
}

/// What the caller of a calculation knows about the collections of the model.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Members {
    /// `part parts[*]` can have more members than the model lists.
    #[default]
    MayBeMissing,
    /// The model lists every member of every collection.
    AllListed,
}

impl Batch {
    pub(super) fn any_role(
        &self,
        feature: Handle,
        mut matches: impl FnMut(Handle) -> Answer<bool>,
    ) -> Answer<bool> {
        let mut todo = vec![feature];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if matches(h)? {
                return Ok(true);
            }
            if seen.insert(h) {
                todo.extend(self.resolved_generals(h).map_err(binding_error)?);
            }
        }
        Ok(false)
    }

    /// The kind of the relationship that has this element as member or value.
    pub(super) fn member_kind(&self, h: Handle) -> Result<Option<Kind>> {
        let edge = self.owning_relationship(h);
        edge.map(|edge| self.kind(edge)).transpose()
    }

    /// What a relationship names.
    pub(super) fn target_of(&self, edge: Handle) -> Answer<Handle> {
        let target = self.session.store.get(edge)?.target;
        target.ok_or(Stop::Unresolved(edge))
    }

    /// The expression of a feature value.
    pub(super) fn value_of(&self, edge: Handle) -> Answer<Handle> {
        let value = self.session.store.get(edge)?.target;
        value.ok_or(Stop::Unsupported)
    }

    pub(super) fn calculation_role(&self, feature: Handle, role: Handle) -> Answer<bool> {
        self.any_role(feature, |h| Ok(h == role))
    }

    // KerML 7.4.11. A non-default value asserts an equality. A more
    // specific default cannot remove it, nor can a supplied argument.
    pub(super) fn other_fixed_value(
        &self,
        feature: Handle,
        selected: Option<Handle>,
    ) -> Answer<bool> {
        self.any_role(feature, |h| {
            let edge = self.owned_feature_value(h).map_err(binding_error)?;
            Ok(edge != selected && edge.is_some_and(|e| !self.flag(e, Field::IsDefault)))
        })
    }

    // An inherited body or default can refer to an earlier declaration
    // of this frame's parameter. Two overrides cannot both supply it.
    pub(super) fn frame_binding<'a>(
        &self,
        frame: &'a [(Handle, Binding)],
        role: Handle,
        budget: &mut Budget,
    ) -> Answer<Option<(Handle, &'a Binding)>> {
        budget.spend(frame.len())?;
        // A declared input is in the frame only if nothing redefines it.
        if let Some((input, value)) = frame.iter().find(|(input, _)| *input == role) {
            return Ok(Some((*input, value)));
        }
        let mut found = None;
        for (input, value) in frame {
            if self.calculation_role(*input, role)? && found.replace((*input, value)).is_some() {
                return Err(Stop::Unsupported);
            }
        }
        Ok(found)
    }

    // A constructor evaluates its arguments in the caller, before its
    // result becomes a receiver. Omitted defaults retain the new receiver.
    pub(super) fn schedule_constructor(
        &self,
        call: Handle,
        work: &mut Vec<Step<'_>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let (result, arguments) = self.constructor_fields(call, budget)?;
        let (fields, expressions): (Vec<_>, Vec<_>) = arguments.into_iter().unzip();
        work.push(Step::Construct(result, fields));
        work.extend(expressions.into_iter().rev().map(Step::Visit));
        Ok(())
    }

    /// The result feature with the expression supplied for each of its fields.
    pub(super) fn constructor_fields(
        &self,
        call: Handle,
        budget: &mut Budget,
    ) -> Answer<(Handle, Vec<(Handle, Handle)>)> {
        let ty = self
            .instantiated_type(call)?
            .ok_or(Stop::Unresolved(call))?;
        let slots = self.public_features(ty)?;
        budget.spend(slots.len())?;
        let mut available: std::collections::HashSet<_> = slots.iter().copied().collect();
        let result = self.result_parameter(call)?.ok_or(Stop::NotEvaluable)?;
        let mut fields = Vec::new();
        for (index, m) in self
            .owned_relationships(result, Kind::FeatureMembership)
            .enumerate()
        {
            budget.spend(1)?;
            let field = self.target_of(m)?;
            if let Some(value) = self.owned_feature_value(field)? {
                let expr = self.target_of(value)?;
                let mut redefinitions = self.owned_relationships(field, Kind::Redefinition);
                let slot = if let Some(edge) = redefinitions.next() {
                    let target = self.target_of(edge)?;
                    if redefinitions.next().is_some() {
                        return Err(Stop::NotEvaluable);
                    }
                    target
                } else {
                    *slots.get(index).ok_or(Stop::NotEvaluable)?
                };
                // A fixed value of the feature excludes any argument.
                if !available.remove(&slot) || self.other_fixed_value(slot, None)? {
                    return Err(Stop::NotEvaluable);
                }
                fields.push((field, expr));
            }
        }
        Ok((result, fields))
    }

    pub(super) fn schedule_calculation<'a>(
        &'a self,
        call: Handle,
        reads: &mut Reads,
        work: &mut Vec<Step<'a>>,
        budget: &mut Budget,
    ) -> Answer<bool> {
        let Some(target) = self.instantiated_type(call)? else {
            if let Some(designation) = self.designation(call)? {
                if self.session.store.get(designation)?.target.is_none() {
                    return Err(Stop::Unresolved(call));
                }
            }
            return Err(Stop::NotEvaluable);
        };
        let Some((function, signature)) =
            self.calculation_target(target, budget, |h, budget| {
                reads.supplied_expression(self, h, budget)
            })?
        else {
            return Ok(false);
        };
        let name = self.name(function)?;
        if name == "size" && self.standard_target(&["SequenceFunctions", "size"])? == Some(function)
        {
            // The library recurrence reaches size(seq) again through
            // tail(seq) and the default end index of subsequence.
            let args = self.supplied_operands(call, signature)?;
            let &[source] = args.as_slice() else {
                return Err(Stop::NotEvaluable);
            };
            work.extend([Step::Size, source.map_or(Step::Empty, Step::Visit)]);
            return Ok(true);
        }
        if matches!(name, "min" | "max") && self.arithmetic_function(function)? {
            let args = self.supplied_operands(call, signature)?;
            Self::schedule_operands(call, name, &args, work, false)?;
            return Ok(true);
        }
        let Body {
            inputs,
            result,
            locals,
        } = reads.bodies.get(self, function)?;
        let signature = self.expression_signature(function, signature)?;
        let arguments = self.calculation_arguments(call, signature.as_ref(), inputs, budget)?;
        // A default is lazy and runs in the callee. Its declaration can be
        // inherited from a different feature than the formal read by the body.
        let mut inputs = Vec::new();
        let mut defaults = locals;
        for &(input, ref arg) in &arguments {
            match arg {
                Argument::Default(expr) => defaults.push((input, *expr)),
                _ => inputs.push(input),
            }
        }
        work.push(Step::Leave);
        work.push(result.step());
        work.push(Step::Enter(call, inputs, defaults));
        work.extend(
            arguments
                .into_iter()
                .rev()
                .filter_map(|(_, arg)| match arg {
                    Argument::Supplied(value) => Some(Step::Visit(value)),
                    Argument::Default(_) => None,
                    Argument::Empty => Some(Step::Empty),
                }),
        );
        Ok(true)
    }

    // The ordered, masked interface that default binding completion uses.
    // A shared membership contributes once even through multiple paths.
    // A pure function has no steps, equations or fixed inputs that a call
    // would have to take into account.
    pub(super) fn calculation_interface(&self, function: Handle, pure: bool) -> Answer<Interface> {
        let mut found = Interface::default();
        // A missing general can override any inherited declaration, and
        // conjugation reverses the inherited directions.
        let mut supertypes = HashSet::new();
        let mut active = HashSet::new();
        let mut masked = HashSet::new();
        let mut todo = vec![(function, false)];
        while let Some((h, leaving)) = todo.pop() {
            if leaving {
                active.remove(&h);
                supertypes.insert(h);
                continue;
            }
            if supertypes.contains(&h) {
                continue;
            }
            if !active.insert(h)
                || !self.inheritance_inputs_ready(h)?
                || self
                    .owned_relationships(h, Kind::Conjugation)
                    .next()
                    .is_some()
            {
                return Err(Stop::Unsupported);
            }
            // Until expansion, lookup can lack positional masks on steps.
            // Use the same parameter pairs as completion and default lookup.
            if !self.installed(h) && self.kind(h)?.is_a(Kind::Step) {
                let mut pairs = Vec::new();
                let (deferred, positions) = (&mut Default::default(), &mut Default::default());
                self.expression_parameters(h, None, &mut pairs, deferred, positions)
                    .map_err(binding_error)?;
                masked.extend(pairs.into_iter().map(|(_, general)| general));
            }
            todo.push((h, true));
            let mut generals = Vec::new();
            self.explicit_generals(h, &mut generals)?;
            todo.extend(generals.into_iter().map(|g| (g, false)));
        }
        let inherited = self
            .inherited_memberships(
                function,
                crate::batch::MembershipExclusions {
                    exclude_implied: true,
                    ..Default::default()
                },
            )
            .map_err(binding_error)?;
        for &id in self.children(function)?.iter().chain(&inherited) {
            let member = self.session.store.get(id)?;
            if !member.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            // Type::featureMembership excludes a membership that a
            // supertype merely imports.
            let owner = member.parent.ok_or(Stop::Unsupported)?;
            if !supertypes.contains(&owner) {
                continue;
            }
            let feature = member.target.ok_or(Stop::NotEvaluable)?;
            if masked.contains(&feature) {
                continue;
            }
            if self.kind(feature)?.is_a(Kind::BindingConnector) {
                if !self.is_implied(feature)? {
                    found.connectors.push(feature);
                }
                continue;
            }

            match member.kind {
                // KerML 8.3.4.7.3–4 derives the first return for inspection,
                // but dispatch requires unique return and result memberships.
                // An implicit library return can be absent from this view.
                Kind::ReturnParameterMembership => {
                    if found.output.replace(feature).is_some()
                        || matches!(
                            self.scalar_text(feature, Field::Direction),
                            Some("in" | "inout")
                        )
                    {
                        return Err(Stop::Unsupported);
                    }
                }
                Kind::ResultExpressionMembership => {
                    if found.expression.replace(feature).is_some() {
                        return Err(Stop::Unsupported);
                    }
                }
                _ if matches!(
                    self.scalar_text(feature, Field::Direction),
                    Some("in" | "inout")
                ) =>
                {
                    if pure && self.other_fixed_value(feature, None)? {
                        return Err(Stop::NotEvaluable);
                    }
                    // The first position belongs to the subject, also to an
                    // inherited one (SysML 8.4.17.1).
                    if member.kind.is_a(Kind::SubjectMembership) {
                        found.inputs.insert(0, feature);
                    } else {
                        found.inputs.push(feature);
                    }
                }
                _ => {
                    let kind = self.kind(feature)?;
                    // A standalone step may have side effects. Other connectors
                    // can constrain a result without providing a value for it.
                    if pure
                        && (kind.is_a(Kind::Step) && !kind.is_a(Kind::Expression)
                            || kind.is_a(Kind::Connector))
                    {
                        return Err(Stop::Unsupported);
                    }
                    found.locals.push(feature);
                }
            }
        }
        Ok(found)
    }

    fn calculation_body(&self, function: Handle) -> Answer<Body> {
        let Interface {
            inputs,
            output,
            mut expression,
            locals,
            connectors,
        } = self.calculation_interface(function, true)?;
        if let Some(parameter) = output {
            if let Some(value) = self.calculation_value(parameter)? {
                if expression.replace(value).is_some() {
                    return Err(Stop::Unsupported);
                }
            }
        }
        // An inherited body can name the original declaration of a local.
        // Install its effective value lazily, just like an omitted argument.
        let mut bindings = Vec::new();
        for &local in &locals {
            if self.kind(local)?.is_a(Kind::Expression) {
                continue;
            }
            if let Some(value) = self.calculation_value(local)? {
                bindings.push((local, value));
            }
        }
        let result = if connectors.is_empty() {
            Source::Expression(expression.ok_or(Stop::Unsupported)?)
        } else {
            if expression.is_some() {
                return Err(Stop::Unsupported);
            }
            self.connected_result(
                output.ok_or(Stop::Unsupported)?,
                &inputs,
                &locals,
                &bindings,
                connectors,
            )?
        };
        Ok(Body {
            inputs,
            result,
            locals: bindings,
        })
    }

    // KerML 7.4.8.2 allows an explicit binding in either direction.
    // Follow only a single path from the return. Other equations would
    // require proving consistency, even when one end has a known value.
    fn connected_result(
        &self,
        output: Handle,
        inputs: &[Handle],
        locals: &[Handle],
        bindings: &[(Handle, Handle)],
        connectors: Vec<Handle>,
    ) -> Answer<Source> {
        let resolve = |end| -> Answer<Handle> {
            let mut found = None;
            for &feature in inputs.iter().chain(locals).chain([&output]) {
                if self.calculation_role(feature, end)? && found.replace(feature).is_some() {
                    return Err(Stop::Unsupported);
                }
            }
            found.ok_or(Stop::Unsupported)
        };
        let mut edges = HashMap::<_, Vec<_>>::new();
        for connector in connectors {
            let ends = self
                .links(connector, crate::batch::LinkProperty::RelatedFeature)
                .map_err(binding_error)?;
            let &[a, b] = ends.as_slice() else {
                return Err(Stop::Unsupported);
            };
            let (a, b) = (resolve(a)?, resolve(b)?);
            edges.entry(a).or_default().push(b);
            edges.entry(b).or_default().push(a);
        }
        let mut role = output;
        let mut previous = None;
        while let Some(mut neighbors) = edges.remove(&role) {
            neighbors.retain(|&h| Some(h) != previous);
            if inputs.contains(&role) || bindings.iter().any(|&(h, _)| h == role) {
                return if neighbors.is_empty() && edges.is_empty() {
                    Ok(Source::Feature(role))
                } else {
                    Err(Stop::Unsupported)
                };
            }
            let [next] = neighbors.as_slice() else {
                return Err(Stop::Unsupported);
            };
            previous = Some(role);
            role = *next;
        }
        Err(Stop::Unsupported)
    }

    pub(super) fn expression_signature(
        &self,
        function: Handle,
        signature: Handle,
    ) -> Answer<Option<Interface>> {
        (signature != function)
            .then(|| self.calculation_interface(signature, true))
            .transpose()
    }

    pub(super) fn calculation_arguments(
        &self,
        call: Handle,
        signature: Option<&Interface>,
        inputs: Vec<Handle>,
        budget: &mut Budget,
    ) -> Answer<Vec<(Handle, Argument)>> {
        // An edited invocation must still have one result. Completion
        // may supply its binding, but cannot repair a stale authored one.
        let result = self.result_parameter(call)?.ok_or(Stop::Unsupported)?;
        if self
            .owned_feature_value(result)
            .map_err(binding_error)?
            .is_some()
        {
            return Err(Stop::Unsupported);
        }
        let mut bound = false;
        for connector in
            self.owned_members_of_kind(call, Kind::OwningMembership, Kind::BindingConnector)
        {
            if self.is_implied(connector)? {
                continue;
            }
            let ends = self
                .links(connector, crate::batch::LinkProperty::RelatedFeature)
                .map_err(binding_error)?;
            if bound || ends.len() != 2 || !ends.contains(&call) || !ends.contains(&result) {
                return Err(Stop::Unsupported);
            }
            bound = true;
        }
        // Named arguments refer to the declared signature. Bind them in
        // parameter order to the expression supplied by the caller.
        let mut implementation = None;
        let slots = if let Some(signature) = signature {
            if signature.inputs.len() != inputs.len() {
                return Err(Stop::Unsupported);
            }
            implementation = Some(inputs);
            signature.inputs.clone()
        } else {
            inputs
        };
        let args = self
            .assign_operands(call, slots, true)
            .map_err(binding_error)?
            .ok_or(Stop::NotEvaluable)?;
        if args.inputs.len() != args.values.len() {
            return Err(Stop::NotEvaluable);
        }
        budget.spend(args.values.len())?;
        let mut arguments = Vec::with_capacity(args.inputs.len());
        for (input, value) in implementation
            .unwrap_or(args.inputs)
            .into_iter()
            .zip(args.values)
        {
            let argument = match value {
                Some(expr) => Argument::Supplied(expr),
                None => self.omitted_argument(input)?,
            };
            arguments.push((input, argument));
        }
        Ok(arguments)
    }

    pub(super) fn arithmetic_function(&self, function: Handle) -> crate::Result<bool> {
        let name = self.name(function)?;
        if !matches!(
            name,
            "+" | "-" | "*" | "/" | "%" | "^" | "**" | "min" | "max"
        ) || !self.in_language_library(function)?
        {
            return Ok(false);
        }
        self.specializes_standard(function, &["DataFunctions", name])
    }

    // A named sequence operand can wrap the expression in another
    // expression typed by it. A default or forwarded argument instead
    // refers to the declaration through a feature reference.
    pub(super) fn expression_body(
        &self,
        mut body: Handle,
        budget: &mut Budget,
        mut binding: impl FnMut(Handle, &mut Budget) -> Answer<Option<Handle>>,
    ) -> Answer<(Handle, Option<Handle>)> {
        let mut seen = HashSet::new();
        loop {
            budget.spend(1)?;
            if self.kind(body)? != Kind::Expression {
                return Err(Stop::Unsupported);
            }
            if !seen.insert(body) {
                return Err(Stop::Unbounded);
            }
            if let Some(value) = binding(body, budget)? {
                body = if self.kind(value)? == Kind::FeatureReferenceExpression {
                    self.feature_referent(value)?
                        .ok_or(Stop::Unresolved(value))?
                } else {
                    value
                };
                continue;
            }
            let mut ty = None;
            for edge in self.owned_relationships(body, Kind::FeatureTyping) {
                if !self.is_implied(edge)? && ty.replace(self.target_of(edge)?).is_some() {
                    return Err(Stop::Unsupported);
                }
            }
            let Some(target) = ty else {
                return Ok((body, None));
            };
            if self.custom_scope(body)? {
                if self.kind(target)? != Kind::Expression && self.function_of(body)?.is_none() {
                    return Err(Stop::Unsupported);
                }
                return Ok((body, Some(body)));
            }
            if self.kind(target)? != Kind::Expression {
                return Ok((
                    body,
                    Some(self.function_of(body)?.ok_or(Stop::Unsupported)?),
                ));
            }
            body = target;
        }
    }

    // An expression parameter declares the signature in scope for the
    // call. Its supplied body has its own input names and identities.
    pub(super) fn calculation_target(
        &self,
        target: Handle,
        budget: &mut Budget,
        binding: impl FnMut(Handle, &mut Budget) -> Answer<Option<Handle>>,
    ) -> Answer<Option<(Handle, Handle)>> {
        if self.kind(target)? != Kind::Expression {
            return Ok(self.direct_calculation(target)?.map(|f| (f, f)));
        }
        let (body, named) = self.expression_body(target, budget, binding)?;
        let callee = named.unwrap_or(body);
        Ok(Some((callee, if body == target { callee } else { target })))
    }

    pub(super) fn direct_calculation(&self, target: Handle) -> Answer<Option<Handle>> {
        let function = self.function_of(target)?.ok_or(Stop::NotEvaluable)?;
        if self.model_level_function(function)? {
            return Ok(None);
        }
        if target != function && self.custom_scope(target)? {
            return Ok(Some(target));
        }
        Ok(Some(function))
    }

    // A step typed by a single function can invoke its body directly.
    // An overriding input, result or binding requires a specialized scope.
    fn custom_scope(&self, target: Handle) -> Answer<bool> {
        let mut custom = false;
        for &edge in self.children(target)? {
            match self.kind(edge)? {
                Kind::FeatureTyping => (),
                _ if self.is_implied(edge)? => (),
                k if self.kind(target)?.is_a(Kind::Step)
                    && (k.is_a(Kind::FeatureMembership) || k.is_a(Kind::Subsetting)) =>
                {
                    custom = true
                }
                _ => return Err(Stop::Unsupported),
            }
        }
        Ok(custom)
    }

    pub(super) fn calculation_value(&self, feature: Handle) -> Answer<Option<Handle>> {
        let edge = self.parameter_binding(feature).map_err(binding_error)?;
        if self.other_fixed_value(feature, edge)? {
            return Err(Stop::Unsupported);
        }
        edge.map(|e| self.persistent_expression(e)).transpose()
    }

    fn persistent_expression(&self, edge: Handle) -> Answer<Handle> {
        if self.flag(edge, Field::IsInitial) {
            return Err(Stop::Unsupported);
        }
        self.value_of(edge)
    }

    fn omitted_argument(&self, input: Handle) -> Answer<Argument> {
        if let Some(value) = self.parameter_default(input).map_err(binding_error)? {
            return Ok(Argument::Default(self.persistent_expression(value)?));
        }
        // A bound input or an ambiguous default is not an empty argument.
        if self
            .parameter_binding(input)
            .map_err(binding_error)?
            .is_some()
        {
            return Err(Stop::NotEvaluable);
        }
        if self.optional_operand(input)? {
            Ok(Argument::Empty)
        } else {
            Err(Stop::NotEvaluable)
        }
    }
}

pub(super) fn binding_error(error: Error) -> Stop {
    match error {
        Error::Duplicate | Error::Pending | Error::Cycle => Stop::Unsupported,
        other => other.into(),
    }
}
