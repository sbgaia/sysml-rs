"""Install typed operations on the model classes."""


from collections.abc import Sequence
from operator import index

from . import _native


def install(classes, enums, unavailable, foreign, lookup):
    direction_kind = enums["FeatureDirectionKind"]
    visibility_kind = enums["VisibilityKind"]

    def operand(self, value, kind, operation):
        if not isinstance(value, classes[kind]):
            raise TypeError(f"{operation} expects {kind}")
        if value._session is not self._session:
            raise foreign(f"{operation} takes an element of another model")
        return value._handle

    def query(self, operation, *args, name=None):
        try:
            return operation(*args)
        except RuntimeError as error:
            name = name or operation.__name__.removeprefix("_")
            raise unavailable(error, self, name) from error

    def query_list(self, operation, *args):
        return self._session.wrap_all(query(self, operation, *args))

    def exclusions(self, excluded, kind="Namespace", operation="the operation"):
        if not isinstance(excluded, Sequence) or isinstance(excluded, (str, bytes)):
            raise TypeError(f"expected a sequence of {kind.lower()}s")
        handles = []
        for element in excluded:
            if element is None:
                raise ValueError(f"{operation} takes a list holding None")
            handles.append(operand(self, element, kind, operation))
        return handles

    def imported_memberships(self, excluded):
        members = query(self, self._handle._imported_memberships, exclusions(self, excluded))
        return self._session.wrap_all(members)

    def memberships_of_visibility(self, visibility, excluded):
        if visibility is not None and not isinstance(visibility, visibility_kind):
            raise TypeError("expected VisibilityKind or None")
        ordinal = visibility.value if visibility is not None else None
        members = query(self, self._handle.memberships_of_visibility, ordinal, exclusions(self, excluded))
        return self._session.wrap_all(members)

    def visible_memberships(self, excluded, is_recursive, include_all):
        handles = exclusions(self, excluded)
        members = query(self, self._handle.visible_memberships, handles, is_recursive, include_all)
        return self._session.wrap_all(members)

    def visibility_of(self, mem):
        handle = operand(self, mem, "Membership", "Namespace.visibility_of")
        return visibility_kind(query(self, self._handle.visibility_of, handle))

    def names_of(self, element):
        handle = operand(self, element, "Element", "Namespace.names_of")
        return query(self, self._session.batch._names_of, self._handle, handle)

    def include_as_member(self, element):
        if element is None:
            return False
        handle = operand(self, element, "Element", "Package.include_as_member")
        return query(self, self._handle.include_as_member, handle)

    def include_as_exposed(self, element):
        if element is None:
            return False
        handle = operand(self, element, "Element", "ViewUsage.include_as_exposed")
        return query(self, self._session.batch._include_as_exposed, self._handle, handle)

    def resolve(self, qualified_name):
        return lookup(self, self._handle.resolve, qualified_name)

    def resolve_global(self, qualified_name):
        return lookup(self, self._handle.resolve_global, qualified_name)

    def resolve_local(self, name):
        return lookup(self, self._handle.resolve_local, name)

    def resolve_visible(self, name):
        return lookup(self, self._handle.resolve_visible, name)

    def qualification_of(self, qualified_name):
        return self._handle.qualification_of(qualified_name)

    def unqualified_name_of(self, qualified_name):
        return self._handle.unqualified_name_of(qualified_name)

    def input_parameters(self):
        return self._session.wrap_all(query(self, self._handle.input_parameters))

    def input_parameter(self, i):
        return self._session.wrap(query(self, self._handle.input_parameter, i))

    def argument(self, i):
        return self._session.wrap(query(self, self._handle.action_argument, i, name="argument"))

    def is_subaction_usage(self):
        return query(self, self._handle.is_subaction_usage)

    def is_substate_usage(self, is_parallel):
        return query(self, self._handle.is_substate_usage, is_parallel)

    def is_trigger_action(self):
        return query(self, self._handle.is_trigger_action)

    def source_feature(self):
        return self._session.wrap(query(self, self._handle.transition_source_feature, name="source_feature"))

    def trigger_payload_parameter(self):
        return self._session.wrap(query(self, self._handle.trigger_payload_parameter))

    def library_namespace(self):
        return self._session.wrap(self._handle.library_namespace())

    def is_library_element(self):
        return self._handle.library_namespace() is not None

    def member_element_id(self):
        return query(self, self._handle.member_element_id)

    def requirement_text(self):
        return query(self, self._handle.requirement_text, name="text")

    def parameter_direction(self):
        return direction_kind[self._handle.parameter_direction().upper()]

    def is_distinguishable_from(self, other):
        handle = operand(self, other, "Membership", "Membership.is_distinguishable_from")
        return query(self, self._handle.is_distinguishable_from, handle)

    def memberships(self, operation, read, namespaces, types, exclude_implied):
        excluded = (exclusions(self, namespaces, "Namespace", operation),
                    exclusions(self, types, "Type", operation), exclude_implied)
        handles = query(self, read, self._handle, excluded)
        return self._session.wrap_all(handles)

    def inherited_memberships(self, excluded_namespaces, excluded_types, exclude_implied):
        return memberships(self, "Type.inherited_memberships", self._session.batch._inherited_memberships,
                           excluded_namespaces, excluded_types, exclude_implied)

    def inheritable_memberships(self, excluded_namespaces, excluded_types, exclude_implied):
        return memberships(self, "Type.inheritable_memberships", self._session.batch._inheritable_memberships,
                           excluded_namespaces, excluded_types, exclude_implied)

    def non_private_memberships(self, excluded_namespaces, excluded_types, exclude_implied):
        return memberships(self, "Type.non_private_memberships", self._session.batch._non_private_memberships,
                           excluded_namespaces, excluded_types, exclude_implied)

    def supertypes(self, exclude_implied):
        return query_list(self, self._session.batch._supertypes, self._handle, exclude_implied)

    def all_supertypes(self):
        return query_list(self, self._session.batch._all_supertypes, self._handle)

    def specializes(self, supertype):
        handle = operand(self, supertype, "Type", "Type.specializes")
        return query(self, self._session.batch._specializes, self._handle, handle)

    def specializes_from_library(self, library_type_name):
        return query(self, self._session.batch._specializes_from_library,
                     self._handle, library_type_name)

    def direction_of(self, feature):
        return direction_of_excluding(self, feature, ())

    def remove_redefined_features(self, memberships):
        items = exclusions(self, memberships, "Membership", "Type.remove_redefined_features")
        kept = query(self, self._session.batch._remove_redefined_features, self._handle, items)
        return self._session.wrap_all(kept)

    def direction_of_excluding(self, feature, excluded):
        handle = operand(self, feature, "Feature", "Type.direction_of_excluding")
        types = exclusions(self, excluded, "Type", "Type.direction_of_excluding")
        value = query(self, _native._direction_of, self._session.batch, self._handle, handle, types)
        return None if value is None else direction_kind[value.upper()]

    def direction_for(self, type):
        operand(self, type, "Type", "Feature.direction_for")
        return direction_of(type, self)

    def multiplicities(self):
        return query_list(self, _native._multiplicities, self._session.batch, self._handle)

    def value_of(self, bound):
        if bound is not None:
            bound = operand(self, bound, "Expression", "MultiplicityRange.value_of")
        return query(self, self._handle._bound_value, bound, name="value_of")

    def has_bounds(self, lower, upper):
        lower = index(lower)
        if upper is _native.INFINITY:
            upper = None
        else:
            upper = index(upper)
            if upper < 0:
                raise ValueError("expected a natural number or sysml.INFINITY")
        return lower >= 0 and query(self, self._handle._has_bounds, lower, upper)

    def multiplicity_has_bounds(self, mult, lower, upper):
        if mult is None:
            return False
        operand(self, mult, "Multiplicity", "ControlNode.multiplicity_has_bounds")
        return has_bounds(mult, lower, upper)

    def projection(self, result):
        if result is None:
            return None
        number, units = result
        return number, [(self._session.wrap(unit), power) for unit, power in units]

    def quantity_in_reference_unit(self):
        return projection(self, self._handle.quantity_in_reference_unit())

    def evaluate_quantity(self):
        """Project free scalar arithmetic into the model's linear reference units."""
        return projection(self, query(self, self._handle.evaluate_quantity))

    def evaluate_quantity_in(self, unit):
        """Return a free scalar magnitude in a measurement unit from this model."""
        handle = operand(self, unit, "Feature", "Expression.evaluate_quantity_in")
        return query(self, self._handle.evaluate_quantity_in, handle)

    def is_model_level_evaluable(self):
        return query(self, self._session.batch._model_level_evaluable, self._handle, None,
                     name="is_model_level_evaluable")

    def model_level_evaluable(self, visited):
        handles = []
        for feature in visited:
            if feature is None:
                raise ValueError("the visited sequence contains None")
            handles.append(operand(self, feature, "Feature", "Expression.model_level_evaluable"))
        return query(self, self._session.batch._model_level_evaluable, self._handle, handles)

    def is_cartesian_product(self):
        return query(self, _native._is_cartesian_product, self._session.batch, self._handle)

    def is_owned_cross_feature(self):
        return query(self, self._handle.is_owned_cross_feature)

    def owned_cross_feature(self):
        return self._session.wrap(query(self, self._handle.owned_cross_feature))

    def typing_features(self):
        return query_list(self, self._handle.typing_features)

    def source_target_feature(self):
        return self._session.wrap(query(self, self._handle.source_target_feature))

    def is_conjugated(self):
        return self._handle.is_conjugated

    def is_reference(self):
        return self._handle.is_reference

    def referenced_feature_target(self):
        return self._session.wrap(query(self, self._handle.referenced_feature_target))

    def is_semantic(self):
        return query(self, self._session.batch._is_semantic, self._handle)

    def is_syntactic(self):
        return query(self, self._session.batch._is_syntactic, self._handle)

    def syntax_element(self):
        return self._session.wrap(query(self, self._handle.syntax_element))

    def naming_feature(self):
        return self._session.wrap(query(self, self._handle.naming_feature))

    def all_redefined_features(self):
        return query_list(self, self._session.batch._all_redefined_features, self._handle)

    def attached_connector(self):
        """The connectors, bindings, flows and interfaces that end at this feature."""
        return query_list(self, self._session.batch._attached_connector, self._handle)

    def all_redefined_features_of(self, membership):
        handle = operand(self, membership, "Membership", "Type.all_redefined_features_of")
        handles = query(self, self._session.batch._all_redefined_features_of, self._handle, handle)
        return self._session.wrap_all(handles)

    def redefines(self, redefined_feature):
        handle = operand(self, redefined_feature, "Feature", "Feature.redefines")
        return query(self, self._session.batch._redefines, self._handle, handle)

    def redefines_from_library(self, library_feature_name):
        return query(self, self._session.batch._redefines_from_library,
                     self._handle, library_feature_name)

    def as_cartesian_product(self):
        handles = query(self, _native._as_cartesian_product, self._session.batch, self._handle)
        return self._session.wrap_all(handles)

    def can_access(self, feature):
        target = operand(self, feature, "Feature", "Feature.can_access")
        return query(self, _native._can_access, self._session.batch, self._handle, target)

    def subsets_chain(self, first, second):
        a = operand(self, first, "Feature", "Feature.subsets_chain")
        b = operand(self, second, "Feature", "Feature.subsets_chain")
        return query(self, _native._subsets_chain, self._session.batch, self._handle, a, b)

    def is_featured_within(self, type):
        handle = None if type is None else operand(self, type, "Type", "Feature.is_featured_within")
        return query(self, _native._is_featured_within, self._session.batch, self._handle, handle)

    def is_featuring_type(self, type):
        handle = operand(self, type, "Type", "Feature.is_featuring_type")
        return query(self, _native._is_featuring_type, self._session.batch, self._handle, handle)

    def is_compatible_with(self, other_type):
        handle = operand(self, other_type, "Type", "Type.is_compatible_with")
        return query(self, _native._is_compatible_with, self._session.batch, self._handle, handle)

    classes["Import"].imported_memberships = imported_memberships
    classes["Namespace"].imported_memberships = imported_memberships
    classes["Namespace"].memberships_of_visibility = memberships_of_visibility
    classes["Namespace"].visible_memberships = visible_memberships
    classes["Namespace"].visibility_of = visibility_of
    classes["Namespace"].names_of = names_of
    classes["Namespace"].qualification_of = qualification_of
    classes["Namespace"].unqualified_name_of = unqualified_name_of
    classes["Namespace"].resolve = resolve
    classes["Namespace"].resolve_global = resolve_global
    classes["Namespace"].resolve_local = resolve_local
    classes["Namespace"].resolve_visible = resolve_visible
    classes["Package"].include_as_member = include_as_member
    classes["ViewUsage"].include_as_exposed = include_as_exposed
    classes["ActionUsage"].input_parameters = input_parameters
    classes["ActionUsage"].input_parameter = input_parameter
    classes["ActionUsage"].argument = argument
    classes["ActionUsage"].is_subaction_usage = is_subaction_usage
    classes["StateUsage"].is_substate_usage = is_substate_usage
    classes["AcceptActionUsage"].is_trigger_action = is_trigger_action
    classes["TransitionUsage"].source_feature = source_feature
    classes["TransitionUsage"].trigger_payload_parameter = trigger_payload_parameter
    classes["Element"].library_namespace = library_namespace
    classes["Element"].is_library_element = property(is_library_element)
    classes["ParameterMembership"].parameter_direction = parameter_direction
    classes["Membership"].member_element_id = property(member_element_id)
    classes["OwningMembership"].owned_member_element_id = property(member_element_id)
    classes["RequirementDefinition"].text = property(requirement_text)
    classes["RequirementUsage"].text = property(requirement_text)
    classes["Membership"].is_distinguishable_from = is_distinguishable_from
    classes["Type"].inherited_memberships = inherited_memberships
    classes["Type"].inheritable_memberships = inheritable_memberships
    classes["Type"].non_private_memberships = non_private_memberships
    classes["Type"].supertypes = supertypes
    classes["Type"].all_supertypes = all_supertypes
    classes["Type"].specializes = specializes
    classes["Type"].specializes_from_library = specializes_from_library
    classes["Type"].direction_of = direction_of
    classes["Type"].direction_of_excluding = direction_of_excluding
    classes["Type"].remove_redefined_features = remove_redefined_features
    classes["Feature"].direction_for = direction_for
    classes["Type"].multiplicities = multiplicities
    classes["MultiplicityRange"].value_of = value_of
    classes["MultiplicityRange"].has_bounds = has_bounds
    classes["ControlNode"].multiplicity_has_bounds = multiplicity_has_bounds
    classes["Expression"].quantity_in_reference_unit = quantity_in_reference_unit
    classes["Expression"].evaluate_quantity = evaluate_quantity
    classes["Expression"].evaluate_quantity_in = evaluate_quantity_in
    classes["Expression"].is_model_level_evaluable = property(is_model_level_evaluable)
    classes["Function"].is_model_level_evaluable = property(is_model_level_evaluable)
    classes["Expression"].model_level_evaluable = model_level_evaluable
    classes["Feature"].is_cartesian_product = is_cartesian_product
    classes["Feature"].is_owned_cross_feature = is_owned_cross_feature
    classes["Feature"].owned_cross_feature = owned_cross_feature
    classes["Feature"].typing_features = typing_features
    classes["FeatureChainExpression"].source_target_feature = source_target_feature
    classes["Usage"].is_reference = property(is_reference)
    classes["Usage"].referenced_feature_target = referenced_feature_target
    classes["MetadataFeature"].is_semantic = is_semantic
    classes["MetadataFeature"].is_syntactic = is_syntactic
    classes["MetadataFeature"].syntax_element = syntax_element
    classes["Feature"].naming_feature = naming_feature
    classes["Feature"].all_redefined_features = all_redefined_features
    classes["Feature"].attached_connector = property(attached_connector)
    classes["Type"].all_redefined_features_of = all_redefined_features_of
    classes["Feature"].redefines = redefines
    classes["Feature"].redefines_from_library = redefines_from_library
    classes["Type"].is_conjugated = property(is_conjugated)
    classes["Type"].is_compatible_with = is_compatible_with
    # Usage derives variability even through the inherited KerML spelling.
    classes["Usage"].may_time_vary = property(classes["Feature"].is_variable.fget)
    classes["Usage"].is_variable = classes["Usage"].may_time_vary
    classes["Feature"].as_cartesian_product = as_cartesian_product
    classes["Feature"].is_featuring_type = is_featuring_type
    classes["Feature"].can_access = can_access
    classes["Feature"].subsets_chain = subsets_chain
    classes["Feature"].is_featured_within = is_featured_within
