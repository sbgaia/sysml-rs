//! Keep associated functions available to callers that pass Batch methods as callbacks.
use crate::{
    batch::*,
    builder::{Field, SourceSpan},
    Handle, Kind, Result, Visibility,
};
use evaluation::{Evaluation, UnlimitedNatural};
use std::{collections::BTreeMap, ops::Range};
use uuid::Uuid;

macro_rules! queries {
    ($($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $answer:ty;)*) => {
        $(
            #[doc = concat!("See [sysml_semantics::batch::Batch::", stringify!($name), "].")]
            pub fn $name(&self, $($arg: $ty),*) -> $answer {
                self.0.$name($($arg),*)
            }
        )*
    };
}

impl Batch {
    queries! {
        is_bound() -> bool;
        is_expanded() -> bool;
        is_partially_expanded() -> bool;
        documents() -> &[Document];
        references() -> &[Site];
        reference_range(document: usize) -> Result<Range<usize>>;
        kind(h: Handle) -> Result<Kind>;
        name(h: Handle) -> Result<&str>;
        parent(h: Handle) -> Result<Option<Handle>>;
        children(h: Handle) -> Result<&[Handle]>;
        element(file: usize, index: usize) -> Result<Handle>;
        element_at(index: usize) -> Result<Handle>;
        elements() -> impl ExactSizeIterator<Item = Handle> + '_;
        explicit_elements() -> impl ExactSizeIterator<Item = Handle> + '_;
        location(h: Handle) -> Result<(usize, usize)>;
        containing_document(h: Handle) -> Result<Option<usize>>;
        span(h: Handle) -> Result<Option<SourceSpan>>;
        source_id(h: Handle) -> Result<Uuid>;
        library_id(h: Handle) -> Result<Option<Uuid>>;
        input_parameters(action: Handle) -> Result<Vec<Handle>>;
        input_parameter(action: Handle, i: usize) -> Result<Option<Handle>>;
        action_argument(action: Handle, i: usize) -> Result<Option<Handle>>;
        is_subaction_usage(action: Handle) -> Result<bool>;
        is_substate_usage(state: Handle, is_parallel: bool) -> Result<bool>;
        transition_source_feature(transition: Handle) -> Result<Option<Handle>>;
        trigger_actions(transition: Handle) -> Result<Vec<Handle>>;
        is_trigger_action(accept: Handle) -> Result<bool>;
        payload_parameter(accept: Handle) -> Result<Option<Handle>>;
        trigger_payload_parameter(transition: Handle) -> Result<Option<Handle>>;
        arguments(h: Handle) -> Result<Vec<Handle>>;
        inherited(receiver: Handle) -> Result<Vec<(Handle, Handle)>>;
        argument_pending(index: usize) -> Result<bool>;
        resolve_local(scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>>;
        resolve_visible(scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>>;
        find(name: &str) -> Result<Option<Handle>>;
        resolve_global(name: &str) -> Result<Option<(Handle, Handle)>>;
        resolve_global_from(scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>>;
        resolve(scope: Handle, name: &str) -> Result<Option<(Handle, Handle)>>;
        unbound_references() -> Result<impl Iterator<Item = (usize, &Site)>>;
        has_standard_library() -> Result<bool>;
        absent_package(reference: usize, reasons: &[ImportConflict]) -> Result<Option<&str>>;
        reference_conflicts() -> Result<BTreeMap<usize, Vec<ImportConflict>>>;
        is_owned_cross_feature(feature: Handle) -> Result<bool>;
        owned_cross_feature(end: Handle) -> Result<Option<Handle>>;
        typing_features(feature: Handle) -> Result<Vec<Handle>>;
        featuring_types(feature: Handle) -> Result<Vec<Handle>>;
        is_featured_within(feature: Handle, context: Option<Handle>) -> Result<bool>;
        can_access(source: Handle, target: Handle) -> Result<bool>;
        is_featuring_type(feature: Handle, candidate: Handle) -> Result<bool>;
        is_cartesian_product(feature: Handle) -> Result<bool>;
        as_cartesian_product(feature: Handle) -> Result<Vec<Handle>>;
        is_compatible_with(receiver: Handle, other: Handle) -> Result<bool>;
        default_featuring_type(connector: Handle) -> Result<Option<Handle>>;
        end_kind(edge: Handle, side: Field) -> Result<Option<Kind>>;
        is_in_model(h: Handle) -> bool;
        removed_targets() -> Vec<(Handle, Handle, Option<usize>)>;
        evaluate(expression: Handle, target: Option<Handle>) -> Result<Evaluation>;
        evaluate_on_metaclass_feature(expression: Handle, element: Handle) -> Result<Evaluation>;
        evaluate_immediate(expression: Handle) -> Result<Evaluation>;
        metaclass_feature(access: Handle) -> Result<Option<Handle>>;
        is_model_level_evaluable(element: Handle) -> Result<bool>;
        model_level_evaluable(expression: Handle, visited: &[Handle]) -> Result<bool>;
        include_as_member(package: Handle, element: Handle) -> Result<bool>;
        include_as_exposed(view: Handle, element: Handle) -> Result<bool>;
        unresolved_filter(namespace: Handle) -> Result<Option<&str>>;
        exposed_elements(view: Handle) -> Result<Vec<Handle>>;
        multiplicity(owner: Handle) -> Result<Option<Handle>>;
        multiplicities(owner: Handle) -> Result<Vec<Handle>>;
        multiplicity_bound_expressions(range: Handle) -> Result<Vec<Handle>>;
        multiplicity_bounds(range: Handle) -> Result<(Option<Handle>, Option<Handle>)>;
        multiplicity_value_of(
            range: Handle, expression: Option<Handle>,
        ) -> Result<Option<UnlimitedNatural>>;
        range_has_bounds(range: Handle, lower: u128, upper: UnlimitedNatural) -> Result<bool>;
        multiplicity_has_bounds(
            multiplicity: Handle, lower: u128, upper: UnlimitedNatural,
        ) -> Result<bool>;
        unresolved_name(element: Handle) -> Result<Option<&str>>;
        evaluate_metaclass_feature(
            element: Handle, base_feature: Handle,
        ) -> Result<Option<Evaluation>>;
        deferred_types() -> Result<usize>;
        generated() -> impl ExactSizeIterator<Item = Handle> + '_;
        generated_at(index: usize) -> Result<Handle>;
        is_generated(h: Handle) -> Result<bool>;
        is_implied(h: Handle) -> Result<bool>;
        is_required(h: Handle) -> Result<bool>;
        is_end(h: Handle) -> Result<bool>;
        ends(h: Handle) -> Result<(Option<Handle>, Option<Handle>)>;
        owned_feature_value(feature: Handle) -> Result<Option<Handle>>;
        is_variable(feature: Handle) -> Result<bool>;
        may_time_vary(usage: Handle) -> Result<bool>;
        is_constant(feature: Handle) -> Result<bool>;
        creation_cursor() -> usize;
        member_element_id(membership: Handle) -> Result<Uuid>;
        element_id(h: Handle) -> Result<Uuid>;
        unresolved_references(h: Handle) -> Result<Vec<(usize, &Site)>>;
        answer_typing_features(h: Handle) -> Result<Vec<Handle>>;
        answer_is_product(h: Handle) -> Result<bool>;
        answer_product(h: Handle) -> Result<Vec<Handle>>;
        attached_connectors(feature: Handle) -> Result<Vec<Handle>>;
        known_attached_connectors(feature: Handle) -> Result<Vec<Handle>>;
        missing_name(element: Handle) -> Result<Option<&str>>;
        missing_references(elements: &[Handle]) -> Result<Vec<Option<usize>>>;
        missing_name_of_lookup(scope: Option<Handle>, name: &str) -> Result<Option<&str>>;
        known_supertypes(h: Handle) -> Result<Vec<Handle>>;
        known_all_supertypes(h: Handle) -> Result<Vec<Handle>>;
        known_all_redefined_features(feature: Handle) -> Result<Vec<Handle>>;
        known_multiplicities(owner: Handle) -> Result<Vec<Handle>>;
        known_typing_features(feature: Handle) -> Result<Vec<Handle>>;
        require_imports(h: Handle, reach: Reach, excluded: &[Handle]) -> Result<()>;
        require_inheritance(h: Handle, excluded: &[Handle]) -> Result<()>;
        member_names(membership: Handle) -> Result<(Option<&str>, Option<&str>)>;
        qualified_name(h: Handle) -> Result<Option<String>>;
        answer_boolean(h: Handle, field: Field) -> Result<bool>;
        answer_referenced_feature(h: Handle) -> Result<Option<Handle>>;
        inferred() -> Result<Vec<Inferred>>;
        of_kind(kind: Kind) -> impl Iterator<Item = Handle> + '_;
        of_kind_in(root: Handle, kind: Kind) -> crate::Result<impl Iterator<Item = Handle> + '_>;
        inherited_memberships(
            receiver: Handle, excluded: MembershipExclusions<'_>,
        ) -> Result<Vec<Handle>>;
        inheritable_memberships(
            receiver: Handle, excluded: MembershipExclusions<'_>,
        ) -> Result<Vec<Handle>>;
        non_private_memberships(
            receiver: Handle, excluded: MembershipExclusions<'_>,
        ) -> Result<Vec<Handle>>;
        visible_memberships(
            receiver: Handle, excluded: &[Handle], is_recursive: bool, include_all: bool,
        ) -> Result<Vec<Handle>>;
        memberships_of_visibility(
            receiver: Handle, visibility: Option<Visibility>, excluded: &[Handle],
        ) -> Result<Vec<Handle>>;
        visibility_of(receiver: Handle, membership: Handle) -> Result<Visibility>;
        imported_memberships(receiver: Handle, excluded: &[Handle]) -> Result<Vec<Handle>>;
        reflective_metaclass(element: Handle) -> Result<Option<Handle>>;
        is_semantic(metadata: Handle) -> Result<bool>;
        is_syntactic(metadata: Handle) -> Result<bool>;
        syntax_element(metadata: &evaluation::EvaluatedValue) -> Result<Option<Handle>>;
        evaluate_feature(metadata: Handle, base_feature: Handle) -> Result<Option<Evaluation>>;
        unqualified_name_of(scope: Handle, text: &str) -> Result<String>;
        qualification_of(scope: Handle, text: &str) -> Result<Option<String>>;
        declared_name(h: Handle) -> Result<Option<&str>>;
        declared_short_name(h: Handle) -> Result<Option<&str>>;
        current_names() -> Result<Names<'_>>;
        names() -> Result<Names<'_>>;
        library_namespace(element: Handle) -> Result<Option<Handle>>;
        is_library_element(element: Handle) -> Result<bool>;
        check_condition(expression: Handle, target: Option<Handle>) -> Result<bool>;
        check_condition_on_metaclass_feature(expression: Handle, element: Handle) -> Result<bool>;
        is_reference(usage: Handle) -> Result<bool>;
        requirement_text(requirement: Handle) -> Result<Vec<&str>>;
        parameter_direction(membership: Handle) -> Result<&'static str>;
        direction_of(receiver: Handle, feature: Handle) -> Result<Option<&str>>;
        direction_of_excluding(
            receiver: Handle, feature: Handle, excluded: &[Handle],
        ) -> Result<Option<&str>>;
        source_target_feature(expression: Handle) -> Result<Option<Handle>>;
        referenced_feature_target(usage: Handle) -> Result<Option<Handle>>;
        supertypes(receiver: Handle, exclude_implied: bool) -> Result<Vec<Handle>>;
        all_supertypes(receiver: Handle) -> Result<Vec<Handle>>;
        subsets_chain(feature: Handle, first: Handle, second: Handle) -> Result<bool>;
        owned_conjugator(receiver: Handle) -> Result<Option<Handle>>;
        is_conjugated(receiver: Handle) -> Result<bool>;
        specializes_type(receiver: Handle, general: Handle) -> Result<bool>;
        specializes_in_scope(receiver: Handle, general: Handle) -> Result<bool>;
        specializes_from_library(receiver: Handle, name: &str) -> Result<bool>;
        all_redefined_features(feature: Handle) -> Result<Vec<Handle>>;
        all_redefined_features_of(receiver: Handle, membership: Handle) -> Result<Vec<Handle>>;
        remove_redefined_features(receiver: Handle, memberships: &[Handle]) -> Result<Vec<Handle>>;
        redefines(feature: Handle, redefined: Handle) -> Result<bool>;
        redefines_from_library(feature: Handle, name: &str) -> Result<bool>;
        alias_ids(h: Handle) -> Result<Vec<&str>>;
        literal_integer_text(h: Handle) -> Result<&str>;
        literal_rational(h: Handle) -> Result<f64>;
        text(h: Handle, field: Field) -> Result<Option<&str>>;
        literal_string(h: Handle) -> Result<&str>;
        operator(h: Handle) -> Result<&str>;
        boolean(h: Handle, field: Field) -> Result<bool>;
        enumerator(h: Handle, field: Field) -> Result<Option<usize>>;
        result(h: Handle) -> Result<Option<Handle>>;
        links(h: Handle, property: LinkProperty) -> Result<Vec<Handle>>;
        instantiated_type(h: Handle) -> Result<Option<Handle>>;
    }

    /// See [sysml_semantics::batch::Batch::set_threads].
    pub fn set_threads(&mut self, threads: usize) {
        self.0.set_threads(threads)
    }
    /// See [sysml_semantics::batch::Batch::bind].
    pub fn bind(&mut self) -> Result<()> {
        self.0.bind()
    }
    /// See [sysml_semantics::batch::Batch::create].
    pub fn create(&mut self, kind: Kind) -> Result<Handle> {
        self.0.create(kind)
    }
    /// See [sysml_semantics::batch::Batch::edit].
    pub fn edit(&mut self, edits: &[Edit<'_>]) -> Result<()> {
        self.0.edit(edits)
    }
    /// See [sysml_semantics::batch::Batch::edit_model].
    pub fn edit_model(&mut self, edits: &[Edit<'_>]) -> Result<()> {
        self.0.edit_model(edits)
    }
    /// See [sysml_semantics::batch::Batch::edit_end].
    pub fn edit_end(&mut self, edge: Handle, field: Field, edit: ListEdit<'_>) -> Result<()> {
        self.0.edit_end(edge, field, edit)
    }
    /// See [sysml_semantics::batch::Batch::edit_dependency].
    pub fn edit_dependency(
        &mut self,
        edge: Handle,
        field: Field,
        edit: ListEdit<'_>,
    ) -> Result<()> {
        self.0.edit_dependency(edge, field, edit)
    }
    /// See [sysml_semantics::batch::Batch::edit_owned_relationship].
    pub fn edit_owned_relationship(
        &mut self,
        owner: Handle,
        edge: Option<Handle>,
        add: bool,
    ) -> Result<()> {
        self.0.edit_owned_relationship(owner, edge, add)
    }
    /// See [sysml_semantics::batch::Batch::edit_containment].
    pub fn edit_containment(
        &mut self,
        owner: Handle,
        field: Field,
        edit: ListEdit<'_>,
    ) -> Result<()> {
        self.0.edit_containment(owner, field, edit)
    }
    /// See [sysml_semantics::batch::Batch::complete].
    pub fn complete(&mut self) -> Result<()> {
        self.0.complete()
    }
    /// See [sysml_semantics::batch::Batch::refresh].
    pub fn refresh(&mut self) -> Result<()> {
        self.0.refresh()
    }
    /// See [sysml_semantics::batch::Batch::complete_memberships].
    pub fn complete_memberships(&mut self, receiver: Handle) -> Result<()> {
        self.0.complete_memberships(receiver)
    }
    /// See [sysml_semantics::batch::Batch::complete_domain_inputs].
    pub fn complete_domain_inputs(&mut self, first: Handle, second: Handle) -> Result<()> {
        self.0.complete_domain_inputs(first, second)
    }
}
