//! Read a feature of a metaclass value through the same selectors as a
//! typed model query. Only the declaring standard metaclass names a role.
use super::{
    Answer, Batch, Budget, Error, Evaluation, Field, Handle, Kind, Literal, Result, Sequence, Stop,
};
use crate::batch::{interchange, metadata::reflective_metaclass, properties, LinkProperty};

impl Batch {
    /// `MetadataFeature::evaluateFeature` for the metaclass feature of an
    /// element. A feature that its metaclass does not have yields `None`.
    pub fn evaluate_metaclass_feature(
        &self,
        element: Handle,
        base_feature: Handle,
    ) -> Result<Option<Evaluation>> {
        self.session.store.narrow(base_feature, Kind::Feature)?;
        if !self.bound {
            return Err(Error::Dirty);
        }
        let metaclass = self.reflective_metaclass(element)?.ok_or(Error::Missing)?;
        match self.owning_type(base_feature)? {
            Some(owner) if self.specializes_type(metaclass, owner)? => (),
            _ => return Ok(None),
        }
        let budget = &mut Budget(1 << 20);
        Evaluation::from_answer(self.reflected_value(element, base_feature, false, budget))
            .map(Some)
    }

    // Metaobjects: the elements that a metaobject annotates are set when it
    // is instantiated as the value of a metadata feature.
    fn is_annotated_element(&self, feature: Handle) -> Result<bool> {
        let role = self.standard_target(&["Metaobjects", "Metaobject", "annotatedElement"])?;
        role.map_or(Ok(false), |role| self.redefines_role(feature, role))
    }

    /// The elements annotated by the metadata feature whose member is read.
    pub(super) fn annotated_values(
        &self,
        receiver: Option<Handle>,
        feature: Handle,
    ) -> Answer<Option<Sequence>> {
        let Some(receiver) = receiver else {
            return Ok(None);
        };
        if !self.kind(receiver)?.is_a(Kind::MetadataFeature)
            || !self.is_annotated_element(feature)?
        {
            return Ok(None);
        }
        let annotated = self.annotated_elements(receiver);
        let annotated = annotated.map(|h| h.map(Literal::Metaclass).ok_or(Error::Pending));
        Ok(Some(annotated.collect::<Result<_>>()?))
    }

    pub(super) fn reflected_value(
        &self,
        element: Handle,
        feature: Handle,
        filter: bool,
        budget: &mut Budget,
    ) -> Answer<Sequence> {
        if self.is_annotated_element(feature)? {
            return Ok(vec![Literal::Metaclass(element)]);
        }
        let class = self.owning_type(feature)?.ok_or(Stop::Unsupported)?;
        let owner = Kind::from_name(self.name(class)?).ok_or(Stop::Unsupported)?;
        if !self.kind(element)?.is_a(owner) || reflective_metaclass(self, owner)? != Some(class) {
            return Err(Stop::Unsupported);
        }
        let name = self.declared_name(feature)?.ok_or(Stop::Unsupported)?;
        if let Some(reader) = properties::LinkRead::find(owner, name) {
            // Deriving a membership or exposure can run this same filter.
            // Avoid re-entering the query without its candidate context.
            if filter && !reader.containment() {
                return Err(Error::Pending.into());
            }
            let links = reader.read(self, element)?;
            budget.spend(links.len())?;
            return Ok(links.into_iter().map(Literal::Metaclass).collect());
        }

        let field = |table: &[(Kind, Field)]| {
            table
                .iter()
                .find_map(|&(kind, f)| (kind == owner && f.name() == name).then_some(f))
        };
        if let Some(property) = field(properties::BOOLEANS) {
            let value = self.boolean(element, property).map_err(Stop::unset)?;
            return Ok(vec![Literal::Boolean(value)]);
        }
        if let Some(property) = field(properties::ENUMERATIONS) {
            return self.reflected_enumerator(element, feature, property, budget);
        }
        let text = match (owner, name) {
            (Kind::Element, "elementId") => {
                return strings([self.element_id(element)?.to_string()], budget)
            }
            (Kind::Element, "aliasIds") => return strings(self.alias_ids(element)?, budget),
            (Kind::Element, "qualifiedName") => {
                return strings(self.current_names()?.qualified_name(element)?, budget)
            }
            (Kind::Element, "isLibraryElement") => {
                return Ok(vec![Literal::Boolean(
                    self.library_namespace(element)?.is_some(),
                )])
            }
            (Kind::Element, "declaredName") => self.declared_name(element)?,
            (Kind::Element, "declaredShortName") => self.declared_short_name(element)?,
            (Kind::Element, "name") => self.current_names()?.effective_name(element)?,
            (Kind::Element, "shortName") => self.current_names()?.effective_short_name(element)?,
            (Kind::Membership, "memberElementId")
            | (Kind::OwningMembership, "ownedMemberElementId") => {
                return strings([self.member_element_id(element)?.to_string()], budget)
            }
            (Kind::Membership, "memberName") => self.current_names()?.member_name(element)?,
            (Kind::Membership, "memberShortName") => {
                self.current_names()?.member_short_name(element)?
            }
            (Kind::OwningMembership, "ownedMemberName") => {
                self.current_names()?.owned_member_names(element)?.0
            }
            (Kind::OwningMembership, "ownedMemberShortName") => {
                self.current_names()?.owned_member_names(element)?.1
            }
            (Kind::RequirementDefinition | Kind::RequirementUsage, "text") => {
                return strings(self.requirement_text(element).map_err(Stop::unset)?, budget)
            }
            (Kind::Type, "isConjugated") => {
                return Ok(vec![Literal::Boolean(self.is_conjugated(element)?)])
            }
            (Kind::Usage, "mayTimeVary") => {
                return Ok(vec![Literal::Boolean(self.is_variable(element)?)])
            }
            (kind, "isReference") if kind.is_a(Kind::Usage) => {
                return Ok(vec![Literal::Boolean(self.is_reference(element)?)])
            }
            (Kind::Expression | Kind::Function, "isModelLevelEvaluable") => {
                return Ok(vec![Literal::Boolean(
                    self.is_model_level_evaluable(element)?,
                )])
            }
            (Kind::LiteralInteger | Kind::LiteralRational, "value") => {
                return Ok(vec![self.literal(element, owner, budget)?])
            }
            _ => {
                let property = field(properties::TEXTS).ok_or(Stop::Unsupported)?;
                self.text(element, property).map_err(Stop::unset)?
            }
        };
        strings(text, budget)
    }

    // A reflected enumeration value denotes the corresponding member
    // feature of the property's standard library datatype.
    fn reflected_enumerator(
        &self,
        element: Handle,
        feature: Handle,
        property: Field,
        budget: &mut Budget,
    ) -> Answer<Sequence> {
        let Some(index) = self.enumerator(element, property)? else {
            return Ok(Vec::new());
        };
        let (literals, _) =
            interchange::enumeration(self.kind(element)?, property).ok_or(Stop::Unsupported)?;
        let types = self.complete_types(feature)?;
        let [datatype] = types.as_slice() else {
            return Err(Error::Pending.into());
        };
        if !self.in_language_library(*datatype)? || self.kind(*datatype)? != Kind::DataType {
            return Err(Stop::Unsupported);
        }
        let members = self.links(*datatype, LinkProperty::OwnedMember(Kind::OwningMembership))?;
        budget.spend(members.len())?;
        let mut found = None;
        for member in members {
            if self.declared_name(member)? == Some(literals[index])
                && self.kind(member)?.is_a(Kind::Feature)
                && found.replace(member).is_some()
            {
                return Err(Error::Pending.into());
            }
        }
        Ok(vec![Literal::Element(found.ok_or(Error::Pending)?)])
    }
}

fn strings(
    values: impl IntoIterator<Item = impl Into<String> + AsRef<str>>,
    budget: &mut Budget,
) -> Answer<Sequence> {
    values
        .into_iter()
        .map(|text| {
            budget.spend(text.as_ref().len() + 1)?;
            Ok(Literal::String(text.into()))
        })
        .collect()
}
