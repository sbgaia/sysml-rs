//! Type constraints depend on direct ownership. A specialization may be
//! declared separately and name a specific type in a later document.
use super::{Checks, Code, Handle, Kind, Result, Severity};
use std::collections::HashSet;

pub(super) enum Arity {
    Empty,
    One(Handle),
    Many,
}

impl Arity {
    pub(super) fn add(&mut self, edge: Handle) {
        *self = match self {
            Self::Empty => Self::One(edge),
            _ => Self::Many,
        };
    }
}

impl Checks<'_> {
    // The conjugated types are collected once. Rescanning the relationships
    // of a large type for each specialization would be quadratic.
    pub(super) fn specialization(
        &mut self,
        edge: Handle,
        conjugated: &HashSet<Handle>,
    ) -> Result<()> {
        let code = Code::SpecializationSpecificNotConjugated;
        let relation = self.batch.node(edge)?;
        // A performed action is the usage itself without a reference too, so
        // naming it there is only redundant (SysML 8.3.17.14).
        let general = relation.kind != Kind::ReferenceSubsetting;
        if general && relation.source.is_some() && relation.source == relation.target {
            self.report(
                edge,
                Code::SpecializationNotSelf,
                Severity::Warning,
                "This names the element itself and says nothing. Write ':>>' for an inherited \
                 feature of the same name, or a qualified name for another element.",
            )?;
        }
        match relation.source {
            Some(specific) if conjugated.contains(&specific) => self.error(
                edge,
                code,
                "The specific type of this specialization owns a conjugation.",
            ),
            None => self.undecided(edge, code, "The specific type is unresolved."),
            _ => Ok(()),
        }
    }

    // Each constraint considers only specializations owned by the specific
    // classifier. Concrete classifier kinds can inherit several constraints.
    fn classifier_general(
        &mut self,
        edge: Handle,
        specific: Kind,
        target: Option<Handle>,
    ) -> Result<()> {
        use Code::*;
        let general = target.map(|h| self.batch.kind(h)).transpose()?;
        let mut check = |code, forbidden: Option<bool>, message: &str| match forbidden {
            Some(false) => Ok(()),
            Some(true) => self.error(edge, code, message),
            None => self.undecided(edge, code, "The general classifier is unresolved."),
        };
        if specific.is_a(Kind::Class) {
            let forbidden = general.map(|g| {
                g.is_a(Kind::DataType)
                    || (g.is_a(Kind::Association) && !specific.is_a(Kind::Association))
            });
            check(
                ClassSpecialization,
                forbidden,
                "This class cannot specialize the selected data type or association.",
            )?;
        }
        if specific.is_a(Kind::DataType) {
            check(
                DataTypeSpecialization,
                general.map(|g| g.is_a(Kind::Class) || g.is_a(Kind::Association)),
                "A data type cannot specialize a class or an association.",
            )?;
        }
        if specific.is_a(Kind::Behavior) {
            check(
                BehaviorSpecialization,
                general.map(|g| g.is_a(Kind::Structure)),
                "A behavior cannot specialize a structure.",
            )?;
        }
        if specific.is_a(Kind::Structure) {
            check(
                StructureSpecialization,
                general.map(|g| g.is_a(Kind::Behavior)),
                "A structure cannot specialize a behavior.",
            )?;
        }
        Ok(())
    }

    pub(super) fn type_relationships(&mut self, owner: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let kind = b.kind(owner)?;
        let mut conjugators = Arity::Empty;
        let mut multiplicities = Arity::Empty;
        let mut differences = Arity::Empty;
        let mut intersections = Arity::Empty;
        let mut unions = Arity::Empty;
        for &id in b.children(owner)? {
            let edge = b.node(id)?;
            if edge.owned_as_related {
                continue;
            }
            if kind.is_a(Kind::Classifier)
                && edge.kind.is_a(Kind::Specialization)
                && edge.source == Some(owner)
            {
                self.classifier_general(id, kind, edge.target)?;
                continue;
            }
            if edge.kind.is_a(Kind::Conjugation) {
                conjugators.add(id);
                continue;
            }
            if edge.kind.is_a(Kind::OwningMembership) {
                let Some(item) = edge.target else { continue };
                if !b.kind(item)?.is_a(Kind::Multiplicity) {
                    continue;
                }
                // Type::multiplicity selects only the first owned multiplicity.
                if let Arity::Empty = multiplicities {
                    self.multiplicity_domain(owner, kind, item)?;
                }
                multiplicities.add(item);
                if let Arity::Many = multiplicities {
                    self.error(
                        item,
                        TypeOwnedMultiplicity,
                        "This type already owns a multiplicity.",
                    )?;
                }
                continue;
            }

            let (operands, code) = match edge.kind {
                Kind::Differencing => (&mut differences, TypeDifferencingTypesNotSelf),
                Kind::Intersecting => (&mut intersections, TypeIntersectingTypesNotSelf),
                Kind::Unioning => (&mut unions, TypeUnioningTypesNotSelf),
                _ => continue,
            };
            // An unbound operand still contributes one owned relationship.
            operands.add(id);
            match edge.target {
                Some(target) if target == owner => {
                    self.error(id, code, "The operand refers to the type it defines.")?
                }
                None => self.undecided(id, code, "The operand type is unresolved.")?,
                _ => {}
            }
        }
        self.type_default(owner, kind, !matches!(conjugators, Arity::Empty))?;
        if let Arity::Many = conjugators {
            self.error(
                owner,
                TypeAtMostOneConjugator,
                "This type owns multiple conjugations.",
            )?;
        }
        for (arity, code) in [
            (differences, TypeOwnedDifferencingNotOne),
            (intersections, TypeOwnedIntersectingNotOne),
            (unions, TypeOwnedUnioningNotOne),
        ] {
            if let Arity::One(edge) = arity {
                self.error(
                    edge,
                    code,
                    "This type operation requires at least two operands.",
                )?;
            }
        }
        Ok(())
    }
}
