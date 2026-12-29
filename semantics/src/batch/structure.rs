//! Read a single typed relationship or containment view. The returned list is
//! a snapshot. Handles in it still name records in this batch.
use super::{Batch, Field, Value, Visibility};
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[doc(hidden)]
pub enum Side {
    Source,
    Target,
}

impl Side {
    pub(super) fn dependency_field(self) -> Field {
        match self {
            Side::Source => Field::Client,
            Side::Target => Field::Supplier,
        }
    }

    #[doc(hidden)]
    pub fn stored(self, item: &crate::store::Node) -> Option<Handle> {
        match self {
            Self::Source => item.source,
            Self::Target => item.target,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum LinkProperty {
    End(Field),
    OwningRelationship(Kind),
    OwningRelatedElement(Kind),
    /// A typed owner that must also be the relationship's source.
    OwningSource(Kind),
    Owner,
    OwningNamespace,
    OwnedAnnotation,
    OwningAnnotatedElement,
    OwnedAnnotatingRelationship,
    Annotation,
    AnnotatedElement,
    OwningType,
    ImportedElement,
    ExposedElement,
    FeatureReferent,
    Multiplicity,
    Bounds,
    LowerBound,
    UpperBound,
    ResultParameter,
    ReferencedElement,
    InstantiatedType,
    Argument,
    /// Transient construction input. The model stores argument values instead.
    Operand,
    TriggerAction,
    GuardExpression,
    EffectAction,
    EntryAction,
    DoAction,
    ExitAction,
    TransitionSource,
    TransitionTarget,
    PayloadParameter,
    /// Value expression supplied for an owned action input, counted from one.
    ActionArgument(usize),
    /// Owned action input at a one-based position if it has the selected kind.
    ActionInput(usize, Kind),
    LoopVariable,
    DirectedFeature,
    Input,
    Output,
    ActorParameter,
    StakeholderParameter,
    SubjectParameter,
    ObjectiveRequirement,
    FramedConcern,
    AssumedConstraint,
    RequiredConstraint,
    ResultExpression,
    EndOwningType,
    IndividualDefinition,
    SatisfiedViewpoint,
    ViewRendering,
    ViewpointStakeholder,
    VerifiedRequirement,
    ReferencedRendering,
    ReferencedConstraint,
    ReferencedConcern,
    EventOccurrence,
    PerformedAction,
    ExhibitedState,
    UseCaseIncluded,
    IncludedUseCase,
    AssertedConstraint,
    SatisfiedRequirement,
    SatisfyingFeature,
    OriginalPortDefinition,
    OwnedConjugator,
    OwnedPortConjugator,
    OwnedRelationship(Kind),
    /// Targets of the selected type operation in declaration order.
    TypeOperands(Kind),
    OwnedRelatedElement,
    RelatedElement,
    OwnedElement,
    OwnedMember(Kind),
    MemberOf(Kind),
    OwnedEndFeature,
    OwnedReferenceSubsetting,
    OwnedCrossSubsetting,
    CrossFeature,
    FeatureTypes,
    FeaturingTypes,
    Membership,
    Member,
    ImportedMembership,
    InheritedMembership,
    InheritedFeature,
    FeatureMembership,
    Feature,
    EndFeature,
    ChainingFeature,
    FeatureTarget,
    DefaultFeaturingType,
    RelatedFeature,
    PayloadFeature,
    PayloadType,
    SourceOutputFeature,
    TargetInputFeature,
    SourceFeature,
    TargetFeature,
    RelatedType,
    SourceType,
    TargetType,
}

pub(super) type MultiEnds = HashMap<(Handle, Side), Vec<Handle>>;

// End collections are unique even when several lexical sites resolved
// to the same element. Preserve the order of the first occurrence.
pub(super) fn distinct(targets: &mut Vec<Handle>) {
    if targets.len() > 1 {
        let mut seen = HashSet::new();
        targets.retain(|&target| seen.insert(target));
    }
}

impl Batch {
    #[doc(hidden)]
    pub fn related_children(&self, h: Handle, related: bool) -> impl Iterator<Item = Handle> + '_ {
        let nodes = self.session.store.nodes();
        nodes[h.slot()]
            .children
            .iter()
            .copied()
            .filter(move |id| nodes[id.slot()].owned_as_related == related)
    }

    // Some relationships may be owned by an element other than their
    // source. Their typed projections require both to agree.
    #[doc(hidden)]
    pub fn owned_relationships(&self, h: Handle, kind: Kind) -> impl Iterator<Item = Handle> + '_ {
        let nodes = self.session.store.nodes();
        let specific = kind.is_a(Kind::Specialization)
            || matches!(
                kind,
                Kind::TypeFeaturing | Kind::FeatureInverting | Kind::Disjoining
            );
        self.related_children(h, false).filter(move |id| {
            let edge = &nodes[id.slot()];
            edge.kind.is_a(kind) && (!specific || edge.source == Some(h))
        })
    }

    #[doc(hidden)]
    pub fn owned_members_of_kind(
        &self,
        h: Handle,
        membership: Kind,
        expected: Kind,
    ) -> impl Iterator<Item = Handle> + '_ {
        let nodes = self.session.store.nodes();
        self.owned_relationships(h, membership)
            .filter_map(|m| self.related_children(m, true).next())
            .filter(move |f| nodes[f.slot()].kind.is_a(expected))
    }

    pub(super) fn flow_payload(&self, flow: Handle) -> Option<Handle> {
        self.owned_members_of_kind(flow, Kind::FeatureMembership, Kind::PayloadFeature)
            .next()
    }

    #[doc(hidden)]
    pub fn owning_relationship(&self, h: Handle) -> Option<Handle> {
        let node = &self.session.store.nodes()[h.slot()];
        node.parent.filter(|_| node.owned_as_related)
    }

    #[doc(hidden)]
    pub fn owning_related_element(&self, h: Handle) -> Option<Handle> {
        let node = &self.session.store.nodes()[h.slot()];
        node.parent.filter(|_| !node.owned_as_related)
    }

    #[doc(hidden)]
    pub fn structural_owner(&self, h: Handle) -> Option<Handle> {
        self.owning_relationship(h)
            .and_then(|m| self.owning_related_element(m))
    }

    // A connector can occur in either containment role under the same
    // membership. Only an ownedRelatedElement acquires a member's owner.
    #[doc(hidden)]
    pub fn owner_through(&self, h: Handle, membership: Kind, owner: Kind) -> Option<Handle> {
        let nodes = self.session.store.nodes();
        self.owning_relationship(h)
            .filter(|m| nodes[m.slot()].kind.is_a(membership))
            .and_then(|m| self.owning_related_element(m))
            .filter(|id| nodes[id.slot()].kind.is_a(owner))
    }

    #[doc(hidden)]
    pub fn owning_type(&self, feature: Handle) -> Result<Option<Handle>> {
        self.session.store.get(feature)?;
        Ok(self.owner_through(feature, Kind::FeatureMembership, Kind::Type))
    }

    #[doc(hidden)]
    pub fn imported_element(&self, h: Handle) -> Option<Handle> {
        let nodes = self.session.store.nodes();
        let item = &nodes[h.slot()];
        if item.kind.is_a(Kind::MembershipImport) {
            item.target.and_then(|m| nodes[m.slot()].target)
        } else {
            item.target
        }
    }

    /// A slot with a spelling is assigned by the binder or a direct edit.
    /// Additional positions have no lexical sites, including after JSON import.
    #[doc(hidden)]
    pub fn multi_ends(&self) -> MultiEnds {
        let mut many = MultiEnds::new();
        for site in &self.sites {
            let Some(target) = site.target else { continue };
            let side = match site.field {
                Field::Client => Side::Source,
                Field::Supplier => Side::Target,
                _ => continue,
            };
            many.entry((site.owner, side)).or_default().push(target);
        }
        for (&key, tail) in &self.dependency_tails {
            many.entry(key).or_default().extend_from_slice(tail);
        }
        many.values_mut().for_each(distinct);
        many
    }

    #[doc(hidden)]
    pub fn dependency_end(&self, h: Handle, side: Side) -> Vec<Handle> {
        let field = side.dependency_field();
        let mut targets = self
            .sites_of(h)
            .filter(|(_, s)| s.field == field)
            .filter_map(|(_, s)| s.target)
            .chain(
                self.dependency_tails
                    .get(&(h, side))
                    .into_iter()
                    .flatten()
                    .copied(),
            )
            .collect();
        distinct(&mut targets);
        targets
    }

    /// The source, then the distinct targets, with the open ends in place.
    pub(super) fn structural_ends(
        &self,
        h: Handle,
        association: bool,
        shorthand: &HashMap<Handle, Handle>,
    ) -> Result<Vec<Option<Handle>>> {
        let mut related =
            self.end_participants(self.end_prefix(h, usize::MAX)?, association, shorthand)?;
        Self::unique_targets(&mut related);
        Ok(related)
    }

    /// The participants in the order of the ends. An open end, whose written
    /// or omitted reference or implicit flow participant is unresolved, keeps
    /// its position as None. An end with neither contributes no position.
    pub(super) fn end_participants(
        &self,
        ends: Vec<Handle>,
        association: bool,
        shorthand: &HashMap<Handle, Handle>,
    ) -> Result<Vec<Option<Handle>>> {
        let nodes = self.session.store.nodes();
        let mut related = Vec::new();
        for end in ends {
            if association {
                related.extend(self.complete_types(end)?.into_iter().map(Some));
            } else {
                let start = related.len();
                for &id in &nodes[end.slot()].children {
                    let edge = &nodes[id.slot()];
                    if edge.kind.is_a(Kind::ReferenceSubsetting) {
                        related.push(edge.target);
                    }
                }
                related.extend(shorthand.get(&end).copied().map(Some));
                if related.len() == start
                    && (self.open_flow_end(end)? || self.open_omitted_end(end)?)
                {
                    related.push(None);
                }
            }
        }
        Ok(related)
    }

    pub(super) fn unique_targets(related: &mut Vec<Option<Handle>>) {
        // A feature can be both source and target. Deduplicate only the
        // target list, independently of the first participant.
        let mut seen = HashSet::new();
        let mut first = true;
        related.retain(|&t| std::mem::take(&mut first) || t.is_none() || seen.insert(t));
    }

    fn participant_links(&self, h: Handle, property: LinkProperty) -> Result<Vec<Handle>> {
        let ends = self.type_links(h, LinkProperty::EndFeature)?;
        let association = self.kind(h)?.is_a(Kind::Association);
        let shorthand = self.local_succession_references(h)?;
        if !self.is_expanded() && self.infers_ends(h)? {
            for &end in &ends {
                if self.shorthand_end(end)? && !shorthand.contains_key(&end) {
                    return Err(Error::Pending);
                }
            }
        }
        let mut related = self.end_participants(ends, association, &shorthand)?;
        match property {
            LinkProperty::SourceFeature | LinkProperty::SourceType => related.truncate(1),
            LinkProperty::TargetFeature | LinkProperty::TargetType => {
                Self::unique_targets(&mut related);
                return Ok(related.into_iter().skip(1).flatten().collect());
            }
            _ => {}
        }
        Ok(related.into_iter().flatten().collect())
    }

    fn end_links(&self, h: Handle, field: Field) -> Result<Vec<Handle>> {
        let item = self.session.store.narrow(h, Kind::Relationship)?;
        let (side, many) =
            super::interchange::end_field(item.kind, field).ok_or(Error::WrongKind)?;
        if many && (item.kind.is_a(Kind::Connector) || item.kind.is_a(Kind::Association)) {
            let shorthand = self.local_succession_references(h)?;
            let related = self
                .structural_ends(h, item.kind.is_a(Kind::Association), &shorthand)?
                .into_iter();
            return Ok(match side {
                Side::Source => related.take(1).flatten().collect(),
                Side::Target => related.skip(1).flatten().collect(),
            });
        }
        if many && item.kind.is_a(Kind::Dependency) {
            return Ok(self.dependency_end(h, side));
        }
        Ok(side.stored(item).into_iter().collect())
    }

    /// Alternative identifiers in the order supplied by the editor or JSON graph.
    pub fn alias_ids(&self, h: Handle) -> Result<Vec<&str>> {
        self.session.store.get(h)?;
        let Some(row) = self.details.get(h.slot()) else {
            return Ok(Vec::new());
        };
        Ok(row
            .values()
            .iter()
            .filter_map(|a| match (&a.field, &a.value) {
                (Field::AliasIds, Value::Text(text)) => Some(text.as_str()),
                _ => None,
            })
            .collect())
    }

    #[doc(hidden)]
    pub fn stored_text(&self, h: Handle, owner: Kind, field: Field) -> Result<Option<&str>> {
        self.session.store.narrow(h, owner)?;
        Ok(self
            .details
            .get(h.slot())
            .and_then(|_| self.scalar_text(h, field)))
    }

    /// Keep the decimal digits intact even for integers outside the evaluator's range.
    pub fn literal_integer_text(&self, h: Handle) -> Result<&str> {
        self.stored_text(h, Kind::LiteralInteger, Field::Value)?
            .ok_or(Error::Missing)
    }

    pub fn literal_rational(&self, h: Handle) -> Result<f64> {
        self.stored_text(h, Kind::LiteralRational, Field::Value)?
            .ok_or(Error::Missing)?
            .parse()
            .map_err(|_| Error::WrongKind)
    }

    /// Read a single stored string, excluding names and identities.
    /// Optional properties distinguish an absent value from an empty string.
    /// A required string without a default is an error until it is set.
    pub fn text(&self, h: Handle, field: Field) -> Result<Option<&str>> {
        let default = super::interchange::string_default(self.kind(h)?, field)?;
        if field == Field::ReqId {
            return self.declared_short_name(h);
        }
        match self.scalar_text(h, field).or(default) {
            Some("") if self.scalar_text(h, field).is_none() => Err(Error::Missing),
            text => Ok(text),
        }
    }

    pub fn literal_string(&self, h: Handle) -> Result<&str> {
        self.text(h, Field::Value)?.ok_or(Error::Missing)
    }

    pub fn operator(&self, h: Handle) -> Result<&str> {
        self.text(h, Field::Operator)?.ok_or(Error::Missing)
    }

    /// Read a declared boolean property with its metaclass-specific default.
    pub fn boolean(&self, h: Handle, field: Field) -> Result<bool> {
        let default =
            super::interchange::boolean_default(self.kind(h)?, field).ok_or(Error::WrongKind)?;
        self.read_boolean(h, field, default)
    }

    #[doc(hidden)]
    pub fn read_boolean(&self, h: Handle, field: Field, default: bool) -> Result<bool> {
        match field {
            Field::IsImplied => self.is_implied(h),
            Field::IsImpliedIncluded => self.includes_implied(h),
            Field::IsEnd => self.is_end(h),
            Field::IsVariable => self.is_variable(h),
            Field::IsConstant => self.is_constant(h),
            _ => {
                let value = self
                    .details
                    .get(h.slot())
                    .and_then(|row| row.values().iter().find(|a| a.field == field));
                match value.map(|a| &a.value) {
                    Some(Value::Flag(v)) => Ok(*v),
                    Some(Value::Text(s)) => s.parse().map_err(|_| Error::WrongKind),
                    None if field == Field::Value => Err(Error::Missing),
                    None => Ok(default),
                    _ => Err(Error::WrongKind),
                }
            }
        }
    }

    #[doc(hidden)]
    pub fn visibility_name(&self, h: Handle) -> &'static str {
        match self.session.store.nodes()[h.slot()].visibility {
            Visibility::Public => "public",
            Visibility::Protected => "protected",
            Visibility::Private => "private",
        }
    }

    #[doc(hidden)]
    pub fn enumeration_text(
        &self,
        h: Handle,
        field: Field,
        default: Option<&'static str>,
    ) -> Option<&str> {
        if field == Field::Visibility {
            Some(self.visibility_name(h))
        } else {
            self.scalar_text(h, field).or(default)
        }
    }

    /// The kind of a membership or trigger is required and has no default.
    /// Until somebody sets it, the role of the element is not known.
    #[doc(hidden)]
    pub fn unset_kind(&self, h: Handle) -> Result<bool> {
        let kinds = super::interchange::enumeration(self.kind(h)?, Field::Kind);
        Ok(kinds.is_some_and(|(_, default)| {
            h.slot() < self.details.len()
                && self.enumeration_text(h, Field::Kind, default).is_none()
        }))
    }

    /// The elements that these memberships own in one role. A membership
    /// without a kind could have that role.
    pub(super) fn owned_role_targets(
        &self,
        owner: Handle,
        membership: Kind,
        role: &'static str,
        expected: Kind,
    ) -> Result<impl Iterator<Item = Handle> + '_> {
        let (_, default) =
            super::interchange::enumeration(membership, Field::Kind).ok_or(Error::WrongKind)?;
        let nodes = self.session.store.nodes();
        for m in self.owned_relationships(owner, membership) {
            if self.unset_kind(m)? {
                return Err(Error::Pending);
            }
        }
        Ok(self
            .owned_relationships(owner, membership)
            .filter(move |&m| self.enumeration_text(m, Field::Kind, default) == Some(role))
            .filter_map(|m| self.related_children(m, true).next())
            .filter(move |h| nodes[h.slot()].kind.is_a(expected)))
    }

    /// The ordinal in the declaring enumeration, or None for an unset
    /// optional value. An unset kind is missing. A field with no enumeration
    /// is a wrong-kind read.
    pub fn enumerator(&self, h: Handle, field: Field) -> Result<Option<usize>> {
        let (literals, default) =
            super::interchange::enumeration(self.kind(h)?, field).ok_or(Error::WrongKind)?;
        let text = if field == Field::Direction {
            self.direction_text(h)?
        } else {
            self.enumeration_text(h, field, default)
        };
        if text.is_none() && field == Field::Kind {
            return Err(Error::Missing);
        }
        text.map(|s| {
            literals
                .iter()
                .position(|&x| x == s)
                .ok_or(Error::WrongKind)
        })
        .transpose()
    }

    /// Select the first visible return parameter, after inheritance and
    /// redefinition. An expression requires a result, which may depend on
    /// a library function that has not been loaded.
    pub fn result(&self, h: Handle) -> Result<Option<Handle>> {
        let kind = self.kind(h)?;
        if !kind.is_a(Kind::Expression) && !kind.is_a(Kind::Function) {
            return Err(Error::WrongKind);
        }
        // A duplicate is a validation error, but cannot displace the
        // first declared return or make it depend on unsettled generals.
        if let Some(member) = self.first_owned_return(h) {
            return Ok(self.session.store.get(member)?.target);
        }
        let nodes = self.session.store.nodes();
        for member in self.type_links(h, LinkProperty::FeatureMembership)? {
            let item = &nodes[member.slot()];
            if item.kind == Kind::ReturnParameterMembership {
                return Ok(item.target);
            }
        }
        if kind.is_a(Kind::Expression)
            && self
                .standard_target(&["Performances", "Evaluation"])?
                .is_none()
        {
            return Err(Error::Pending);
        }
        Ok(None)
    }

    /// Read only the current graph. No query adds implied relationships.
    /// Singular references have zero or one result. Unresolved slots have
    /// no target and keep their original spelling in Batch::references.
    pub fn links(&self, h: Handle, property: LinkProperty) -> Result<Vec<Handle>> {
        let kind = self.kind(h)?;
        let nodes = self.session.store.nodes();
        let narrow = |target: Option<Handle>, k| target.filter(|id| nodes[id.slot()].kind.is_a(k));
        let relationships = |k| self.owned_relationships(h, k);
        use LinkProperty::*;
        let single = match property {
            End(field) => return self.end_links(h, field),
            OwningRelationship(k) => narrow(self.owning_relationship(h), k),
            OwningRelatedElement(k) if kind.is_a(Kind::Relationship) => {
                narrow(self.owning_related_element(h), k)
            }
            OwningSource(k) if kind.is_a(Kind::Relationship) => {
                narrow(self.owning_related_element(h), k)
                    .filter(|&owner| Some(owner) == nodes[h.slot()].source)
            }
            Owner => self.structural_owner(h),
            OwningNamespace => self.owner_through(h, Kind::OwningMembership, Kind::Namespace),
            OwnedAnnotation => {
                return Ok(relationships(Kind::Annotation)
                    .filter(|id| nodes[id.slot()].target == Some(h))
                    .collect());
            }
            OwningAnnotatedElement if kind == Kind::Annotation => self
                .owning_related_element(h)
                .filter(|&owner| Some(owner) == nodes[h.slot()].target),
            OwnedAnnotatingRelationship if kind.is_a(Kind::AnnotatingElement) => {
                return Ok(self.owned_annotating_relationships(h).collect())
            }
            Annotation if kind.is_a(Kind::AnnotatingElement) => {
                return Ok(self.annotations(h).collect())
            }
            AnnotatedElement
                if matches!(kind, Kind::Documentation | Kind::TextualRepresentation) =>
            {
                self.structural_owner(h)
            }
            AnnotatedElement if kind.is_a(Kind::AnnotatingElement) => {
                let mut targets = self.annotated_elements(h).flatten().collect();
                distinct(&mut targets);
                return Ok(targets);
            }
            OwningType if kind.is_a(Kind::Feature) => self.owning_type(h)?,
            FeatureReferent if kind == Kind::AssignmentActionUsage => {
                match self.assignment_referent(h)? {
                    super::actions::AssignmentReferent::Found { feature, .. } => Some(feature),
                    _ => None,
                }
            }
            FeatureReferent
                if matches!(
                    kind,
                    Kind::FeatureReferenceExpression | Kind::FeatureChainExpression
                ) =>
            {
                self.referent(h)?
            }
            ReferencedElement if kind == Kind::MetadataAccessExpression => {
                self.referenced_element(h)?
            }
            InstantiatedType => self.instantiated_type(h)?,
            PayloadFeature | PayloadType if kind.is_a(Kind::Flow) => {
                let payload = self.flow_payload(h);
                if let (PayloadType, Some(feature)) = (property, payload) {
                    let mut types = self.current_types(feature)?;
                    types.retain(|t| nodes[t.slot()].kind.is_a(Kind::Classifier));
                    return Ok(types);
                }
                payload
            }
            SourceOutputFeature | TargetInputFeature if kind.is_a(Kind::Flow) => {
                self.flow_feature(h, property)?
            }
            Argument => return self.arguments(h),
            // Invocation input values live on the parameter feature values.
            Operand if kind.is_a(Kind::InvocationExpression) => return Ok(Vec::new()),
            TriggerAction => return self.trigger_actions(h),
            GuardExpression | EffectAction if kind.is_a(Kind::TransitionUsage) => {
                let (role, expected) = if matches!(property, GuardExpression) {
                    ("guard", Kind::Expression)
                } else {
                    ("effect", Kind::ActionUsage)
                };
                return Ok(self
                    .owned_role_targets(h, Kind::TransitionFeatureMembership, role, expected)?
                    .collect());
            }
            EntryAction | DoAction | ExitAction
                if kind == Kind::StateDefinition || kind.is_a(Kind::StateUsage) =>
            {
                let role = match property {
                    EntryAction => "entry",
                    DoAction => "do",
                    _ => "exit",
                };
                self.owned_role_targets(h, Kind::StateSubactionMembership, role, Kind::ActionUsage)?
                    .next()
            }
            TransitionSource | TransitionTarget if kind.is_a(Kind::TransitionUsage) => {
                self.require_bound()?;
                if matches!(property, TransitionSource) {
                    self.checked_transition_source(h)?.map(|(_, action)| action)
                } else {
                    self.transition_target(h)?
                }
            }
            PayloadParameter => self.payload_parameter(h)?,
            ActionArgument(i) => self.action_argument(h, i)?,
            ActionInput(i, expected) => narrow(self.input_parameter(h, i)?, expected),
            LoopVariable if kind == Kind::ForLoopActionUsage => {
                narrow(self.first_nested_feature(h, false)?, Kind::ReferenceUsage)
            }
            DirectedFeature | Input | Output if kind.is_a(Kind::Type) => {
                return self.directed_features(h, property)
            }
            ActorParameter if kind.is_a(Kind::Type) => {
                return self.role_features(h, Kind::ActorMembership, Kind::PartUsage)
            }
            StakeholderParameter if kind.is_a(Kind::Type) => {
                return self.role_features(h, Kind::StakeholderMembership, Kind::PartUsage)
            }
            SubjectParameter if kind.is_a(Kind::Type) => {
                self.first_role(h, Kind::SubjectMembership, Kind::Usage)?
            }
            ObjectiveRequirement if kind.is_a(Kind::Type) => {
                self.first_role(h, Kind::ObjectiveMembership, Kind::RequirementUsage)?
            }
            FramedConcern if kind.is_a(Kind::Type) => {
                return self.role_features(h, Kind::FramedConcernMembership, Kind::ConcernUsage)
            }
            ResultExpression if kind.is_a(Kind::Type) => {
                self.first_role(h, Kind::ResultExpressionMembership, Kind::Expression)?
            }
            EndOwningType if kind.is_a(Kind::Feature) => {
                self.owning_type(h)?.filter(|_| nodes[h.slot()].is_end)
            }
            IndividualDefinition if kind.is_a(Kind::OccurrenceUsage) => {
                for ty in self.current_types(h)? {
                    if nodes[ty.slot()].kind.is_a(Kind::OccurrenceDefinition)
                        && self.boolean(ty, Field::IsIndividual)?
                    {
                        return Ok(vec![ty]);
                    }
                }
                None
            }
            SatisfiedViewpoint if matches!(kind, Kind::ViewDefinition | Kind::ViewUsage) => {
                let mut viewpoints = Vec::new();
                for usage in self.links(h, OwnedMember(Kind::FeatureMembership))? {
                    if nodes[usage.slot()].kind.is_a(Kind::ViewpointUsage)
                        && self.boolean(usage, Field::IsComposite)?
                    {
                        viewpoints.push(usage);
                    }
                }
                return Ok(viewpoints);
            }
            ViewRendering if kind.is_a(Kind::Type) => self.view_rendering(h)?,
            ViewpointStakeholder if kind.is_a(Kind::Type) => return self.viewpoint_stakeholders(h),
            VerifiedRequirement if kind.is_a(Kind::Type) => return self.verified_requirements(h),
            VerifiedRequirement if kind == Kind::RequirementVerificationMembership => {
                self.referenced_usage(h, Kind::RequirementUsage)?
            }
            ReferencedRendering if kind == Kind::ViewRenderingMembership => {
                self.referenced_usage(h, Kind::RenderingUsage)?
            }
            EventOccurrence if kind.is_a(Kind::EventOccurrenceUsage) => {
                self.usage_target(h, Kind::OccurrenceUsage)?
            }
            PerformedAction if kind.is_a(Kind::PerformActionUsage) => {
                self.usage_target(h, Kind::ActionUsage)?
            }
            ExhibitedState if kind == Kind::ExhibitStateUsage => {
                self.usage_target(h, Kind::StateUsage)?
            }
            UseCaseIncluded if kind == Kind::IncludeUseCaseUsage => {
                self.usage_target(h, Kind::UseCaseUsage)?
            }
            IncludedUseCase if kind == Kind::UseCaseDefinition || kind.is_a(Kind::UseCaseUsage) => {
                return self.included_use_cases(h)
            }
            AssertedConstraint if kind.is_a(Kind::AssertConstraintUsage) => {
                self.usage_target(h, Kind::ConstraintUsage)?
            }
            SatisfiedRequirement if kind == Kind::SatisfyRequirementUsage => {
                self.usage_target(h, Kind::RequirementUsage)?
            }
            SatisfyingFeature if kind == Kind::SatisfyRequirementUsage => {
                self.satisfying_feature(h)?
            }
            ReferencedConcern if kind == Kind::FramedConcernMembership => {
                self.referenced_usage(h, Kind::ConcernUsage)?
            }
            ReferencedConstraint if kind.is_a(Kind::RequirementConstraintMembership) => {
                self.referenced_usage(h, Kind::ConstraintUsage)?
            }
            Multiplicity => self.multiplicity(h)?,
            Bounds => return self.multiplicity_bound_expressions(h),
            LowerBound => self.multiplicity_bounds(h)?.0,
            UpperBound => self.multiplicity_bounds(h)?.1,
            ResultParameter => self.result(h)?,
            OwnedConjugator => self.owned_conjugator(h)?,
            OwnedPortConjugator if kind == Kind::ConjugatedPortDefinition => {
                relationships(Kind::PortConjugation).next()
            }
            OriginalPortDefinition
                if matches!(
                    kind,
                    Kind::ConjugatedPortDefinition | Kind::ConjugatedPortTyping
                ) =>
            {
                let port = if kind == Kind::ConjugatedPortTyping {
                    nodes[h.slot()].target
                } else {
                    Some(h)
                };
                port.and_then(|id| self.owning_relationship(id))
                    .filter(|m| nodes[m.slot()].kind.is_a(Kind::OwningMembership))
                    .and_then(|m| narrow(self.owning_related_element(m), Kind::PortDefinition))
            }
            ExposedElement => return self.exposed_elements(h),
            ImportedElement if kind.is_a(Kind::Import) => self.imported_element(h),
            OwnedRelationship(k) => return Ok(relationships(k).collect()),
            TypeOperands(k @ (Kind::Differencing | Kind::Intersecting | Kind::Unioning))
                if kind.is_a(Kind::Type) =>
            {
                return Ok(relationships(k)
                    .filter_map(|edge| narrow(nodes[edge.slot()].target, Kind::Type))
                    .collect());
            }
            RelatedElement if kind.is_a(Kind::Connector) || kind.is_a(Kind::Association) => {
                return self.participant_links(h, property)
            }
            RelatedElement if kind.is_a(Kind::Dependency) => {
                let mut related = self.dependency_end(h, Side::Source);
                related.extend(self.dependency_end(h, Side::Target));
                return Ok(related);
            }
            RelatedElement if kind.is_a(Kind::Relationship) => {
                // Both positions count when the same element occurs on both sides.
                let edge = &nodes[h.slot()];
                return Ok(edge.source.into_iter().chain(edge.target).collect());
            }
            OwnedRelatedElement if kind.is_a(Kind::Relationship) => {
                return Ok(self.related_children(h, true).collect())
            }
            OwnedElement => {
                return Ok(self
                    .related_children(h, false)
                    .flat_map(|m| self.related_children(m, true))
                    .collect())
            }
            AssumedConstraint | RequiredConstraint
                if kind.is_a(Kind::RequirementDefinition) || kind.is_a(Kind::RequirementUsage) =>
            {
                let role = if matches!(property, AssumedConstraint) {
                    "assumption"
                } else {
                    "requirement"
                };
                return Ok(self
                    .owned_role_targets(
                        h,
                        Kind::RequirementConstraintMembership,
                        role,
                        Kind::ConstraintUsage,
                    )?
                    .collect());
            }
            OwnedMember(k) if kind.is_a(Kind::Namespace) => {
                let expected = match k {
                    Kind::FeatureMembership => Kind::Feature,
                    Kind::ElementFilterMembership => Kind::Expression,
                    Kind::VariantMembership => Kind::Usage,
                    _ => Kind::Element,
                };
                return Ok(self.owned_members_of_kind(h, k, expected).collect());
            }
            MemberOf(k) if kind.is_a(Kind::OwningMembership) => {
                narrow(self.related_children(h, true).next(), k)
            }
            OwnedEndFeature if kind.is_a(Kind::Type) => return self.owned_ends(h),
            OwnedReferenceSubsetting if kind.is_a(Kind::Feature) => {
                relationships(Kind::ReferenceSubsetting).next()
            }
            OwnedCrossSubsetting | CrossFeature if kind.is_a(Kind::Feature) => {
                match relationships(Kind::CrossSubsetting).next() {
                    Some(edge) if matches!(property, CrossFeature) => {
                        self.cross_chain_target(edge)?
                    }
                    None if !self.is_expanded()
                        && self.containing_document(h)?.is_some()
                        && self.omits_crossing(h)? =>
                    {
                        return Err(Error::Pending)
                    }
                    edge => edge,
                }
            }
            Membership | Member | ImportedMembership if kind.is_a(Kind::Namespace) => {
                return self.namespace_links(h, property);
            }
            InheritedMembership | InheritedFeature | FeatureMembership | Feature | EndFeature
                if kind.is_a(Kind::Type) =>
            {
                return self.type_links(h, property)
            }
            FeatureTarget if kind.is_a(Kind::Feature) => self.feature_target(h)?,
            ChainingFeature if kind.is_a(Kind::Feature) => {
                return Ok(relationships(Kind::FeatureChaining)
                    .filter_map(|edge| nodes[edge.slot()].target)
                    .collect());
            }
            DefaultFeaturingType => self.default_featuring_type(h)?,
            RelatedFeature | SourceFeature | TargetFeature if kind.is_a(Kind::Connector) => {
                return self.participant_links(h, property)
            }
            RelatedType | SourceType | TargetType if kind.is_a(Kind::Association) => {
                return self.participant_links(h, property)
            }
            FeaturingTypes => return self.featuring_types(h),
            FeatureTypes if kind.is_a(Kind::Feature) => return self.current_types(h),
            _ => return Err(Error::WrongKind),
        };
        Ok(single.into_iter().collect())
    }
}
