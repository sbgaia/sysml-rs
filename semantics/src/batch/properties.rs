//! Metadata evaluation and language bindings share these property selectors.
//! Array indices can change between versions.
#[rustfmt::skip]
mod selectors;
pub use selectors::{BOOLEANS, ENUMERATIONS, READS, TEXTS};

use super::{memberships::Walks, structure::Side, Batch, Field, LinkProperty};
use crate::{Handle, Kind, Result};

enum Selection {
    Direct(LinkProperty),
    StoredEnd(Field, Side),
    SelectByKind(LinkProperty, Kind),
    FirstOfKind(LinkProperty, Kind),
}

pub struct LinkRead(Kind, &'static str, Selection);

impl LinkRead {
    #[doc(hidden)]
    pub fn find(owner: Kind, name: &str) -> Option<&'static Self> {
        READS.iter().find(|read| read.0 == owner && read.1 == name)
    }

    /// The immediate containment opposites that become empty when an
    /// implicit element is retired. Derived owners require an active element.
    pub fn is_owner_link(&self) -> bool {
        use LinkProperty::{Owner, OwningRelatedElement, OwningRelationship};
        matches!(
            self.2,
            Selection::Direct(
                Owner
                    | OwningRelationship(Kind::Relationship)
                    | OwningRelatedElement(Kind::Element)
            )
        )
    }

    pub(super) fn is_stored_end(&self) -> bool {
        matches!(self.2, Selection::StoredEnd(..))
    }

    pub(super) fn source(&self) -> LinkProperty {
        match self.2 {
            Selection::StoredEnd(field, _) => LinkProperty::End(field),
            Selection::Direct(source)
            | Selection::SelectByKind(source, _)
            | Selection::FirstOfKind(source, _) => source,
        }
    }

    /// Projections of effective types and specializations can depend on
    /// inferred relationships, including omitted succession references.
    pub fn includes_inferred_links(&self) -> bool {
        matches!(
            self.source(),
            LinkProperty::FeatureTypes
                | LinkProperty::PayloadType
                | LinkProperty::OwnedReferenceSubsetting
                | LinkProperty::OwnedRelationship(Kind::Specialization | Kind::Subsetting)
        )
    }

    /// Whether an editable client can retry this selector after completion.
    /// Classify the underlying property once, including narrowed projections.
    pub fn may_require_completion(&self) -> bool {
        use LinkProperty::*;
        match self.source() {
            DirectedFeature | Input | Output | InheritedMembership | InheritedFeature
            | ExposedElement | SatisfyingFeature | SourceOutputFeature | TargetInputFeature
            | DefaultFeaturingType | RelatedElement | RelatedFeature | SourceFeature
            | TargetFeature | TransitionTarget | RelatedType | SourceType | TargetType
            | FeaturingTypes | CrossFeature | OwnedCrossSubsetting | Argument | ActorParameter
            | SubjectParameter | StakeholderParameter | ObjectiveRequirement | FramedConcern
            | ResultExpression | ViewpointStakeholder | ViewRendering | VerifiedRequirement => true,
            EndFeature | Feature | FeatureMembership => true,
            ImportedMembership => true,
            OwnedRelationship(Kind::Redefinition | Kind::TypeFeaturing) => true,
            _ => self.includes_inferred_links(),
        }
    }

    /// Complete the semantic inputs of a pending property read.
    pub fn complete_for(&self, batch: &mut impl AsMut<Batch>, receiver: Handle) -> Result<()> {
        let batch = batch.as_mut();
        batch.session.store.narrow(receiver, self.0)?;
        if matches!(
            self.source(),
            // The membership walk follows explicit and planned generals,
            // including the terminal features of generated subsetting chains.
            LinkProperty::FeatureTypes
                | LinkProperty::InheritedMembership
                | LinkProperty::InheritedFeature
                | LinkProperty::Feature
                | LinkProperty::FeatureMembership
                | LinkProperty::EndFeature
                | LinkProperty::DirectedFeature
                | LinkProperty::Input
                | LinkProperty::Output
                | LinkProperty::ActorParameter
                | LinkProperty::StakeholderParameter
                | LinkProperty::SubjectParameter
                | LinkProperty::ObjectiveRequirement
                | LinkProperty::FramedConcern
                | LinkProperty::ResultExpression
        ) || (matches!(
            self.source(),
            LinkProperty::OwnedRelationship(Kind::Specialization)
        ) && batch.kind(receiver)?.is_a(Kind::Classifier))
        {
            batch.complete_memberships(receiver)
        } else if matches!(self.source(), LinkProperty::FeaturingTypes) {
            batch.complete_body(receiver)
        } else {
            batch.complete()
        }
    }

    /// Effective type queries include implicit roles and expression results.
    /// A single declared typing with no other inputs is already available.
    pub fn needs_type_completion(
        &self,
        batch: &impl AsRef<Batch>,
        receiver: Handle,
    ) -> Result<bool> {
        let batch = batch.as_ref();
        let item = batch.session.store.narrow(receiver, self.0)?;
        // An edited graph shows its stored relationships until it is bound.
        let open = batch.is_bound() && !batch.installed(receiver);
        match self.source() {
            LinkProperty::OwnedRelationship(Kind::Redefinition) => {
                return Ok(open && batch.redefinition_planned(receiver)?);
            }
            LinkProperty::OwnedRelationship(
                Kind::Specialization | Kind::Subsetting | Kind::TypeFeaturing,
            ) if open && item.kind.is_a(Kind::Feature) => return Ok(true),
            LinkProperty::Feature
            | LinkProperty::FeatureMembership
            | LinkProperty::EndFeature
            | LinkProperty::DirectedFeature
            | LinkProperty::Input
            | LinkProperty::Output => return Ok(open),
            LinkProperty::ImportedMembership => {
                return Ok(batch.is_bound()
                    && !batch.is_expanded()
                    && batch.imports_implied(receiver)?);
            }
            _ => {}
        }
        if batch.installed(receiver) || !self.includes_inferred_links() {
            return Ok(false);
        }
        let feature = match self.source() {
            LinkProperty::OwnedRelationship(Kind::Specialization)
                if item.kind.is_a(Kind::Classifier) =>
            {
                return Ok(true)
            }
            LinkProperty::OwnedReferenceSubsetting
            | LinkProperty::OwnedRelationship(Kind::Specialization | Kind::Subsetting) => {
                return Ok(batch.omitted_succession_reference(receiver)?.is_some());
            }
            LinkProperty::PayloadType => {
                let Some(payload) = batch.flow_payload(receiver) else {
                    return Ok(false);
                };
                payload
            }
            _ => receiver,
        };
        let nodes = batch.session.store.nodes();
        let item = &nodes[feature.slot()];
        let mut generals = batch.owned_relationships(feature, Kind::Specialization);
        let Some(id) = generals.next() else {
            return Ok(true);
        };
        let edge = &nodes[id.slot()];
        let declared = edge.kind.is_a(Kind::FeatureTyping)
            && edge.target.is_some()
            && generals.next().is_none()
            && !item.children.iter().any(|id| {
                let kind = nodes[id.slot()].kind;
                kind == Kind::FeatureChaining || kind.is_a(Kind::Conjugation)
            })
            && !item.is_end
            && !item.kind.is_a(Kind::InstantiationExpression)
            && !batch.session.role_redefinitions.contains_key(&feature)
            && !item
                .parent
                .is_some_and(|m| nodes[m.slot()].kind == Kind::VariantMembership);
        Ok(!declared)
    }

    #[doc(hidden)]
    pub fn containment(&self) -> bool {
        use LinkProperty::*;
        matches!(
            self.source(),
            OwningRelationship(_)
                | OwningRelatedElement(_)
                | OwningSource(_)
                | Owner
                | OwningType
                | OwningNamespace
                | OwnedRelationship(_)
                | OwnedRelatedElement
                | OwnedElement
                | OwnedConjugator
                | OwnedPortConjugator
                | OwnedMember(_)
                | MemberOf(_)
        )
    }

    /// Read at most one result. Multiple matches are a cardinality error.
    pub fn single(&self, batch: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        let batch = batch.as_ref();
        if let Selection::StoredEnd(_, side) = self.2 {
            let item = batch.session.store.narrow(receiver, self.0)?;
            return Ok(side.stored(item));
        }
        match self.read(batch, receiver)?.as_slice() {
            [] => Ok(None),
            [value] => Ok(Some(*value)),
            _ => Err(crate::Error::Duplicate),
        }
    }

    pub fn read(&self, batch: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        let batch = batch.as_ref();
        batch.session.store.narrow(receiver, self.0)?;
        self.select(batch, batch.links(receiver, self.source())?)
    }

    /// Read one of many properties of the element that `walks` is for.
    #[doc(hidden)]
    pub fn read_from(&self, batch: &Batch, receiver: Handle, walks: &Walks) -> Result<Vec<Handle>> {
        self.select(batch, batch.links_from(receiver, self.source(), walks)?)
    }

    /// Narrow the values of the underlying property to those of this one.
    pub(super) fn select(&self, batch: &Batch, mut results: Vec<Handle>) -> Result<Vec<Handle>> {
        use Selection::*;
        let expected = match self.2 {
            Direct(_) | StoredEnd(..) => return Ok(results),
            SelectByKind(_, expected) | FirstOfKind(_, expected) => expected,
        };
        results.retain(|h| batch.session.store.nodes()[h.slot()].kind.is_a(expected));
        if matches!(self.2, FirstOfKind(..)) {
            results.truncate(1);
        }
        Ok(results)
    }
}
