//! Applicability is determined by the reflective metaclass of each target.
//! Metadata body constraints follow owned features, excluding value arguments.
use super::{known, parents::Members, Checks, Code, Error, Field, Handle, Kind, Result, Severity};
use sysml_semantics::batch::{queries::reflective_metaclass, LinkProperty};

impl Checks<'_> {
    pub(super) fn metadata_annotation(
        &mut self,
        metadata: Handle,
        inherited: Option<&Members>,
    ) -> Result<()> {
        let b = self.batch;
        let code = Code::MetadataFeatureAnnotatedElement;
        let Some(base) = b.standard_target(&["Metaobjects", "Metaobject", "annotatedElement"])?
        else {
            return Ok(());
        };
        let Some(inherited) = inherited.filter(|_| !b.open_generals(metadata)) else {
            return self.undecided(
                metadata,
                code,
                "The inherited metadata features are unresolved.",
            );
        };

        // A specialization without a typing still constrains the annotation.
        // Only owned typings contribute, never the base feature's inherited type.
        let mut constrained = false;
        let mut pending = false;
        // The types of each feature that an unresolved name can turn into a
        // declaration of the annotated element.
        let mut possible = Vec::new();
        let mut types = Vec::new();
        for id in b
            .related_children(metadata, false)
            .chain(inherited.iter().map(|&(id, _)| id))
        {
            let member = b.node(id)?;
            if !member.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(feature) = member.target else {
                continue;
            };
            if feature == base {
                continue;
            }
            let declares = match known(b.specializes_type(feature, base))? {
                Some(true) => true,
                Some(false) => continue,
                None => false,
            };
            // An import inherited through a namespace need not be a feature
            // of a supertype of this metadata.
            let Some(owner) = member.parent else {
                continue;
            };
            if !b.specializes(metadata, owner)? {
                continue;
            }
            constrained |= declares;
            let mut own = Vec::new();
            for typing in b.links(
                feature,
                LinkProperty::OwnedRelationship(Kind::FeatureTyping),
            )? {
                let target = b.node(typing)?.target;
                pending |= target.is_none();
                own.extend(target);
            }
            // Without an own typing its types are those of the features it
            // subsets, which an unresolved name leaves open.
            if own.is_empty() {
                pending |= known(b.complete_types(feature))?.is_none();
            }
            if declares {
                types.extend(own);
            } else {
                possible.push(own);
            }
        }
        if !constrained && possible.is_empty() {
            return Ok(());
        }

        for target in b.annotated_elements(metadata) {
            let class = match target {
                Some(element) => reflective_metaclass(b, b.kind(element)?)?,
                None => None,
            };
            let Some(class) = class else {
                self.undecided(
                    metadata,
                    code,
                    "The annotated element or its library metaclass is unresolved.",
                )?;
                continue;
            };
            let applies = |types: &[Handle]| -> Result<bool> {
                for &ty in types {
                    if b.specializes(class, ty)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            };
            if applies(&types)? {
                continue;
            }
            // Without a known declaration each possible one must allow the
            // element, because any of them can turn out to be the only one.
            if !constrained {
                let mut all = true;
                for own in &possible {
                    all &= applies(own)?;
                }
                if all {
                    continue;
                }
            }
            if pending || !possible.is_empty() || b.open_generals(class) {
                self.undecided(metadata, code, "The allowed metaclasses are unresolved.")?;
            } else {
                self.error(
                    metadata,
                    code,
                    format!("This metadata does not apply to {}.", b.name(class)?),
                )?;
            }
        }
        Ok(())
    }

    // Semantic metadata makes what it annotates a kind of its baseType. The
    // name of a feature without a value stands for the feature, which no cast
    // turns into its metaobject (KerML 8.4.4.9.8). The author meant `meta`.
    pub(super) fn metadata_base_type(&mut self, metadata: Handle) -> Result<()> {
        let b = self.batch;
        let Some((semantic, role)) = b.semantic_metadata()? else {
            return Ok(());
        };
        if b.annotated_type(metadata)?.is_none() || !b.specializes(metadata, semantic)? {
            return Ok(());
        }
        let Some(Some(value)) = known(b.metadata_value(metadata, role))? else {
            return Ok(());
        };
        if b.scalar_text(value, Field::Operator) != Some("as") {
            return Ok(());
        }
        let operand = known(b.arguments(value))?.and_then(|all| all.first().copied());
        let Some(operand) = operand.filter(|&h| b.kind(h) == Ok(Kind::FeatureReferenceExpression))
        else {
            return Ok(());
        };
        let Some(Some(named)) = known(b.feature_referent(operand))? else {
            return Ok(());
        };
        let Some(types) = self.final_types(named)? else {
            return Ok(());
        };
        let reflective = |&t: &Handle| b.kind(t).is_ok_and(|kind| kind.is_a(Kind::Metaclass));
        if b.owned_feature_value(named)?.is_some() || types.iter().any(reflective) {
            return Ok(());
        }
        self.report(
            metadata,
            Code::MetadataFeatureBaseType,
            Severity::Warning,
            "This metadata adds no base type: its baseType is written with 'as' and has no value. \
             Write 'meta' there, or specialize the base type yourself.",
        )
    }

    pub(super) fn metadata_body(&mut self, metadata: Handle) -> Result<()> {
        let b = self.batch;
        let owned = LinkProperty::OwnedMember(Kind::FeatureMembership);
        let mut stack = b.links(metadata, owned)?;
        stack.reverse();
        while let Some(feature) = stack.pop() {
            self.body_feature(feature)?;
            stack.extend(b.links(feature, owned)?.into_iter().rev());
        }
        Ok(())
    }

    fn body_feature(&mut self, feature: Handle) -> Result<()> {
        let b = self.batch;
        let code = Code::MetadataFeatureBody;
        let redefinitions =
            b.links(feature, LinkProperty::OwnedRelationship(Kind::Redefinition))?;
        if b.declared_name(feature)?.is_some() || b.declared_short_name(feature)?.is_some() {
            self.error(
                feature,
                code,
                "A metadata body feature must have no declared name or short name.",
            )?;
        } else if let [edge] = redefinitions[..] {
            let target = b.node(edge)?.target;
            if let Some(target) = target {
                let owner = b.owning_type(feature)?.ok_or(Error::Missing)?;
                match b.owning_type(target)? {
                    Some(t) if b.specializes(owner, t)? => (),
                    Some(_) if !b.is_completed(owner)? => self.undecided(
                        feature,
                        code,
                        "Not all inherited features of this metadata are known.",
                    )?,
                    _ => self.error(
                        feature,
                        code,
                        "Redefine a feature of the owning type in this metadata body.",
                    )?,
                }
            } else {
                self.undecided(feature, code, "The redefined feature is unresolved.")?;
            }
        } else {
            self.error(
                feature,
                code,
                "A metadata body feature must redefine exactly one feature.",
            )?;
        }

        for &id in b.children(feature)? {
            let value = b.node(id)?;
            if value.kind != Kind::FeatureValue {
                continue;
            }
            let evaluable = value
                .target
                .ok_or(Error::Pending)
                .and_then(|expr| b.is_model_level_evaluable(expr));
            self.decide(
                id,
                code,
                evaluable,
                "A metadata body value must be evaluable at model level.",
                "The metadata value's evaluability is unresolved.",
            )?;
        }
        Ok(())
    }
}
