//! Multiple usage constraints can apply to the same reference.
use super::{Checks, Code, Handle, Kind, Result};

const RULES: [(Kind, Kind, Code); 6] = [
    (
        Kind::AssertConstraintUsage,
        Kind::ConstraintUsage,
        Code::AssertConstraintUsageReference,
    ),
    (
        Kind::EventOccurrenceUsage,
        Kind::OccurrenceUsage,
        Code::EventOccurrenceUsageReference,
    ),
    (
        Kind::ExhibitStateUsage,
        Kind::StateUsage,
        Code::ExhibitStateUsageReference,
    ),
    (
        Kind::IncludeUseCaseUsage,
        Kind::UseCaseUsage,
        Code::IncludeUseCaseUsageReference,
    ),
    (
        Kind::PerformActionUsage,
        Kind::ActionUsage,
        Code::PerformActionUsageReference,
    ),
    (
        Kind::SatisfyRequirementUsage,
        Kind::RequirementUsage,
        Code::SatisfyRequirementUsageReference,
    ),
];

impl Checks<'_> {
    pub(super) fn passed_name(&mut self, reference: Handle) -> Result<()> {
        let Some(&index) = self.passed_names.get(&reference) else {
            return Ok(());
        };
        let missing = self.batch.references()[index].supplier();
        self.undecided(
            reference,
            Code::ReferencePassesUnresolvedName,
            format!(
                "The name was found further out, but the unresolved {missing} could supply it."
            ),
        )
    }

    pub(super) fn reference_target(&mut self, usage: Handle, kind: Kind) -> Result<()> {
        if !kind.is_a(Kind::Usage) {
            return Ok(());
        }
        let b = self.batch;
        // ownedReferenceSubsetting selects the first owned relationship of
        // that kind. A missing target cannot expose a later reference.
        for &id in b.children(usage)? {
            let rel = b.node(id)?;
            if rel.owned_as_related || !rel.kind.is_a(Kind::ReferenceSubsetting) {
                continue;
            }
            let target = match rel.target {
                Some(feature) => b.feature_target(feature)?,
                None => None,
            };
            let actual = target.map(|h| b.kind(h)).transpose()?;
            for (owner, expected, code) in RULES {
                if !kind.is_a(owner) {
                    continue;
                }
                match actual {
                    Some(k) if !k.is_a(expected) => {
                        self.error(
                            id,
                            code,
                            format!(
                                "Expected {} as the reference target. Found {}.",
                                expected.name(),
                                k.name()
                            ),
                        )?;
                    }
                    None => {
                        self.undecided(
                            id,
                            code,
                            "The terminal feature of this reference is unresolved.",
                        )?;
                    }
                    _ => {}
                }
            }
            break;
        }
        Ok(())
    }
}
