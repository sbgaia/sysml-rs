"""Evaluation of expressions and the values it gives.

The model module exports the public names, so they carry its name.
"""

import builtins as _builtins
from dataclasses import dataclass, field as _field
from enum import Enum

from . import _native, _reflection
from ._elements import Element, QueryUnavailableError, _place, classes as _classes

Feature, Type = _classes["Feature"], _classes["Type"]


class NotImplementedError(_builtins.NotImplementedError, QueryUnavailableError):
    """The evaluator does not implement this expression or operation."""

    __module__ = "sysml_rs.model"


class TransientFeatureKind(Enum):
    __module__ = "sysml_rs.model"

    TARGET = 0
    INVOCATION = 1
    CHAIN = 2


@dataclass(frozen=True, slots=True)
class TransientFeature:
    """A temporary receiver or constructed value.

    For a constructed target, type is its result feature and fields pairs
    each supplied feature with its argument values in source order. A supplied
    feature whose value the model leaves open is in open_fields instead.
    evaluate_feature also reads those that no argument supplies.
    """

    type: Type | None
    kind: TransientFeatureKind = TransientFeatureKind.TARGET
    _values: tuple = ()
    fields: tuple[tuple[Feature, tuple[object, ...]], ...] = ()
    open_fields: tuple[Feature, ...] = ()
    # The expression, whether all members are listed and the way to this value.
    _origin: tuple | None = _field(default=None, repr=False, compare=False)

    __module__ = "sysml_rs.model"

    @property
    def values(self):
        return list(self._values)

    def evaluate_feature(self, feature):
        """Read any feature of a constructed value, such as one with a default.

        This is for an answer of evaluate_calculation() and gives the values
        of the chain (new T(x = 5)).feature in its place. A default counts
        unless something else gives the feature a value. If the model leaves
        the value open, a QueryUnavailableError tells why. The expression is
        evaluated again, on the model as it is now.
        """
        if self._origin is None:
            raise ValueError("expected a constructed value from evaluate_calculation()")
        if not isinstance(feature, Feature):
            raise TypeError("expected a feature")
        expression, listed, steps, index = self._origin
        expression._session.check_element(feature)
        steps = [*steps, (index, feature)]
        return _evaluate(
            expression, "evaluate_feature", expression._handle.evaluate_calculation, listed,
            [(i, f._handle) for i, f in steps], owner="TransientFeature", origin=(expression, listed, steps))


@dataclass(frozen=True, slots=True)
class EvaluatedQuantity:
    """A measured value, pairing each reference unit of the model with its nonzero power."""

    number: int | float | complex
    units: tuple[tuple[Element, int | float], ...]

    __module__ = "sysml_rs.model"


def _metaclass_feature(self):
    element = self._handle._metaclass_feature()
    return None if element is None else MetaclassFeature._of(self._session.wrap(element))


_classes["MetadataAccessExpression"].metaclass_feature = _metaclass_feature


def _evaluation_values(session, values, origin=None):
    """Convert one answer, keeping one object per temporary instance.

    origin has the expression, whether all members are listed and the steps to
    these values, each an index and the feature that is read there.
    """
    shared = {}
    return [_evaluation_value(session, value, shared, origin and (*origin, i))
            for i, value in enumerate(values)]


def _evaluation_value(session, value, shared, origin=None):
    if isinstance(value, _native.BatchElement):
        return session.wrap(value)
    if isinstance(value, _native.MetaclassFeature):
        return MetaclassFeature._of(session.wrap(value.element))
    if isinstance(value, _native.EvaluatedQuantity):
        return EvaluatedQuantity(
            value.number, tuple((session.wrap(unit), power) for unit, power in value.units))
    if isinstance(value, _native.EvaluationTarget):
        identity = value.identity
        if identity is not None and identity in shared:
            return shared[identity]
        fields = []
        for feature, values in value.fields:
            feature, inner = session.wrap(feature), None
            if origin is not None:
                expression, listed, steps, index = origin
                inner = expression, listed, [*steps, (index, feature)]
            fields.append((feature, tuple(
                _evaluation_value(session, v, shared, inner and (*inner, i))
                for i, v in enumerate(values))))
        result = TransientFeature(
            session.wrap(value.ty), TransientFeatureKind[value.kind],
            tuple(_evaluation_value(session, v, shared) for v in value.values), tuple(fields),
            tuple(session.wrap_all(value.open_fields)), origin)
        if identity is not None:
            shared[identity] = result
        return result
    return value


def _evaluate(self, operation, evaluate, *args, owner="Expression", origin=None):
    try:
        answer = evaluate(*args)
    except RuntimeError as error:
        raise QueryUnavailableError(f"{owner}.{operation}: {error}") from error
    if answer is None or answer.status == "not_evaluable":
        return None
    if answer.status == "unresolved":
        site = answer.unresolved
        context = "chain" if site.kind in {"FeatureChaining", "FeatureChainExpression"} else "reference"
        name = answer.unresolved_name
        name = "" if name is None else f" {name!r}"
        raise QueryUnavailableError(f"{owner}.{operation}: unresolved {context}{name} ({site.kind})")
    if answer.status in ("unsupported", "too_close"):
        error = NotImplementedError if answer.status == "unsupported" else QueryUnavailableError
        reason = _open_reason(origin)
        raise error(f"{owner}.{operation}: {answer.status.replace('_', ' ')}" + (f", {reason}" if reason else ""))
    if answer.status != "values":
        raise QueryUnavailableError(f"{owner}.{operation}: {answer.status}")
    return _evaluation_values(self._session, answer.values, origin)


class EvaluationStatus(Enum):
    __module__ = "sysml_rs.model"

    VALUES = "values"
    UNBOUNDED = "unbounded"
    NOT_EVALUABLE = "not_evaluable"
    UNRESOLVED = "unresolved"
    UNSUPPORTED = "unsupported"
    TOO_CLOSE = "too_close"
    PENDING = "pending"


@dataclass(frozen=True, slots=True)
class EvaluationResult:
    """A null expression yields an empty tuple. An unavailable value yields None."""

    status: EvaluationStatus
    values: tuple[object, ...] | None = None
    unresolved: Element | None = None
    unresolved_name: str | None = _field(default=None, compare=False)
    _origin: tuple | None = _field(default=None, compare=False, repr=False)

    __module__ = "sysml_rs.model"

    @property
    def reason(self) -> str | None:
        """Which element leaves the answer open, and why. It is worked out when you read it, so after an edit it is about
        the model as it is now, and None if that has an answer."""
        return _open_reason(self._origin)


def _open_reason(origin):
    if origin is None or origin[2]:
        return None
    expression, listed, _ = origin
    found = expression._handle.open_reason(listed)
    if not found:
        return None
    element, why, other = found
    place = lambda handle: _place(expression._session.wrap(handle))
    return f"{place(element)} {why}" + (f" {place(other)}" if other else "")


def _target(self, target):
    """The element to evaluate on, and whether it stands for its metaclass feature."""
    if target is None:
        return None, False
    self._session.check_element(target)
    if isinstance(target, MetaclassFeature):
        return target.element._handle, True
    return target._handle, False


def _try_evaluate(self, target=None):
    """Report the evaluation outcome, including the first unresolved reference.

    Invalid inputs, edits awaiting refresh and resource limits still raise.
    """
    return _evaluation_result(self, "try_evaluate", self._handle._evaluate,
                              self._session.batch, *_target(self, target))


def _try_evaluate_calculation(self, *, all_members_listed=False):
    """Run a calculation and return its outcome, including any unresolved operand.

    With all_members_listed=True you assert that the model lists every member of its collections.
    """
    listed = bool(all_members_listed)
    return _evaluation_result(self, "try_evaluate_calculation", self._handle.evaluate_calculation,
                              listed, origin=(self, listed, []))


def _evaluation_result(self, operation, evaluate, *args, origin=None):
    try:
        answer = evaluate(*args)
    except _native.PendingQueryError:
        return EvaluationResult(EvaluationStatus.PENDING)
    except RuntimeError as error:
        raise QueryUnavailableError(f"Expression.{operation}: {error}") from error
    status = EvaluationStatus(answer.status)
    if status is EvaluationStatus.VALUES:
        return EvaluationResult(
            status, tuple(_evaluation_values(self._session, answer.values, origin)))
    if status is EvaluationStatus.UNRESOLVED:
        return EvaluationResult(status, unresolved=self._session.wrap(answer.unresolved),
                                unresolved_name=answer.unresolved_name)
    return EvaluationResult(status, _origin=origin)


def _evaluate_target(self, target, operation):
    return _evaluate(self, operation, self._handle._evaluate,
                     self._session.batch, *_target(self, target))


def _evaluate_expression(self, target=None):
    """Evaluate the expression, optionally on a target in the same model."""
    return _evaluate_target(self, target, "evaluate")


def _read_feature(self, evaluate, base_feature):
    if base_feature is None:
        raise ValueError("base_feature is required")
    if not isinstance(base_feature, _classes["Feature"]):
        raise TypeError("expected a feature")
    self._session.check_element(base_feature)
    return _evaluate(self, "evaluate_feature", evaluate, self._session.batch, base_feature._handle,
                     owner="MetadataFeature")


def _evaluate_feature(self, base_feature):
    """Read a role in this metadata's context, or return None for an absent valuation."""
    return _read_feature(self, self._handle._evaluate_feature, base_feature)


MetaclassFeature = _reflection.define(
    _classes["MetadataFeature"], QueryUnavailableError, _read_feature, Element.__module__)


def _evaluate_calculation(self, *, all_members_listed=False):
    """Run a calculation on the features of the model.

    With all_members_listed=True you assert that the model lists every member of its collections:
    `part parts[*]` then has exactly the parts that subset it.
    """
    listed = bool(all_members_listed)
    return _evaluate(self, "evaluate_calculation", self._handle.evaluate_calculation, listed,
                     origin=(self, listed, []))


def _of_type(self, metaclass):
    """Select matching elements at and below this one in containment order."""
    return self._session.of_type(metaclass, root=self._handle)


def _check_condition(self, target):
    values = _evaluate_target(self, target, "check_condition")
    return values is not None and len(values) == 1 and values[0] is True


_classes["Element"].of_type = _of_type
_classes["MetadataFeature"].evaluate_feature = _evaluate_feature
_classes["Expression"].evaluate = _evaluate_expression
_classes["Expression"].try_evaluate = _try_evaluate
_classes["Expression"].evaluate_calculation = _evaluate_calculation
_classes["Expression"].try_evaluate_calculation = _try_evaluate_calculation
_classes["Expression"].check_condition = _check_condition


def quantity_in_reference_unit(quantity):
    """Project a quantity expression into its model-declared reference units."""
    if not isinstance(quantity, _classes["Expression"]):
        raise TypeError("expected an expression")
    projection = quantity.quantity_in_reference_unit()
    if projection is None:
        return None
    number, units = projection

    # The compatibility projection traditionally returns float exponents.
    # Preserve the integer when conversion would change the physical unit.
    def exponent(power):
        real = float(power)
        return real if real == power else power

    return number, [(unit, exponent(power)) for unit, power in units]


quantity_in_reference_unit.__module__ = Element.__module__
