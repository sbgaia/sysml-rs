//! Classification tests, casts and the reflective value of a metadata access.
use super::{operators, ratios, TransientFeature};
use super::{Answer, Batch, Budget, Error, Handle, Kind, Literal, Result, Sequence, Stop};
use crate::batch::{metadata::reflective_metaclass, LinkProperty};
use std::collections::HashSet;

impl Batch {
    /// The element represented by the access's transient metaclass feature.
    pub fn metaclass_feature(&self, access: Handle) -> Result<Option<Handle>> {
        self.session
            .store
            .narrow(access, Kind::MetadataAccessExpression)?;
        if !self.bound {
            return Err(Error::Dirty);
        }
        self.referenced_element(access)
    }

    pub(super) fn metadata_features(&self, element: Handle) -> Result<Sequence> {
        let mut annotations = Vec::new();
        let mut owned = Vec::new();
        for &id in self.children(element)? {
            let edge = self.session.store.get(id)?;
            let (feature, group) = match edge.kind {
                Kind::Annotation if edge.target == Some(element) => (edge.source, &mut annotations),
                k if k.is_a(Kind::OwningMembership) => (edge.target, &mut owned),
                _ => continue,
            };
            let Some(feature) = feature else { continue };
            if self.kind(feature)?.is_a(Kind::MetadataFeature)
                && self.annotated_elements(feature).any(|t| t == Some(element))
            {
                group.push(Literal::Element(feature));
            }
        }
        annotations.extend(owned);
        Ok(annotations)
    }

    pub(super) fn metadata_access(&self, access: Handle, budget: &mut Budget) -> Answer<Sequence> {
        let element = self.metaclass_feature(access)?;
        let element = element.ok_or(Stop::Unresolved(access))?;
        budget.spend(self.children(element)?.len() + 1)?;
        let mut result = self.metadata_features(element)?;
        result.push(Literal::Metaclass(element));
        Ok(result)
    }

    // The test stores its type operand on an input parameter, a cast on
    // the return parameter. Neither is an ordinary value expression.
    pub(super) fn classification_type(&self, call: Handle) -> Result<Handle> {
        let members = self.links(call, LinkProperty::OwnedMember(Kind::ParameterMembership))?;
        let parameter = *members.get(1).ok_or(Error::Pending)?;
        if self.passes_unresolved(parameter)? {
            return Err(Error::Pending);
        }
        self.first_target(parameter, Kind::FeatureTyping)
    }

    /// The feature or type that says what a value is, and whether the value
    /// is of no narrower type than that. None for the target of no evaluation.
    pub(super) fn declaration_of(&self, value: &Literal) -> Answer<Option<(Handle, bool)>> {
        let primitive = |name| self.standard_target(&["ScalarValues", name]);
        let ty = match value {
            Literal::Boolean(_) => primitive("Boolean")?,
            Literal::Integer(_) | Literal::BigInteger(_) => primitive("Integer")?,
            Literal::Ratio(_) if ratios::exact(value).is_some() => primitive("Rational")?,
            // Nobody knows whether a rounded number stands for a ratio.
            Literal::Real(_) | Literal::Ratio(_) => primitive("Real")?,
            Literal::String(_) => primitive("String")?,
            Literal::Complex(_) => primitive("Complex")?,
            Literal::Infinity => primitive("Positive")?,
            Literal::Target(h) => Some(*h),
            Literal::Metaclass(h) => reflective_metaclass(self, self.kind(*h)?)?,
            Literal::Transient(value) => {
                return match value.as_ref() {
                    TransientFeature::Chain(path) => {
                        self.declaration_of(path.last().ok_or(Stop::Unsupported)?)
                    }
                    TransientFeature::Constructed { result, .. } => {
                        self.declaration_of(&Literal::Element(*result))
                    }
                    _ => Ok(None),
                };
            }
            // The projection keeps no declared kind of quantity.
            Literal::Quantity(_) => return Err(Stop::Unsupported),
            // Until completion the typing of the result of a constructor and
            // that of an enumerated value are implicit. They are known.
            Literal::Element(h) => match self.constructor_of(*h)? {
                Some(call) => self.instantiated_type(call)?,
                None if self.enumerated(*h)? => self.structural_owner(*h),
                None => return Ok(Some((*h, self.kind(*h)?.is_a(Kind::MetadataFeature)))),
            },
        };
        Ok(Some((ty.ok_or(Error::Pending)?, true)))
    }

    /// Whether the declarations of a value make it an instance of this type.
    pub(super) fn classified(&self, value: &Literal, ty: Handle) -> Answer<bool> {
        Ok(match self.declaration_of(value)? {
            Some((h, _)) => self.all_generals([h])?.contains(&ty),
            None => false,
        })
    }

    /// The same for a type of the library. False if that is not there.
    pub(super) fn classified_as(&self, value: &Literal, path: &[&str]) -> Answer<bool> {
        match self.standard_target(path)? {
            Some(ty) => self.classified(value, ty),
            None => Ok(false),
        }
    }

    /// The same as a test (KerML 7.4.9.2). None if the declarations do not say.
    pub(super) fn tested(&self, value: &Literal, ty: Handle, direct: bool) -> Answer<Option<bool>> {
        let Some((h, exact)) = self.declaration_of(value)? else {
            return Ok(Some(false));
        };
        // Such a number can also be of a narrower type, as 3 is a Natural.
        let narrower = match value {
            Literal::Integer(_) | Literal::BigInteger(_) | Literal::Real(_) | Literal::Ratio(_) => {
                ratios::exact(value).is_none_or(|(_, bottom)| bottom == 1.into())
            }
            Literal::Complex(z) => z.is_real(),
            _ => false,
        };
        if self.in_language_library(h)? && self.kind(ty)? == Kind::EnumerationDefinition {
            let listed = self.enumerates(ty, value)?;
            return Ok(listed.filter(|listed| !direct || !listed));
        }
        let generals = self.all_generals([ty])?;
        // No negative number is a Natural, and zero is no Positive.
        if let Some((number, _)) = ratios::exact(value) {
            for (name, least) in [("Natural", 0), ("Positive", 1)] {
                let range = self.standard_target(&["ScalarValues", name])?;
                if number < least.into() && range.is_some_and(|h| generals.contains(&h)) {
                    return Ok(Some(false));
                }
            }
        }
        let mut open = narrower && generals.contains(&h);
        // Nothing says which data a type of the model has, as Percentage has 0.5.
        // It has none that a type of the library above it excludes, and an
        // enumeration lists its values.
        if self.in_language_library(h)? && !self.in_language_library(ty)? {
            let scalar = self.standard_target(&["ScalarValues", "ScalarValue"])?;
            let plain = scalar.is_none_or(|h| !generals.contains(&h));
            open = !self.kind(ty)?.is_a(Kind::Class);
            for g in generals {
                open &= if self.in_language_library(g)? {
                    self.tested(value, g, false)? != Some(false)
                } else {
                    !plain || self.kind(g)? != Kind::EnumerationDefinition
                };
            }
        }
        self.is_instance(&[(h, exact && !open)], ty, direct)
    }

    // SysML 8.4.2.3 and 8.4.4. An enumeration has the values of its enumerated
    // values and no others. None if one of them is not written as a literal.
    fn enumerates(&self, ty: Handle, value: &Literal) -> Answer<Option<bool>> {
        let budget = &mut Budget(1 << 20);
        let mut known = Some(false);
        for item in self.links(ty, LinkProperty::OwnedMember(Kind::VariantMembership))? {
            // Without a value it is one of its own.
            let Some(edge) = self.owned_feature_value(item)? else {
                continue;
            };
            let stated = self.value_of(edge)?;
            let kind = self.kind(stated)?;
            if !kind.is_a(Kind::LiteralExpression) {
                known = None;
            } else if operators::equal(&self.literal(stated, kind, budget)?, value) {
                return Ok(Some(true));
            }
        }
        Ok(known)
    }

    /// Whether the value that all these features or types describe is an
    /// instance of a type. A direct one is an instance of no narrower type.
    pub(super) fn is_instance(
        &self,
        subjects: &[(Handle, bool)],
        ty: Handle,
        direct: bool,
    ) -> Answer<Option<bool>> {
        let all = self.all_generals(subjects.iter().map(|s| s.0))?;
        let mut exact = subjects.iter().any(|s| s.1);
        if all.contains(&ty) {
            for &h in all.iter().filter(|&&h| direct && h != ty) {
                if !self.kind(h)?.is_a(Kind::Feature) && self.all_generals([h])?.contains(&ty) {
                    return Ok(Some(false));
                }
            }
            if exact || !direct {
                return Ok(Some(true));
            }
        }
        for &(h, _) in subjects {
            if self.has_unknown_general(h)? {
                return Err(Error::Pending.into());
            }
        }
        // A union, an intersection or a difference has members that do not
        // declare it (KerML 7.3.2.7). Those of the library do.
        let sets = [Kind::Unioning, Kind::Intersecting, Kind::Differencing];
        for &h in all.iter().chain([&ty]) {
            let is_set = |&kind| self.owned_relationships(h, kind).next().is_some();
            exact &= h != ty && self.in_language_library(h)? || !sets.iter().any(is_set);
        }
        Ok(exact.then_some(false))
    }

    fn all_generals(&self, from: impl IntoIterator<Item = Handle>) -> Result<HashSet<Handle>> {
        let mut todo: Vec<_> = from.into_iter().collect();
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if seen.insert(h) {
                todo.extend(self.stated_generals(h)?);
            }
        }
        Ok(seen)
    }

    // Whether there surely is this value. A usage can be without one.
    fn exists(&self, value: &Literal) -> Answer<bool> {
        match self.declaration_of(value)? {
            Some((h, false)) if self.kind(h)?.is_a(Kind::Feature) => self.has_value(h),
            _ => Ok(true),
        }
    }

    /// The generals of a type, also those that are declared beside it.
    fn stated_generals(&self, h: Handle) -> Result<Vec<Handle>> {
        let nodes = self.session.store.nodes();
        let mut generals = self.session.inheritance_generals(h)?;
        let separate = self.session.separate_edges(h).iter();
        generals.extend(separate.filter_map(|edge| nodes[edge.slot()].target));
        Ok(generals)
    }

    #[doc(hidden)]
    pub fn has_unknown_general(&self, ty: Handle) -> Result<bool> {
        let mut todo = vec![ty];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) || self.in_language_library(h)? {
                continue;
            }
            if self.open_edges(h, |_| true)? {
                return Ok(true);
            }
            todo.extend(self.stated_generals(h)?);
        }
        Ok(false)
    }

    pub(super) fn classify(
        &self,
        op: &str,
        ty: Handle,
        source: Sequence,
        budget: &mut Budget,
    ) -> Answer<Sequence> {
        budget.spend(source.len())?;
        let any = matches!(op, "@" | "@@");
        let cast = matches!(op, "as" | "meta");
        let mut selected = Vec::new();
        let mut open = None;
        for value in source {
            let answer = match self.tested(&value, ty, op == "hastype") {
                Err(stop @ (Stop::Unsupported | Stop::Error(Error::Pending))) => Err(stop),
                answer => answer?.ok_or(Stop::Unsupported),
            };
            match answer {
                Ok(matches) if cast => selected.extend(matches.then_some(value)),
                Ok(matches) if matches != any => (),
                Ok(_) if self.exists(&value)? => return Ok(vec![Literal::Boolean(any)]),
                answer => open = answer.err().or(open).or(Some(Stop::Unsupported)),
            }
        }
        if let Some(stop) = open {
            return Err(stop);
        }
        if !cast {
            selected.push(Literal::Boolean(!any));
        }
        Ok(selected)
    }
}
