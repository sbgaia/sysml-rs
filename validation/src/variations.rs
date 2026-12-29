//! A variant is an owning member. It does not contribute an owned
//! feature membership to its enclosing variation.
use super::{Batch, Checks, Code, Field, Handle, Kind, Result};

fn variation(b: &Batch, h: Handle) -> bool {
    h.slot() < b.explicit_count() && b.flag(h, Field::IsVariation)
}

impl Checks<'_> {
    pub(super) fn variant(&mut self, membership: Handle) -> Result<()> {
        let b = self.batch;
        if let Some(owner) = b.parent(membership)? {
            let kind = b.kind(owner)?;
            if (kind.is_a(Kind::Definition) || kind.is_a(Kind::Usage)) && variation(b, owner) {
                return Ok(());
            }
        }
        self.error(
            membership,
            Code::VariantMembershipOwningNamespace,
            "A variant requires a variation definition or usage as its owner.",
        )
    }

    pub(super) fn variation(&mut self, owner: Handle, kind: Kind) -> Result<()> {
        use Code::*;
        let b = self.batch;
        if !variation(b, owner) {
            if kind.is_a(Kind::EnumerationDefinition) {
                self.error(
                    owner,
                    EnumerationDefinitionIsVariation,
                    "An enumeration definition must be a variation.",
                )?;
            }
            return Ok(());
        }
        let definition = kind.is_a(Kind::Definition);
        let (abstract_flag, membership, specialization) = if definition {
            (
                DefinitionVariationIsAbstract,
                DefinitionVariationOwnedFeatureMembership,
                DefinitionVariationSpecialization,
            )
        } else {
            (
                UsageVariationIsAbstract,
                UsageVariationOwnedFeatureMembership,
                UsageVariationSpecialization,
            )
        };
        if !b.flag(owner, Field::IsAbstract) {
            self.error(owner, abstract_flag, "A variation must be abstract.")?;
        }
        for &id in b.children(owner)? {
            let edge = b.node(id)?;
            if edge.owned_as_related {
                continue;
            }
            if edge.kind.is_a(Kind::FeatureMembership) {
                self.error(
                    id,
                    membership,
                    "A variation cannot own a feature membership.",
                )?;
            }
            if !edge.kind.is_a(Kind::Specialization) || edge.source != Some(owner) {
                continue;
            }
            // The specific end identifies the owner. The prohibition against
            // specializing another variation concerns the general end.
            let Some(general) = edge.target else {
                self.undecided(
                    id,
                    specialization,
                    "The general of this variation is unresolved.",
                )?;
                continue;
            };
            let general_kind = b.kind(general)?;
            if (general_kind.is_a(Kind::Definition)
                || !definition && general_kind.is_a(Kind::Usage))
                && variation(b, general)
            {
                self.error(
                    id,
                    specialization,
                    "A variation cannot specialize another variation.",
                )?;
            }
        }
        Ok(())
    }
}
