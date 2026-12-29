//! Direct feature constraints, including on generated subsettings. A pending
//! condition matters only when it can change an implication's result.
use super::{known, types::Arity, Batch, Checks, Code, Error, Field, Handle, Kind, Result};

// The input of `a.b` holds a feature that redefines b, also where b is an end
// (KerML 8.3.4.8.4). It is the only redefining feature that need not be one.
fn chain_target(b: &Batch, feature: Handle) -> Result<bool> {
    let Some(input) = b.owning_type(feature)? else {
        return Ok(false);
    };
    match b.owning_type(input)? {
        Some(e) if b.kind(e)? == Kind::FeatureChainExpression => {
            Ok(b.source_target_feature(e)? == Some(feature))
        }
        _ => Ok(false),
    }
}

impl Checks<'_> {
    pub(super) fn end_feature_member(&mut self, edge: Handle) -> Result<()> {
        let code = Code::EndFeatureMembershipIsEnd;
        match self.batch.node(edge)?.target {
            Some(feature) if !self.batch.is_end(feature)? => self.error(
                feature,
                code,
                "The member of this end membership must be an end feature.",
            ),
            None => self.undecided(edge, code, "The end membership has no resolved member."),
            _ => Ok(()),
        }
    }

    pub(super) fn feature(&mut self, owner: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        if owner.slot() < b.explicit_count() {
            self.feature_flags(owner)?;
            // An unresolved name can imply a redefinition without a known
            // target. Generated features fit theirs by construction.
            if b.open_redefinitions(owner) {
                self.preserved_properties(owner, Some(owner), None)?;
                self.open_direction(owner)?;
            }
        }
        if b.is_end(owner)? {
            self.end_multiplicity(owner)?;
        }
        let mut chains = Arity::Empty;
        let mut previous = None;
        let mut crosses = Arity::Empty;
        let mut references = Arity::Empty;
        for &id in b.children(owner)? {
            let edge = b.node(id)?;
            if edge.owned_as_related {
                continue;
            }
            match edge.kind {
                Kind::FeatureChaining => {
                    chains.add(id);
                    if let Some(prior) = previous.replace(edge.target) {
                        self.chain_link(owner, id, prior, edge.target)?;
                    }
                    match edge.target {
                        Some(t) if t == owner => self.error(
                            id,
                            FeatureChainingFeaturesNotSelf,
                            "The chain contains the feature it defines.",
                        )?,
                        // No name can refer to a feature that has none.
                        None if self.names.effective_name(owner) == Ok(None)
                            && self.names.effective_short_name(owner) == Ok(None) => {}
                        None => self.undecided(
                            id,
                            FeatureChainingFeaturesNotSelf,
                            "The chaining feature is unresolved.",
                        )?,
                        _ => {}
                    }
                }
                Kind::ReferenceSubsetting if edge.source == Some(owner) => {
                    references.add(id);
                    if let Arity::Many = references {
                        self.error(
                            id,
                            FeatureOwnedReferenceSubsetting,
                            "This feature already owns a reference subsetting.",
                        )?;
                    }
                }
                Kind::CrossSubsetting if edge.source == Some(owner) => {
                    crosses.add(id);
                    if let Arity::Many = crosses {
                        self.error(
                            id,
                            FeatureOwnedCrossSubsetting,
                            "This feature already owns a cross subsetting.",
                        )?;
                    }
                }
                Kind::FeatureValue => {
                    self.overriding_value(owner, id)?;
                    if b.boolean(id, Field::IsInitial)? {
                        self.require_variable(
                            owner,
                            id,
                            FeatureValueIsInitial,
                            "An initial value requires a variable feature.",
                        )?;
                    }
                }
                _ => {}
            }
        }
        if let Some(owned) = b.owned_cross_feature(owner)? {
            let pending = self.owned_cross(owner, owned)?;
            let selected = match crosses {
                Arity::Empty if pending || !b.is_completed(owner)? => Err(Error::Pending),
                Arity::Empty => Ok(None),
                _ => b.crossed_feature(owner),
            };
            match selected {
                Ok(Some(h)) if h == owned => (),
                Ok(_) => self.error(
                    owned,
                    FeatureCrossingSpecialization,
                    "The crossing must identify the end's own cross feature.",
                )?,
                Err(open!()) => self.undecided(
                    owned,
                    FeatureCrossingSpecialization,
                    "The end's cross feature is still unresolved.",
                )?,
                Err(e) => return Err(e),
            }
        }
        if let Arity::One(edge) = chains {
            self.error(
                edge,
                FeatureChainingFeatureNotOne,
                "A chain requires at least two features.",
            )?;
        }
        Ok(())
    }

    // A definite non-default value decides the check even if a different
    // branch of the redefinition closure is still unresolved.
    fn overriding_value(&mut self, feature: Handle, value: Handle) -> Result<()> {
        let b = self.batch;
        let mut todo = vec![feature];
        let mut visited = std::collections::HashSet::new();
        let mut pending = false;
        while let Some(h) = todo.pop() {
            if !visited.insert(h) {
                continue;
            }
            pending |= !b.body_complete(h) || b.open_redefinitions(h);
            for id in b.related_children(h, false) {
                let edge = b.node(id)?;
                if edge.kind.is_a(Kind::Redefinition) && edge.source == Some(h) {
                    pending |= edge.target.is_none();
                } else if h != feature
                    && edge.kind == Kind::FeatureValue
                    && !b.boolean(id, Field::IsDefault)?
                {
                    return self.error(
                        value,
                        Code::FeatureValueOverriding,
                        "A redefined feature already has a non-default value.",
                    );
                }
            }
            b.direct_redefinitions(h, |next| todo.push(next))?;
        }
        if pending {
            self.undecided(
                value,
                Code::FeatureValueOverriding,
                "The redefined features are incomplete.",
            )?;
        }
        Ok(())
    }

    fn variable_owner(&mut self, feature: Handle) -> Result<()> {
        let b = self.batch;
        let occurrence = match b.owning_type(feature)? {
            Some(h) => {
                let answer =
                    sysml_semantics::batch::queries::Featuring::new(b)?.occurrence_owner(h)?;
                if answer == Some(false) && !b.body_complete(h) {
                    None
                } else {
                    answer
                }
            }
            _ => Some(false),
        };
        match occurrence {
            Some(true) => Ok(()),
            Some(false) => self.error(
                feature,
                Code::FeatureIsVariable,
                "A variable feature requires an occurrence type as its owner.",
            ),
            None => self.undecided(
                feature,
                Code::FeatureIsVariable,
                "The owner's specialization of Occurrence is unresolved.",
            ),
        }
    }

    // A usage without an occurrence context projects as non-variable. A
    // negative projection during an incomplete load is not proof of an error.
    fn variable_for_validation(&self, feature: Handle) -> Result<Option<bool>> {
        let b = self.batch;
        let answer = known(b.is_variable(feature))?;
        let kind = b.kind(feature)?;
        if answer != Some(false)
            || !kind.is_a(Kind::Usage)
            || b.excludes_variability(feature)?
            || (kind.is_a(Kind::ActionUsage)
                && feature.slot() < b.explicit_count()
                && b.flag(feature, Field::IsComposite))
        {
            return Ok(answer);
        }
        let Some(owner) = b.owning_type(feature)? else {
            return Ok(answer);
        };
        let k = b.kind(owner)?;
        if !k.is_a(Kind::DataType)
            && !k.is_a(Kind::AttributeUsage)
            && (!b.body_complete(owner)
                || b.standard_target(&["Occurrences", "Occurrence"])?.is_none())
        {
            return Ok(None);
        }
        Ok(answer)
    }

    pub(super) fn require_variable(
        &mut self,
        feature: Handle,
        mark: Handle,
        code: Code,
        message: &str,
    ) -> Result<()> {
        match self.variable_for_validation(feature)? {
            Some(true) => Ok(()),
            Some(false) => self.error(mark, code, message),
            None => self.undecided(mark, code, "Whether this feature can vary is unresolved."),
        }
    }

    fn feature_flags(&mut self, h: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        // A Usage already derives variability from its occurrence owner.
        if !b.kind(h)?.is_a(Kind::Usage) && b.flag(h, Field::IsVariable) {
            self.variable_owner(h)?;
        }
        if b.flag(h, Field::IsConstant) {
            self.require_variable(
                h,
                h,
                FeatureConstantIsVariable,
                "A constant feature must also be variable.",
            )?;
        }
        if b.flag(h, Field::IsPortion) && b.is_variable(h)? {
            self.error(
                h,
                FeaturePortionNotVariable,
                "A portion cannot vary over time.",
            )?;
        }
        if !b.is_end(h)? {
            return Ok(());
        }
        if b.scalar_text(h, Field::Direction).is_some() {
            self.error(
                h,
                FeatureEndNoDirection,
                "An end feature cannot have a direction.",
            )?;
        }
        if [
            Field::IsDerived,
            Field::IsAbstract,
            Field::IsComposite,
            Field::IsPortion,
        ]
        .iter()
        .any(|&field| b.flag(h, field))
        {
            self.error(
                h,
                FeatureEndNotDerivedAbstractCompositeOrPortion,
                "An end feature cannot be derived, abstract, composite or a portion.",
            )?;
        }
        // A variable end Usage is implicitly constant.
        if !b.kind(h)?.is_a(Kind::Usage) && b.is_variable(h)? && !b.is_constant(h)? {
            self.error(
                h,
                FeatureEndIsConstant,
                "A variable end feature must be constant.",
            )?;
        }
        Ok(())
    }

    pub(super) fn subsetting(&mut self, id: Handle) -> Result<()> {
        let edge = self.batch.node(id)?;
        if edge.kind.is_a(Kind::Redefinition) {
            self.preserved_end(id, edge.source, edge.target)?;
        }
        self.preserved_properties(id, edge.source, edge.target)
    }

    fn preserved_end(
        &mut self,
        id: Handle,
        source: Option<Handle>,
        target: Option<Handle>,
    ) -> Result<()> {
        let b = self.batch;
        let preserves_end = match source {
            Some(s) => Some(b.is_end(s)? || chain_target(b, s)?),
            None => None,
        };
        self.preserves(
            id,
            Code::RedefinitionEndConformance,
            target.map(|t| b.is_end(t)).transpose()?,
            preserves_end,
            "This feature redefines an end, so it must be an end too.",
        )
    }

    fn preserved_properties(
        &mut self,
        id: Handle,
        source: Option<Handle>,
        target: Option<Handle>,
    ) -> Result<()> {
        use Code::*;
        let b = self.batch;
        self.preserves(
            id,
            SubsettingUniquenessConformance,
            target.map(|t| b.is_unique(t)),
            source.map(|s| b.is_unique(s)),
            "A subset of a unique feature cannot be nonunique.",
        )?;

        let constant = match target {
            Some(t) => known(b.is_constant(t))?,
            None => None,
        };
        if constant == Some(false) {
            return Ok(());
        }
        let preserves_constant = match source {
            // An end Usage is constant whenever it is variable, even
            // while its effective variability remains unresolved.
            Some(s) if b.is_end(s)? && b.kind(s)?.is_a(Kind::Usage) => Some(true),
            Some(s) if b.is_constant(s)? => Some(true),
            Some(s) => known(b.is_variable(s))?.map(|v| !v),
            None => None,
        };
        self.preserves(
            id,
            SubsettingConstantConformance,
            constant,
            preserves_constant,
            "A variable subset of a constant feature must itself be constant.",
        )
    }

    // An implied subsetting is omitted where another general supplies it
    // (KerML 8.4.2). A missing name among the subsetted features can do that.
    fn may_vanish(&self, edge: Handle) -> Result<bool> {
        let b = self.batch;
        let relation = b.node(edge)?;
        if !b.is_required(edge)? || relation.kind.is_a(Kind::Redefinition) {
            return Ok(false);
        }
        match (relation.source, relation.target) {
            (Some(source), Some(target)) => b.may_specialize(source, target),
            _ => Ok(false),
        }
    }

    fn preserves(
        &mut self,
        edge: Handle,
        code: Code,
        required: Option<bool>,
        satisfied: Option<bool>,
        message: &str,
    ) -> Result<()> {
        match (required, satisfied) {
            (Some(false), _) | (_, Some(true)) => Ok(()),
            (Some(true), Some(false)) if !self.may_vanish(edge)? => self.error(edge, code, message),
            _ => self.undecided(
                edge,
                code,
                "The subsetted or redefined feature, or one of its properties, is unresolved.",
            ),
        }
    }
}
