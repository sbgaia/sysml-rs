//! From a feature to the connectors that end at it, the other direction of
//! [LinkProperty::RelatedFeature].
use super::super::{Batch, LinkProperty};
use crate::sources::SourceRole;
use crate::{Error, Handle, Kind, Result};

impl Batch {
    /// The connectors that the model states at this feature, in the order of
    /// the text: connections, interfaces, bindings, flows and successions. An
    /// end can be a path that leads to the feature, and it can use the name of
    /// one that this feature redefines. A flow also ends at what it takes and
    /// gives. Pending if an end without a target could be this feature.
    pub fn attached_connectors(&self, feature: Handle) -> Result<Vec<Handle>> {
        match self.connectors_at(&self.all_redefined_features(feature)?)? {
            (found, false) => Ok(found),
            _ => Err(Error::Pending),
        }
    }

    /// The connectors that end at this feature whatever a missing name is.
    pub fn known_attached_connectors(&self, feature: Handle) -> Result<Vec<Handle>> {
        let names = self.known_all_redefined_features(feature)?;
        Ok(self.connectors_at(&names)?.0)
    }

    // Also whether another connector has an end that is not known.
    fn connectors_at(&self, names: &[Handle]) -> Result<(Vec<Handle>, bool)> {
        use LinkProperty::{RelatedFeature, SourceOutputFeature, TargetInputFeature};
        let (mut found, mut open) = (Vec::new(), false);
        for h in self.of_kind(Kind::Connector) {
            let stated = |i: usize| self.documents[i].source.role == SourceRole::Model;
            if self.is_generated(h)? || !self.containing_document(h)?.is_some_and(stated) {
                continue;
            }
            let ends = [RelatedFeature, SourceOutputFeature, TargetInputFeature];
            let count = if self.kind(h)?.is_a(Kind::Flow) { 3 } else { 1 };
            let (mut attached, mut unknown) = (false, false);
            for &property in &ends[..count] {
                let targets = match self.links(h, property) {
                    Err(Error::Pending) => {
                        unknown = true;
                        self.known_links(h, property)?
                    }
                    targets => targets?,
                };
                unknown |= self.has_unresolved() && self.open_answer(h, property)?;
                for end in targets {
                    // A flow redefines what it takes and gives.
                    let named = match property {
                        RelatedFeature => vec![self.feature_target(end)?],
                        _ => self.owned_redefinition_targets(end).collect(),
                    };
                    unknown |= named.contains(&None);
                    attached |= named.iter().flatten().any(|h| names.contains(h));
                }
            }
            if attached {
                found.push(h);
            }
            open |= unknown && !attached;
        }
        Ok((found, open))
    }
}
