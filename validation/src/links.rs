//! Related types and features are sequences. Two different ends can
//! contribute the same participant, even in a binary binding.
use super::featuring::featured_within;
use super::formulas::{DEPTH, HIDDEN};
use super::{known, Batch, Checks, Code, Error, Field, Handle, Kind, Result, Severity};
use sysml_semantics::batch::{queries::specializes, LinkProperty};

// KerML checkConnectorTypeFeaturing quantifies over each featuring type.
// With none, the related feature must be available in the universal context.
fn within_contexts(b: &Batch, feature: Handle, contexts: &[Handle]) -> Result<Option<bool>> {
    if contexts.is_empty() {
        return featured_within(b, feature, None);
    }
    let mut result = Some(true);
    for &context in contexts {
        match featured_within(b, feature, Some(context))? {
            Some(true) => (),
            Some(false) => return Ok(Some(false)),
            None => result = None,
        }
    }
    Ok(result)
}

impl Checks<'_> {
    pub(super) fn final_ends(
        &self,
        h: Handle,
        inherited_known: bool,
    ) -> Result<Option<Vec<Handle>>> {
        if !inherited_known {
            return Ok(None);
        }
        known(self.batch.links(h, LinkProperty::EndFeature))
    }

    pub(super) fn final_types(&self, feature: Handle) -> Result<Option<Vec<Handle>>> {
        let b = self.batch;
        if !b.body_complete(feature) {
            return Ok(None);
        }
        known(b.complete_types(feature))
    }

    // A type counts only if no other one specializes it. An unresolved
    // general can still show that one does.
    pub(super) fn type_count(&self, feature: Handle) -> Result<Option<usize>> {
        let Some(types) = self.final_types(feature)? else {
            return Ok(None);
        };
        if self.batch.has_unresolved() && self.batch.open_types(feature)? {
            return Ok(None);
        }
        Ok(Some(types.len()))
    }

    pub(super) fn link(&mut self, h: Handle, kind: Kind, inherited_known: bool) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let association = kind.is_a(Kind::Association);
        let concrete = !b.boolean(h, Field::IsAbstract)?;
        let owned = b.owned_ends(h)?;
        // Owned ends precede inherited ones. If the projection is pending,
        // they still give a lower bound independent of later redefinitions.
        let all = self.final_ends(h, inherited_known)?;
        let ends = all.as_deref().unwrap_or(&owned);
        if kind.is_a(Kind::ConnectionDefinition) {
            self.end_kinds(h, ConnectionDefinitionEndsAreUsages, &owned, all.as_deref())?;
        }
        if kind.is_a(Kind::InterfaceDefinition) {
            self.end_kinds(h, InterfaceDefinitionEnd, &owned, all.as_deref())?;
        }
        if kind.is_a(Kind::InterfaceUsage) {
            self.end_kinds(h, InterfaceUsageEnd, &owned, all.as_deref())?;
        }
        if kind.is_a(Kind::FlowDefinition) {
            self.end_kinds(h, FlowDefinitionEndsAreUsages, &owned, all.as_deref())?;
            self.limit_ends(
                h,
                FlowDefinitionFlowEnds,
                &owned,
                all.as_deref(),
                Some(true),
            )?;
        }
        if ends.len() > 2 || all.is_none() {
            let code = if association {
                AssociationBinarySpecialization
            } else {
                ConnectorBinarySpecialization
            };
            let binary = match b.standard_target(&["Links", "BinaryLink"])? {
                Some(link) if b.specializes(h, link)? => Some(true),
                Some(_) if all.is_some() => Some(false),
                _ => None,
            };
            self.limit_ends(h, code, &owned, all.as_deref(), binary)?;
        }

        let mut related = Vec::new();
        let mut count = 0;
        let mut known = all.is_some();
        for (i, &end) in ends.iter().enumerate() {
            if association {
                let types = self.type_count(end)?;
                if i < owned.len() {
                    match types {
                        Some(1) => (),
                        Some(_) => self.error(
                            end,
                            AssociationEndTypes,
                            "An association end needs exactly one type.",
                        )?,
                        _ => self.undecided(
                            end,
                            AssociationEndTypes,
                            "Not all types of this association end are known.",
                        )?,
                    }
                }
                count += types.unwrap_or_default();
                known &= types.is_some();
            } else if let Some(&reference) = b
                .links(end, LinkProperty::OwnedReferenceSubsetting)?
                .first()
            {
                // A reference occupies its position even before its spelling binds.
                count += 1;
                related.push((end, b.ends(reference)?.1));
            } else if b.open_generals(end)
                || b.open_edges(end, |k| k != Kind::CrossSubsetting)?
                || b.open_flow_end(end)?
                || b.open_omitted_end(end)?
            {
                known = false;
            }
        }
        if !association {
            self.connector_domains(h, &related, known)?;
            self.end_types(&owned, &related)?;
        }
        if concrete && count < 2 {
            let code = if association {
                AssociationRelatedTypes
            } else {
                ConnectorRelatedFeatures
            };
            self.related_count(h, code, known)?;
        }
        if kind.is_a(Kind::BindingConnector) {
            if count != 2 || !known {
                self.related_count(h, BindingConnectorIsBinary, known || count > 2)?;
            }
            // Two owned ends precede every inherited one, so they are the
            // bound features even while the other ends are unresolved.
            let bound = match related.as_slice() {
                [(_, left), (_, right)] => Some((left, right)),
                _ if count < 2 && !known => Some((&None, &None)),
                _ => None,
            };
            if let Some((left, right)) = bound {
                let location = if b.is_implied(h)? {
                    b.structural_owner(h).unwrap_or(h)
                } else {
                    h
                };
                let answer = match (*left, *right) {
                    (Some(a), Some(b)) => self.binding_types(h, location, a, b),
                    _ => Err(Error::Pending),
                };
                match answer {
                    Ok(Some(Severity::Warning)) => {
                        let message = self.unlike_types(location, *left, *right)?;
                        self.report(
                            location,
                            BindingConnectorTypeConformance,
                            Severity::Warning,
                            message.unwrap_or_else(|| {
                                "Check the binding. Neither feature's type conforms to the other's."
                                    .into()
                            }),
                        )?
                    }
                    Ok(None) => (),
                    // A feature has the types of its generals, so an open
                    // name cannot part it from one of them. Every type
                    // conforms to Anything.
                    Err(open!())
                        if self.one_specializes(*left, *right)
                            || self.takes_anything(*left)?
                            || self.takes_anything(*right)? => {}
                    Ok(Some(_)) | Err(open!() | Error::Duplicate) => {
                        let broad = match self.bound_expression(location)? {
                            Some(value) => self.broad_message(value)?,
                            None => None,
                        };
                        self.undecided(
                            location,
                            BindingConnectorTypeConformance,
                            broad.unwrap_or_else(|| "An unresolved name leaves open whether the types of the bound features conform.".into()),
                        )?
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    // The linked values are classified by the types of the ends (KerML 8.4.4.6.1).
    // As for a binding, unrelated types may still share a subtype.
    fn end_types(&mut self, owned: &[Handle], related: &[(Handle, Option<Handle>)]) -> Result<()> {
        let b = self.batch;
        for &(end, feature) in related.iter().filter(|(end, _)| owned.contains(end)) {
            let Some(feature) = feature else { continue };
            for edge in b.owned_relationships(end, Kind::Redefinition) {
                let Some(target) = b.node(edge)?.target else {
                    continue;
                };
                let (Some(given), Some(wanted)) =
                    (self.final_types(feature)?, self.final_types(target)?)
                else {
                    continue;
                };
                let Some((given, wanted)) = known(self.unlike(&given, &wanted))?.flatten() else {
                    continue;
                };
                let name = |h| {
                    let name = known(self.names.effective_name(h))?.flatten();
                    Ok::<_, Error>(name.unwrap_or_default())
                };
                let message = format!(
                    "'{}' has {given}, the end '{}' has {wanted}. One of these must specialize \
                     the other.",
                    name(b.feature_target(feature)?.unwrap_or(feature))?,
                    name(target)?
                );
                self.report(end, Code::ConnectorEndType, Severity::Warning, message)?;
                break;
            }
        }
        Ok(())
    }

    // KerML 7.4.6 requires overlapping co-domains. A lack of conformance
    // is advisory: unrelated classifiers may still share a subtype.
    fn binding_types(
        &self,
        binding: Handle,
        owner: Handle,
        left: Handle,
        right: Handle,
    ) -> Result<Option<Severity>> {
        let b = self.batch;
        if left == right {
            return Ok(None);
        }
        if !b.body_complete(binding) {
            return Ok(Some(Severity::Undecided));
        }
        if owner != binding {
            // The result of a feature reference specializes its referent
            // (KerML checkFeatureReferenceExpressionResultSpecialization).
            // Known referent types settle the binding even if completion
            // had no library result to redefine.
            if b.kind(owner)? == Kind::FeatureReferenceExpression {
                let referent = b.feature_referent(owner)?;
                let result = b.result_parameter(owner)?;
                for (source, target) in [(left, right), (right, left)] {
                    if referent == Some(source) && result == Some(target) {
                        self.final_types(source)?.ok_or(Error::Pending)?;
                        return Ok(None);
                    }
                }
            }
            // Recover only the expression whose result is actually bound.
            // Other implied bindings use the same test as explicit ones.
            let value = if (left == owner || right == owner) && b.kind(owner)?.is_a(Kind::Feature) {
                b.owned_feature_value(owner)?
                    .filter(|&v| !b.flag(v, Field::IsDefault))
            } else {
                None
            };
            let results = b.owned_relationships(owner, Kind::ResultExpressionMembership);
            for edge in value.into_iter().chain(results) {
                let destination = if Some(edge) == value {
                    owner
                } else {
                    b.effective_result(owner)?.ok_or(Error::Pending)?
                };
                let endpoint = if left == destination {
                    right
                } else if right == destination {
                    left
                } else {
                    continue;
                };
                let expr = b.node(edge)?.target.ok_or(Error::Pending)?;
                let target = b.feature_target(endpoint)?.ok_or(Error::Pending)?;
                if b.effective_result(expr)? == Some(target) {
                    return self.bound_value(expr, target, destination);
                }
            }
        }
        self.compare_binding(left, &self.final_types(right)?.ok_or(Error::Pending)?)
    }

    // The names and types of both sides, if these types show the conflict.
    fn unlike_types(
        &self,
        location: Handle,
        left: Option<Handle>,
        right: Option<Handle>,
    ) -> Result<Option<String>> {
        let (Some(left), Some(right)) = (left, right) else {
            return Ok(None);
        };
        let b = self.batch;
        let mut value = None;
        if left == location || right == location {
            value = b.owned_feature_value(location)?;
        }
        let Some(edge) = value else {
            let sides = [
                b.feature_target(left)?.unwrap_or(left),
                b.feature_target(right)?.unwrap_or(right),
            ];
            let names = [
                self.names.effective_name(sides[0])?,
                self.names.effective_name(sides[1])?,
            ];
            let (Some(x), Some(y)) = (self.final_types(sides[0])?, self.final_types(sides[1])?)
            else {
                return Ok(None);
            };
            let ([Some(a), Some(b)], Some((of_a, of_b))) = (names, self.unlike(&x, &y)?) else {
                return Ok(None);
            };
            return Ok(Some(format!(
                "'{a}' has {of_a}, '{b}' has {of_b}. One of these must specialize the other."
            )));
        };
        let Some(expr) = b.node(edge)?.target else {
            return Ok(None);
        };
        let source = match b.kind(expr)? {
            Kind::FeatureReferenceExpression => b.feature_referent(expr)?,
            _ => b.effective_result(expr)?,
        };
        let (Some(name), Some(source)) = (self.names.effective_name(location)?, source) else {
            return Ok(None);
        };
        let (Some(required), Some(types)) =
            (self.final_types(location)?, self.final_types(source)?)
        else {
            return Ok(None);
        };
        // A function can declare a result broader than this one.
        let sides = match self.unlike(&required, &types)? {
            Some((own, given)) => format!("{own}, its value has {given}"),
            None => match (self.type_names(&required)?, self.operand(expr, DEPTH)?) {
                (Some(own), value) if value != HIDDEN => format!("{own}, its value is {value}"),
                _ => return Ok(None),
            },
        };
        let advice = match self.meant_feature(location, expr)? {
            Some(meant) => {
                format!("Values go by position, so name the feature{meant}.")
            }
            None => "Give it a value of its type.".into(),
        };
        Ok(Some(format!("'{name}' has {sides}. {advice}")))
    }

    // Such as "the type A" or "the types A and B".
    fn type_names(&self, types: &[Handle]) -> Result<Option<String>> {
        let mut names = Vec::new();
        for &t in types {
            let Some(name) = self.names.effective_name(t)? else {
                return Ok(None);
            };
            names.push(name);
        }
        let noun = if names.len() == 1 { "type" } else { "types" };
        Ok(Some(format!("the {noun} {}", names.join(" and "))))
    }

    // The types of two features in words, unless they do conform.
    fn unlike(&self, a: &[Handle], b: &[Handle]) -> Result<Option<(String, String)>> {
        if self.compare_types(a, b)? != Some(Severity::Warning) {
            return Ok(None);
        }
        Ok(self.type_names(a)?.zip(self.type_names(b)?))
    }

    // For an argument of `new` without a name, how to write it with one. Another
    // feature that would take the value is named.
    fn meant_feature(&self, argument: Handle, value: Handle) -> Result<Option<String>> {
        let b = self.batch;
        let Some(call) = b.argument_call(argument)? else {
            return Ok(None);
        };
        if b.kind(call)? != Kind::ConstructorExpression {
            return Ok(None);
        }
        for edge in b.owned_relationships(argument, Kind::Redefinition) {
            if !b.is_implied(edge)? {
                return Ok(None);
            }
        }
        let Some(called) = b.instantiated_type(call)? else {
            return Ok(None);
        };
        let Some(name_of_type) = self.names.effective_name(called)? else {
            return Ok(None);
        };
        for feature in b.public_features(called)? {
            let types = self.value_types(feature)?.unwrap_or_default();
            if types.is_empty() {
                continue;
            }
            if known(self.binding_supply(value, &types))? == Some(true) {
                if let Some(name) = self.names.effective_name(feature)? {
                    return Ok(Some(format!(", as in new {name_of_type}({name} = ...)")));
                }
            }
        }
        Ok(Some(format!(" that you mean in new {name_of_type}(...)")))
    }

    fn bound_value(
        &self,
        expr: Handle,
        target: Handle,
        destination: Handle,
    ) -> Result<Option<Severity>> {
        let b = self.batch;
        let required = self.final_types(destination)?.ok_or(Error::Pending)?;
        if required.is_empty() {
            return Ok(None);
        }
        let kind = b.kind(expr)?;
        if kind == Kind::FeatureReferenceExpression {
            let source = match b.feature_referent(expr)? {
                Some(source) => source,
                // An omitted classification operand is a reference to self.
                None if b.implicit_self_operand(expr)? => b
                    .standard_target(&["Base", "Anything", "self"])?
                    .ok_or(Error::Pending)?,
                None => return Err(Error::Pending),
            };
            // A change trigger passes an evaluation, not its scalar
            // result (SysML 8.3.17.17). Inspect the referenced body.
            if b.kind(source)?.is_a(Kind::Expression)
                && b.structural_owner(source) == Some(expr)
                && b.standard_target(&["Performances", "BooleanEvaluation"])?
                    .is_some_and(|t| required.contains(&t))
            {
                let boolean = b
                    .standard_target(&["ScalarValues", "Boolean"])?
                    .ok_or(Error::Pending)?;
                let unrelated = match known(self.binding_supply(source, &[boolean]))? {
                    Some(supplied) => Some(!supplied),
                    None => known(self.unrelated_supply(source, &[boolean]))?,
                };
                return Ok(match unrelated {
                    Some(unrelated) => unrelated.then_some(Severity::Warning),
                    None => Some(Severity::Undecided),
                });
            }
            return self.compare_binding(source, &required);
        }
        // The bracket operator of the kernel promises nothing. With a unit it
        // gives a quantity, which is never a unit itself.
        if b.scalar_text(expr, Field::Operator) == Some("[") {
            let unit = ["MeasurementReferences", "TensorMeasurementReference"];
            if let Some(unit) = b.standard_target(&unit)? {
                for &wanted in &required {
                    if known(b.specializes_type(wanted, unit))? == Some(true) {
                        return Ok(Some(Severity::Warning));
                    }
                }
            }
        }
        let declared = self.compare_binding(target, &required)?;
        // A computed result can disprove an apparent match on a generic
        // return. Inconclusive refinement leaves the declared match intact.
        if declared.is_none()
            && kind.is_a(Kind::InvocationExpression)
            && known(self.binding_supply(expr, &required))? == Some(false)
        {
            return Ok(Some(Severity::Warning));
        }
        Ok(declared)
    }

    fn one_specializes(&self, left: Option<Handle>, right: Option<Handle>) -> bool {
        let (Some(left), Some(right)) = (left, right) else {
            return false;
        };
        // A bound result is the last feature of a chain.
        let reaches = |a, b| match self.batch.feature_target(b) {
            Ok(Some(b)) => specializes(self.batch, a, b) == Ok(true),
            _ => false,
        };
        reaches(left, right) || reaches(right, left)
    }

    fn takes_anything(&self, feature: Option<Handle>) -> Result<bool> {
        let (Some(feature), Some(anything)) =
            (feature, self.batch.standard_target(&["Base", "Anything"])?)
        else {
            return Ok(false);
        };
        let types = self.final_types(feature)?;
        Ok(types.is_some_and(|types| types.contains(&anything)))
    }

    fn compare_binding(&self, feature: Handle, required: &[Handle]) -> Result<Option<Severity>> {
        let types = self.final_types(feature)?.ok_or(Error::Pending)?;
        self.compare_types(&types, required)
    }

    pub(super) fn compare_types(
        &self,
        types: &[Handle],
        required: &[Handle],
    ) -> Result<Option<Severity>> {
        let b = self.batch;
        if types.is_empty() || required.is_empty() {
            return Ok(None);
        }
        if self.related_types(types, required)? {
            return Ok(None);
        }
        for &t in types.iter().chain(required) {
            if b.kind(t)?.is_a(Kind::Expression) && b.effective_result(t)?.is_none() {
                return Ok(Some(Severity::Undecided));
            }
        }
        Ok(Some(Severity::Warning))
    }

    fn connector_domains(
        &mut self,
        connector: Handle,
        related: &[(Handle, Option<Handle>)],
        ends_known: bool,
    ) -> Result<()> {
        let b = self.batch;
        // A feature reference chooses a participant in the source model.
        // Other generated bindings wire internal results and parameters.
        let location = if b.is_implied(connector)? {
            let Some(owner) = b.structural_owner(connector) else {
                return Ok(());
            };
            if b.kind(owner)? != Kind::FeatureReferenceExpression || self.reads_filtered(owner)? {
                return Ok(());
            }
            owner
        } else {
            connector
        };
        let contexts = known(b.featuring_types(connector))?;
        let Some(contexts) = contexts.filter(|_| ends_known && b.body_complete(connector)) else {
            return self.domain_finding(location, Severity::Undecided);
        };
        let mut common = None;
        for &(end, feature) in related {
            let owned = location == connector && b.owning_type(end)? == Some(connector);
            let conforms = match feature {
                // Only an implied reference binding has an internal result.
                // An authored end can name a feature of the connector itself.
                Some(f) if location != connector && b.structural_owner(f) == Some(location) => {
                    continue
                }
                Some(f) => within_contexts(b, f, &contexts)?,
                None => None,
            };
            let mut severity = match conforms {
                Some(true) => continue,
                Some(false) => Severity::Error,
                None => Severity::Undecided,
            };
            if !owned {
                // Inherited ends share one finding on the connector.
                if common != Some(Severity::Error) {
                    common = Some(severity);
                }
                continue;
            }
            // Inaccessibility of an owned reference is already diagnosed
            // by the subsetting check at that reference.
            if let (Severity::Error, Some(f)) = (severity, feature) {
                match known(b.can_access(end, f))? {
                    Some(false) => continue,
                    Some(true) => (),
                    None => severity = Severity::Undecided,
                }
            }
            self.domain_finding(end, severity)?;
        }
        if let Some(severity) = common {
            self.domain_finding(location, severity)?;
        }
        Ok(())
    }

    // A filter condition is evaluated on the metadata of each candidate
    // element, including its implicit metaclass instance (KerML 7.4.14 and
    // 8.4.4.14). That target supplies the domain of a metaclass feature.
    // Other references keep the ordinary featuring check.
    fn reads_filtered(&self, reference: Handle) -> Result<bool> {
        let b = self.batch;
        let owner = match b.feature_referent(reference)? {
            Some(referent) => b.owning_type(referent)?,
            None => None,
        };
        let Some(owner) = owner else {
            return Ok(false);
        };
        let kind = b.kind(owner)?;
        if !kind.is_a(Kind::Metaclass) && !kind.is_a(Kind::MetadataFeature) {
            return Ok(false);
        }
        let mut current = reference;
        while let Some(edge) = b.owning_relationship(current) {
            if b.kind(edge)? == Kind::ElementFilterMembership {
                return Ok(true);
            }
            match b.owning_related_element(edge) {
                Some(h) if b.kind(h)?.is_a(Kind::Feature) => current = h,
                _ => break,
            }
        }
        Ok(false)
    }

    fn domain_finding(&mut self, element: Handle, severity: Severity) -> Result<()> {
        let message = if severity == Severity::Undecided {
            "The connector or one of its related features has an unresolved domain."
        } else {
            "The related feature is unavailable in one of the connector's featuring types."
        };
        self.report(element, Code::ConnectorTypeFeaturing, severity, message)
    }

    fn related_count(&mut self, h: Handle, code: Code, known: bool) -> Result<()> {
        if !known {
            return self.undecided(
                h,
                code,
                "Not all features or types that this relates are known.",
            );
        }
        let message = match code {
            Code::AssociationRelatedTypes => {
                "A concrete association requires at least two related types."
            }
            Code::BindingConnectorIsBinary => {
                "A binding connector must relate exactly two features."
            }
            _ => "A concrete connector requires at least two related features.",
        };
        self.error(h, code, message)
    }

    // A definition can inherit an incompatible end from a more general
    // classifier. Locate that failure on the specialization, once.
    fn end_kinds(
        &mut self,
        owner: Handle,
        code: Code,
        owned: &[Handle],
        all: Option<&[Handle]>,
    ) -> Result<()> {
        let (required, message) =
            if matches!(code, Code::InterfaceDefinitionEnd | Code::InterfaceUsageEnd) {
                (Kind::PortUsage, "An interface end must be a port usage.")
            } else {
                (Kind::Usage, "Each end of this definition must be a usage.")
            };
        let mut reported = false;
        for &end in owned {
            if !self.batch.kind(end)?.is_a(required) {
                self.error(end, code, message)?;
                reported = true;
            }
        }
        if reported {
            return Ok(());
        }
        let Some(ends) = all else {
            return self.undecided(owner, code, "The inherited ends are unresolved.");
        };
        for &end in ends.iter().skip(owned.len()) {
            if !self.batch.kind(end)?.is_a(required) {
                return self.error(owner, code, message);
            }
        }
        Ok(())
    }

    fn limit_ends(
        &mut self,
        h: Handle,
        code: Code,
        owned: &[Handle],
        all: Option<&[Handle]>,
        limited: Option<bool>,
    ) -> Result<()> {
        if limited == Some(false) || all.is_some_and(|ends| ends.len() <= 2) {
            return Ok(());
        }
        if limited.is_none() || (owned.len() <= 2 && all.is_none()) {
            return self.undecided(
                h,
                code,
                "Not all ends are known, or whether more than two are allowed.",
            );
        }
        let message = if code == Code::FlowDefinitionFlowEnds {
            "A flow definition permits at most two ends."
        } else {
            "A specialization of BinaryLink permits at most two ends."
        };
        if owned.len() <= 2 {
            return self.error(h, code, message);
        }
        for &end in &owned[2..] {
            self.error(end, code, message)?;
        }
        Ok(())
    }
}
