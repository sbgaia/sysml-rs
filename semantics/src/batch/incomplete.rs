//! What an unresolved name can still change. The other reads take the graph
//! as it is, so that validation and evaluation decide what a gap means to
//! them. A property of the model answers through [LinkRead::answer], which
//! is pending when such a name can change the list or the derived value.
use super::{
    actions::AssignmentReferent, properties::LinkRead, structure::Side, Batch, LinkProperty, Site,
};
use crate::builder::Field;
use crate::{Error, Handle, Kind, Result};
use std::collections::HashSet;

mod attached;
mod cause;
mod known;
mod names;
pub use names::Reach;

impl LinkRead {
    /// The complete value of this property. A single end written with an
    /// unresolved name is empty, since the standard requires one there.
    pub fn answer(&self, batch: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        let batch = batch.as_ref();
        let found = match self.read(batch, receiver) {
            Err(Error::Pending) => self.settled_end(batch, receiver)?,
            found => found?,
        };
        self.require_answer(batch, receiver)?;
        Ok(found)
    }

    /// Like [LinkRead::answer], for a property with at most one value.
    pub fn answer_one(
        &self,
        batch: &impl AsRef<Batch>,
        receiver: Handle,
    ) -> Result<Option<Handle>> {
        let batch = batch.as_ref();
        let found = match self.single(batch, receiver) {
            Err(Error::Pending) => self.settled_end(batch, receiver)?.first().copied(),
            found => found?,
        };
        self.require_answer(batch, receiver)?;
        Ok(found)
    }

    fn require_answer(&self, batch: &Batch, h: Handle) -> Result<()> {
        if batch.has_unresolved() && !self.is_stored_end() && batch.open_answer(h, self.source())? {
            return Err(Error::Pending);
        }
        Ok(())
    }

    // A succession has two ends. No missing general adds another one, so
    // the end on one side does not wait for the other.
    fn settled_end(&self, batch: &Batch, h: Handle) -> Result<Vec<Handle>> {
        let field = match self.source() {
            LinkProperty::SourceFeature => Field::Source,
            LinkProperty::TargetFeature => Field::Target,
            _ => return Err(Error::Pending),
        };
        let binary = batch.kind(h)?.is_a(Kind::Succession) && batch.owned_ends(h)?.len() == 2;
        if !batch.has_unresolved() || !binary {
            return Err(Error::Pending);
        }
        batch.links(h, LinkProperty::End(field))
    }
}

impl Batch {
    /// Whether the bound model has a reference without a target.
    #[doc(hidden)]
    pub fn has_unresolved(&self) -> bool {
        self.bound && self.unresolved
    }

    /// The unresolved references written in this element, with their index
    /// in [Batch::references]. The relationship that states a name holds it.
    pub fn unresolved_references(&self, h: Handle) -> Result<Vec<(usize, &Site)>> {
        self.session.store.get(h)?;
        self.require_bound()?;
        if !self.unresolved {
            return Ok(Vec::new());
        }
        if self.containing_document(h)?.is_none() {
            return Ok(Vec::new());
        }
        let sites = self.sites_of(h);
        Ok(sites.filter(|(_, site)| site.target.is_none()).collect())
    }

    /// The features that supply the types of this one.
    pub fn answer_typing_features(&self, h: Handle) -> Result<Vec<Handle>> {
        let found = self.typing_features(h)?;
        // A crossing that is still open takes the place of the default.
        if self.has_unresolved() && (self.open_generals(h) || self.open_default(h)?) {
            return Err(Error::Pending);
        }
        Ok(found)
    }

    /// Like [Batch::is_cartesian_product], with all types known.
    pub fn answer_is_product(&self, h: Handle) -> Result<bool> {
        let found = self.is_cartesian_product(h)?;
        if self.has_unresolved() && self.open_product(h)? {
            return Err(Error::Pending);
        }
        Ok(found)
    }

    /// Like [Batch::as_cartesian_product], with all types known.
    pub fn answer_product(&self, h: Handle) -> Result<Vec<Handle>> {
        let found = self.as_cartesian_product(h)?;
        if self.has_unresolved() && self.open_product(h)? {
            return Err(Error::Pending);
        }
        Ok(found)
    }

    fn open_answer(&self, h: Handle, property: LinkProperty) -> Result<bool> {
        use LinkProperty::*;
        let nodes = self.session.store.nodes();
        let open_edge = |m: Handle| nodes[m.slot()].target.is_none();
        let open_edges = |k| self.owned_relationships(h, k).any(open_edge);
        Ok(match property {
            End(Field::Source) => self.open_end(h, Side::Source)?,
            End(Field::Target) => self.open_end(h, Side::Target)?,
            End(field) => self
                .unresolved_references(h)?
                .iter()
                .any(|(_, site)| site.field == field),
            RelatedElement | RelatedFeature | RelatedType => {
                self.open_end(h, Side::Source)? || self.open_end(h, Side::Target)?
            }
            SourceFeature | SourceType => self.open_end(h, Side::Source)?,
            TargetFeature | TargetType => self.open_end(h, Side::Target)?,
            AnnotatedElement => self.annotated_elements(h).any(|t| t.is_none()),
            ChainingFeature => open_edges(Kind::FeatureChaining),
            FeatureTarget => self.feature_target(h)?.is_none(),
            TypeOperands(k) => open_edges(k),
            FeatureReferent if self.kind(h)? == Kind::AssignmentActionUsage => {
                matches!(
                    self.assignment_referent(h)?,
                    AssignmentReferent::Unresolved(_)
                )
            }
            FeatureReferent => self.reference_member(h)?.is_some_and(open_edge),
            ReferencedElement => self.designation(h)?.is_some_and(open_edge),
            InstantiatedType => self.open_instantiation(h)?,
            Argument => {
                self.open_instantiation(h)?
                    || self.open_masks(h)?
                    || match self.instantiated_type(h)? {
                        Some(t) => self.open_inheritance(t, &[])?,
                        None => false,
                    }
            }
            FeatureTypes => self.open_types(h)?,
            PayloadType => match self.flow_payload(h) {
                Some(payload) => self.open_types(payload)?,
                None => false,
            },
            ImportedMembership => self.open_imports(h, Reach::ALL)?,
            Membership | Member => self.open_binding(h) || self.open_members(h)?,
            Feature | FeatureMembership | InheritedFeature | InheritedMembership
            | DirectedFeature | Input | Output => self.open_inheritance(h, &[])?,
            // These relate two things, so two ends of their own are all.
            EndFeature => {
                let kind = self.kind(h)?;
                let binary = [
                    Kind::Succession,
                    Kind::BindingConnector,
                    Kind::Flow,
                    Kind::FlowDefinition,
                    Kind::AllocationDefinition,
                    Kind::AllocationUsage,
                ]
                .iter()
                .any(|&k| kind.is_a(k));
                !(binary && self.owned_ends(h)?.len() > 1) && self.open_inheritance(h, &[])?
            }
            ActorParameter | StakeholderParameter | FramedConcern => {
                self.open_inheritance(h, &[])?
            }
            SubjectParameter | SatisfyingFeature => self.open_role(h, Kind::SubjectMembership)?,
            ObjectiveRequirement => self.open_role(h, Kind::ObjectiveMembership)?,
            ResultExpression => self.open_role(h, Kind::ResultExpressionMembership)?,
            ViewRendering => self.open_role(h, Kind::ViewRenderingMembership)?,
            ResultParameter => {
                self.first_owned_return(h).is_none() && self.open_inheritance(h, &[])?
            }
            VerifiedRequirement => {
                self.kind(h)?.is_a(Kind::Type)
                    && (self.open_role(h, Kind::ObjectiveMembership)?
                        || self.open_among(self.links(h, ObjectiveRequirement)?)?)
            }
            ViewpointStakeholder => {
                self.open_inheritance(h, &[])? || self.open_among(self.links(h, FramedConcern)?)?
            }
            CrossFeature => {
                self.is_end(h)?
                    && self
                        .owned_relationships(h, Kind::CrossSubsetting)
                        .next()
                        .is_none()
                    && self.open_generals(h)
            }
            IndividualDefinition => self.open_types(h)?,
            TransitionTarget => match crate::views::transition_usage::succession(self, h)? {
                Some(succession) => self.open_end(succession, Side::Target)?,
                None => false,
            },
            ExposedElement => {
                for expose in self.owned_relationships(h, Kind::Expose) {
                    if self.open_imports(expose, Reach::ALL)? {
                        return Ok(true);
                    }
                }
                self.open_inheritance(h, &[])?
            }
            // An unresolved name leaves these reads pending on their own.
            FeaturingTypes | DefaultFeaturingType | TransitionSource | SourceOutputFeature
            | TargetInputFeature | ReferencedRendering | ReferencedConstraint
            | ReferencedConcern | EventOccurrence | PerformedAction | ExhibitedState
            | UseCaseIncluded | IncludedUseCase | AssertedConstraint | SatisfiedRequirement => {
                false
            }
            // What an element contains, and the element that contains it.
            OwningRelationship(_)
            | OwningRelatedElement(_)
            | OwningSource(_)
            | Owner
            | OwningNamespace
            | OwningAnnotatedElement
            | OwningType
            | EndOwningType
            | OwnedRelationship(_)
            | OwnedRelatedElement
            | OwnedElement
            | OwnedMember(_)
            | MemberOf(_)
            | OwnedAnnotation
            | OwnedAnnotatingRelationship
            | Annotation
            | OwnedEndFeature
            | OwnedReferenceSubsetting
            | OwnedCrossSubsetting
            | OwnedConjugator
            | OwnedPortConjugator
            | OriginalPortDefinition
            | ImportedElement
            | Multiplicity
            | Bounds
            | LowerBound
            | UpperBound
            | Operand
            | TriggerAction
            | GuardExpression
            | EffectAction
            | EntryAction
            | DoAction
            | ExitAction
            | PayloadParameter
            | PayloadFeature
            | ActionArgument(_)
            | ActionInput(..)
            | LoopVariable
            | AssumedConstraint
            | RequiredConstraint
            | SatisfiedViewpoint => false,
        })
    }

    fn open_among(&self, types: Vec<Handle>) -> Result<bool> {
        for h in types {
            if self.open_inheritance(h, &[])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // A type is left out when another one specializes it. A crossing supplies
    // no type, but it takes the place of the default general.
    #[doc(hidden)]
    pub fn open_types(&self, feature: Handle) -> Result<bool> {
        let types = match self.complete_types(feature) {
            Err(Error::Pending) => return Ok(true),
            types => types?,
        };
        for &general in &types {
            if self.replaceable(general, &types)? {
                return Ok(true);
            }
        }
        let mut crossings = self.owned_relationships(feature, Kind::CrossSubsetting);
        Ok(crossings.next().is_some() && self.open_default(feature)?)
    }

    fn replaceable(&self, general: Handle, types: &[Handle]) -> Result<bool> {
        for &specific in types.iter().filter(|&&t| t != general) {
            if self.may_specialize(specific, general)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // The types of the feature and of the products in its context.
    fn open_product(&self, feature: Handle) -> Result<bool> {
        let mut next = Some(feature);
        while let Some(h) = next {
            if self.open_types(h)? {
                return Ok(true);
            }
            let contexts = match self.featuring_types(h) {
                Err(Error::Pending) => return Ok(false),
                contexts => contexts?,
            };
            next = contexts.into_iter().find(|&t| {
                self.structural_owner(t) == Some(h)
                    && self.kind(t).is_ok_and(|kind| kind.is_a(Kind::Feature))
            });
        }
        Ok(false)
    }

    /// Whether an implied general of this type can turn out redundant.
    pub(super) fn open_default(&self, h: Handle) -> Result<bool> {
        for edge in self.owned_relationships(h, Kind::Specialization) {
            let relation = self.session.store.get(edge)?;
            let default = !relation.kind.is_a(Kind::Redefinition)
                && !matches!(
                    relation.kind,
                    Kind::ReferenceSubsetting | Kind::CrossSubsetting
                );
            if let Some(general) = relation.target.filter(|_| default) {
                if self.is_required(edge)? && self.may_specialize(h, general)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // Whether a missing general can lead from one type to another. No
    // classifier leads to a feature.
    #[doc(hidden)]
    pub fn may_specialize(&self, specific: Handle, general: Handle) -> Result<bool> {
        let nodes = self.session.store.nodes();
        let feature = self.kind(general)?.is_a(Kind::Feature);
        let mut seen = HashSet::from([general]);
        let mut todo = vec![specific];
        while let Some(h) = todo.pop() {
            let kind = self.kind(h)?;
            if !seen.insert(h) || (feature && !kind.is_a(Kind::Feature)) {
                continue;
            }
            if self.open_typing(h)
                || self.open_edges(h, |k| !feature || k != Kind::FeatureTyping)?
            {
                return Ok(true);
            }
            let crossed = self.owned_relationships(h, Kind::CrossSubsetting);
            todo.extend(crossed.filter_map(|m| nodes[m.slot()].target));
            todo.extend(self.session.inheritance_generals(h)?);
        }
        Ok(false)
    }

    // An owned role precedes every inherited one.
    fn open_role(&self, h: Handle, role: Kind) -> Result<bool> {
        Ok(self.own_role_feature(h, role)?.is_none() && self.open_inheritance(h, &[])?)
    }

    /// Whether this type lacks a supertype that a relationship of one of
    /// these kinds states, in the type itself or in a declaration of its own.
    #[doc(hidden)]
    pub fn open_edges(&self, h: Handle, stated: impl Fn(Kind) -> bool) -> Result<bool> {
        for id in self
            .children(h)?
            .iter()
            .chain(self.session.separate_edges(h))
        {
            if stated(self.kind(*id)?) && self.missing_general(*id)? == Some(h) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn open_instantiation(&self, h: Handle) -> Result<bool> {
        let kind = self.kind(h)?;
        let named =
            !kind.is_a(Kind::OperatorExpression) && kind != Kind::TriggerInvocationExpression;
        let nodes = self.session.store.nodes();
        let open = |m: Handle| nodes[m.slot()].target.is_none();
        Ok(named && self.designation(h)?.is_some_and(open))
    }

    /// Whether an owned feature redefines a feature that is not known.
    fn open_masks(&self, h: Handle) -> Result<bool> {
        let nodes = self.session.store.nodes();
        Ok(self
            .owned_relationships(h, Kind::FeatureMembership)
            .filter_map(|m| nodes[m.slot()].target)
            .any(|f| self.may_redefine(f)))
    }

    /// Whether an unresolved name can make this feature redefine another.
    #[doc(hidden)]
    pub fn may_redefine(&self, feature: Handle) -> bool {
        self.open_redefinitions(feature) || self.redefinition_targets(feature).any(|t| t.is_none())
    }

    // The source is the first type of the first end. The other types of all
    // the ends are targets.
    fn open_end_types(&self, ends: &[Handle], side: Side) -> Result<bool> {
        if side == Side::Source {
            let Some(&end) = ends.first() else {
                return Ok(false);
            };
            let types = self.complete_types(end)?;
            return types
                .first()
                .map_or(Ok(false), |&source| self.replaceable(source, &types));
        }
        for &end in ends {
            if self.open_types(end)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // A connector or association keeps the place of an open end.
    fn open_end(&self, h: Handle, side: Side) -> Result<bool> {
        let item = self.session.store.narrow(h, Kind::Relationship)?;
        let association = item.kind.is_a(Kind::Association);
        if association || item.kind.is_a(Kind::Connector) {
            let needed = match side {
                Side::Source => 1,
                Side::Target => 2,
            };
            let inherits = self.owned_ends(h)?.len() < needed && self.open_inheritance(h, &[])?;
            if association {
                let ends = self.end_prefix(h, usize::MAX)?;
                return Ok((inherits && ends.len() < needed) || self.open_end_types(&ends, side)?);
            }
            let shorthand = self.local_succession_references(h)?;
            let ends = self.structural_ends(h, false, &shorthand)?;
            // The ends of a library default relate nothing.
            return Ok((inherits && ends.len() < needed)
                || match side {
                    Side::Source => ends.first() == Some(&None),
                    Side::Target => ends.iter().skip(1).any(|t| t.is_none()),
                });
        }
        if item.kind.is_a(Kind::Dependency) {
            let field = side.dependency_field();
            let open = self.unresolved_references(h)?;
            return Ok(open.iter().any(|(_, site)| site.field == field));
        }
        Ok(side.stored(item).is_none() && !self.unresolved_references(h)?.is_empty())
    }
}
