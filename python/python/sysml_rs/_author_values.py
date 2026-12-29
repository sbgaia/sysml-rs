"""Construct explicit value expressions and evaluate an owned feature value."""

from dataclasses import dataclass
import math

from ._authoring import _check_attached, _graph, _own, _writable
from ._elements import classes
from ._evaluation import EvaluationResult, EvaluationStatus

Feature = classes["Feature"]
_LITERALS = {
    int: classes["LiteralInteger"],
    float: classes["LiteralRational"],
    bool: classes["LiteralBoolean"],
    str: classes["LiteralString"],
}


@dataclass(frozen=True, slots=True)
class ExpressionPlan:
    """An arithmetic expression for add_attribute. Start with expr(feature).

    Each use creates a new expression tree with references to the original
    features. Building the plan leaves the model untouched. The builder
    accepts up to 128 nested arithmetic operators.
    """

    __module__ = "sysml_rs.model"

    _operator: str
    _arguments: tuple

    def __neg__(self):
        return ExpressionPlan("-", (self,))

    def __add__(self, other):
        return ExpressionPlan("+", (self, other))

    def __radd__(self, other):
        return ExpressionPlan("+", (other, self))

    def __sub__(self, other):
        return ExpressionPlan("-", (self, other))

    def __rsub__(self, other):
        return ExpressionPlan("-", (other, self))

    def __mul__(self, other):
        return ExpressionPlan("*", (self, other))

    def __rmul__(self, other):
        return ExpressionPlan("*", (other, self))

    def __truediv__(self, other):
        return ExpressionPlan("/", (self, other))

    def __rtruediv__(self, other):
        return ExpressionPlan("/", (other, self))


def expr(feature):
    """Refer to a feature in a value such as expr(count) * 2 + 3."""
    if not isinstance(feature, Feature):
        raise TypeError("expected a feature")
    return ExpressionPlan("", (feature,))


expr.__module__ = ExpressionPlan.__module__


def _unit(graph, unit):
    if isinstance(unit, str):
        if graph._session.batch.is_bound:
            return graph.require(unit, Feature)
        # During edits the global index is unavailable. Follow explicit
        # memberships only, including short names such as kg for kilogram.
        namespaces = [s.root for s in graph.sources if s.root is not None]
        for name in unit.split("::"):
            matches = [
                member.member_element
                for owner in namespaces if isinstance(owner, classes["Namespace"])
                for member in owner.owned_membership
                if name and name in (member.member_name, member.member_short_name)
            ]
            if len(matches) != 1 or matches[0] is None:
                raise LookupError(f"expected a unique explicit unit {unit!r} during edits")
            namespaces = matches
        unit = namespaces[0]
    if not isinstance(unit, Feature):
        raise TypeError("expected a unit feature or its qualified name")
    graph._session.check_element(unit)
    return unit


def _check_numeric(graph, value, depth=0):
    # Each operator adds several containment levels. Refuse deep plans
    # before the recursive builder starts allocating model elements.
    if depth > 128:
        raise ValueError("expression plan exceeds 128 nested operators")
    if isinstance(value, ExpressionPlan):
        op, args = value._operator, value._arguments
        if type(op) is not str or type(args) is not tuple:
            raise TypeError("expected an immutable expression plan")
        if not op and len(args) == 1 and isinstance(args[0], Feature):
            _check_attached(graph, args[0])
            return
        if not (op == "-" and len(args) == 1 or op in ("+", "-", "*", "/") and len(args) == 2):
            raise ValueError("invalid expression plan")
        for arg in args:
            _check_numeric(graph, arg, depth + 1)
    elif type(value) is float:
        if not math.isfinite(value):
            raise ValueError("expected a finite number")
    elif type(value) is not int:
        raise TypeError("expected a number or an expression plan")


def _negative(value):
    if type(value) is float:
        return math.copysign(1, value) < 0
    return type(value) is int and value < 0


def prepare(graph, value, unit):
    """Check all inputs before the owner creates an attribute."""
    if unit is None and type(value) in (str, bool):
        if type(value) is str:
            value.encode("utf-8")
    else:
        _check_numeric(graph, value)
    if unit is not None:
        unit = _unit(graph, unit)
        _check_attached(graph, unit)
        # Unary minus applies to the whole quantity in -1.5[SI::kg].
        negative = _negative(value)
        value = ExpressionPlan("[", (abs(value) if negative else value, expr(unit)))
        if negative:
            value = -value

    def initialize(attribute, link=None):
        if link is None:
            _own(graph, attribute, classes["FeatureValue"], _build(graph, value))
        elif type(link.value) is _LITERALS.get(type(value)) and not _negative(value):
            link.value.value = value
        else:
            link.owned_related_element = [_build(graph, value)]

    return initialize


def set_value(self, value, *, unit=None):
    """Set the owned value, preserving its FeatureValue and flags.

    A literal of the same kind is updated in place. Replacing an expression
    detaches its old tree. Other references to this attribute stay live.
    """
    from .model import SourceRole

    graph = _graph(self, classes["AttributeUsage"])
    _writable(graph)
    if _check_attached(graph, self).role is SourceRole.LIBRARY:
        raise AttributeError("read-only library owner")
    link = self.owned_feature_value
    if link is not None:
        _check_attached(graph, link)
        if link.value is None or len(link.owned_related_element) != 1:
            raise ValueError("expected a feature value owning one expression")
    initialize = prepare(graph, value, unit)
    with graph.edit():
        initialize(self, link)


def _with_result(graph, expression):
    from .model import FeatureDirectionKind

    result = graph.create(Feature)
    result.direction = FeatureDirectionKind.OUT
    _own(graph, expression, classes["ReturnParameterMembership"], result)
    return expression


def _build(graph, value):
    from .model import FeatureDirectionKind

    if _negative(value):
        value = ExpressionPlan("-", (-value,))
    if not isinstance(value, ExpressionPlan):
        literal = graph.create(_LITERALS[type(value)])
        literal.value = value
        return literal
    if not value._operator:
        reference = graph.create(classes["FeatureReferenceExpression"])
        link = graph.create(classes["Membership"])
        link.member_element = value._arguments[0]
        reference.add_owned_relationship(link)
        return _with_result(graph, reference)
    expression = graph.create(classes["OperatorExpression"])
    expression.operator = value._operator
    for argument in value._arguments:
        parameter = graph.create(Feature)
        parameter.direction = FeatureDirectionKind.IN
        _own(graph, parameter, classes["FeatureValue"], _build(graph, argument))
        _own(graph, expression, classes["ParameterMembership"], parameter)
    return _with_result(graph, expression)


def _value(feature):
    link = feature.owned_feature_value
    return None if link is None else link.value


def evaluate_value(self, *, all_members_listed=False):
    """Evaluate the owned value as a calculation. An absent value gives None."""
    value = _value(self)
    if value is not None:
        return value.evaluate_calculation(all_members_listed=all_members_listed)
    return None


def try_evaluate_value(self, *, all_members_listed=False):
    """Report the calculation outcome. An absent value is not evaluable."""
    value = _value(self)
    if value is None:
        return EvaluationResult(EvaluationStatus.NOT_EVALUABLE)
    return value.try_evaluate_calculation(all_members_listed=all_members_listed)


def install(classes):
    convert = classes["Expression"].evaluate_quantity_in

    def evaluate_quantity_in(self, unit):
        """Evaluate this expression or owned value in the requested unit.

        Pass a Feature or a qualified name such as "SI::kg". Bare names
        raise TypeError because evaluation has no implicit unit namespace.
        """
        from .model import Model

        if isinstance(unit, str) and "::" not in unit:
            raise TypeError("expected a unit Feature or a qualified name such as 'SI::kg'")
        unit = _unit(Model(self._session), unit)
        value = self if isinstance(self, classes["Expression"]) else _value(self)
        return None if value is None else convert(value, unit)

    classes["AttributeUsage"].set_value = set_value
    Feature.evaluate_value = evaluate_value
    Feature.try_evaluate_value = try_evaluate_value
    Feature.evaluate_quantity_in = classes["Expression"].evaluate_quantity_in = evaluate_quantity_in
