//! Attributes restrict their complete feature set. Ports restrict only
//! directly nested usages, and may compose other ports.
use super::{parents::Members, Batch, Checks, Code, Field, Handle, Kind, Result};

fn composite(b: &Batch, h: Handle) -> bool {
    h.slot() < b.explicit_count() && b.flag(h, Field::IsComposite)
}

impl Checks<'_> {
    pub(super) fn composition(
        &mut self,
        h: Handle,
        kind: Kind,
        inherited: Option<&Members>,
    ) -> Result<()> {
        let b = self.batch;
        if h.slot() < b.explicit_count()
            && kind.is_a(Kind::ConnectionDefinition)
            && !b.flag(h, Field::IsSufficient)
        {
            self.error(
                h,
                Code::ConnectionDefinitionIsSufficient,
                "A connection definition must be sufficient.",
            )?;
        }
        if composite(b, h) {
            if kind.is_a(Kind::Usage) {
                self.referential(h)?;
            }
            for (base, code) in [
                (
                    Kind::EventOccurrenceUsage,
                    Code::EventOccurrenceUsageIsReference,
                ),
                (Kind::ReferenceUsage, Code::ReferenceUsageIsReference),
            ] {
                if kind.is_a(base) {
                    self.error(h, code, "This usage must be referential.")?;
                }
            }
        }
        if kind.is_a(Kind::AttributeDefinition) {
            self.attribute_features(h, Code::AttributeDefinitionFeatures, inherited)?;
        }
        if kind.is_a(Kind::AttributeUsage) {
            if composite(self.batch, h) {
                self.error(
                    h,
                    Code::AttributeUsageIsReference,
                    "An attribute usage cannot be composite.",
                )?;
            }
            self.attribute_features(h, Code::AttributeUsageFeatures, inherited)?;
        }
        if kind.is_a(Kind::PortDefinition) {
            self.port_definition(h, kind.is_a(Kind::ConjugatedPortDefinition))?;
            self.nested_usages(h, Code::PortDefinitionOwnedUsagesNotComposite)?;
        }
        if kind.is_a(Kind::PortUsage) {
            if composite(b, h) {
                let owner = b.owning_type(h)?.map(|t| b.kind(t)).transpose()?;
                if !owner.is_some_and(|k| k.is_a(Kind::PortDefinition) || k.is_a(Kind::PortUsage)) {
                    self.error(
                        h,
                        Code::PortUsageIsReference,
                        "A composite port must be owned by a port definition or port usage.",
                    )?;
                }
            }
            self.nested_usages(h, Code::PortUsageNestedUsagesNotComposite)?;
        }
        Ok(())
    }

    fn referential(&mut self, usage: Handle) -> Result<()> {
        let b = self.batch;
        if b.scalar_text(usage, Field::Direction).is_none() && !b.is_end(usage)? {
            // An owning type guarantees a domain, including for variables
            // featured by a snapshot that has yet to be constructed.
            if b.owning_type(usage)?.is_some() {
                return Ok(());
            }
            let mut types = Vec::new();
            let complete =
                sysml_semantics::batch::queries::Featuring::new(b)?.collect(usage, &mut types)?;
            if !types.is_empty() {
                return Ok(());
            }
            if !complete {
                return self.undecided(
                    usage,
                    Code::UsageIsReferential,
                    "The featuring types of this usage are unresolved.",
                );
            }
        }
        self.error(
            usage,
            Code::UsageIsReferential,
            "A directed usage, an end or a usage without a featuring type must be referential.",
        )
    }

    fn nested_usages(&mut self, port: Handle, code: Code) -> Result<()> {
        let b = self.batch;
        for &id in b.children(port)? {
            let edge = b.node(id)?;
            if edge.owned_as_related || !edge.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(member) = edge.target else {
                continue;
            };
            let kind = b.kind(member)?;
            if kind.is_a(Kind::Usage) && !kind.is_a(Kind::PortUsage) && composite(b, member) {
                let message = if code == Code::PortDefinitionOwnedUsagesNotComposite {
                    "Make this non-port usage inside the port definition referential."
                } else {
                    "Make this non-port usage inside the port referential."
                };
                self.error(member, code, message)?;
            }
        }
        Ok(())
    }

    fn attribute_features(
        &mut self,
        h: Handle,
        code: Code,
        inherited: Option<&Members>,
    ) -> Result<()> {
        let b = self.batch;
        let mut invalid = false;
        for &id in b.children(h)? {
            let edge = b.node(id)?;
            if edge.owned_as_related || !edge.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            if let Some(feature) = edge.target.filter(|t| composite(b, *t)) {
                invalid = true;
                self.error(
                    feature,
                    code,
                    "Everything in an attribute is a reference. Write 'ref' before this usage.",
                )?;
            }
        }
        if invalid {
            return Ok(());
        }
        let Some(members) = inherited else {
            return self.undecided(
                h,
                code,
                "The inherited features of this attribute are unresolved.",
            );
        };
        let attribute = |h| -> Result<bool> {
            let kind = b.kind(h)?;
            Ok(kind.is_a(Kind::AttributeDefinition) || kind.is_a(Kind::AttributeUsage))
        };
        for &(id, target) in members {
            if !composite(b, target) || !b.kind(id)?.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(declaring) = b.parent(id)? else {
                continue;
            };
            // The finding is at the attribute that owns the feature, or else
            // at the first that inherits it.
            let mut nearer = attribute(declaring)?;
            for general in b.inheritance_generals(h)? {
                nearer |= attribute(general)? && b.specializes(general, declaring)?;
            }
            if !nearer && b.specializes(h, declaring)? {
                return self.error(h, code, "This attribute inherits a composite feature.");
            }
        }
        if self.parents.incomplete_names.contains(&h) {
            return self.undecided(
                h,
                code,
                "An unresolved name can add an inherited feature to this attribute.",
            );
        }
        Ok(())
    }

    fn port_definition(&mut self, port: Handle, conjugated: bool) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let mut count = 0;
        let mut conjugator = None;
        for &id in b.children(port)? {
            let edge = b.node(id)?;
            if edge.owned_as_related {
                continue;
            }
            if edge.kind.is_a(Kind::OwningMembership) {
                if let Some(item) = edge.target {
                    if b.kind(item)?.is_a(Kind::ConjugatedPortDefinition) {
                        count += 1;
                    }
                }
            } else if conjugator.is_none() && edge.kind.is_a(Kind::Conjugation) {
                conjugator = Some((id, edge));
            }
        }
        if !conjugated {
            if count != 1 {
                self.error(
                    port,
                    PortDefinitionConjugatedPortDefinition,
                    "A port definition requires exactly one conjugated port definition.",
                )?;
            }
            return Ok(());
        }
        if count != 0 {
            self.error(
                port,
                ConjugatedPortDefinitionConjugatedPortDefinitionIsEmpty,
                "A conjugated port definition cannot own a conjugated port definition.",
            )?;
        }
        // Compare the containing namespace with the original end of
        // the owned PortConjugation, even after moving a conjugate.
        let owner = b.owner_through(port, Kind::OwningMembership, Kind::PortDefinition);
        let conjugator = conjugator.filter(|(_, n)| n.kind.is_a(Kind::PortConjugation));
        let original = conjugator.and_then(|(_, n)| n.target);
        // Only a lexical reference can still supply an absent required end.
        if owner.is_some()
            && original.is_none()
            && conjugator.is_some_and(|(id, _)| {
                b.references().iter().any(|site| {
                    site.owner == id
                        && matches!(
                            site.field,
                            Field::OriginalType | Field::OriginalPortDefinition
                        )
                        && site.target.is_none()
                })
            })
        {
            return self.undecided(
                port,
                ConjugatedPortDefinitionOriginalPortDefinition,
                "The original port of the conjugation is unresolved.",
            );
        }
        if owner.is_none() || original != owner {
            self.error(
                port,
                ConjugatedPortDefinitionOriginalPortDefinition,
                "The port conjugation must point to the enclosing port definition.",
            )?;
        }
        Ok(())
    }
}
