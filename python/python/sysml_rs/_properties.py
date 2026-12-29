"""Model descriptors backed by typed property selectors."""

from enum import Enum
from operator import index

from . import _native
from ._links import BOOLEANS, ENUMERATIONS, LINKS, LITERALS, TEXTS
from ._lists import ASSIGNABLE, MemberList


def _integer_value(self):
    digits = self._handle.literal_integer_text
    try:
        return int(digits)
    except ValueError:
        # Validated KerML integers can exceed Python's decimal string limit.
        # Decimal constructs the exact number without changing that process setting.
        from decimal import Decimal
        return int(Decimal(digits))


def _set_integer_value(self, value):
    self._session.batch.set_literal(self._handle, index(value))


def install(classes, unavailable, module):
    enums = {name: Enum(name, values, module=module) for name, values in LITERALS.items()}

    def descriptor(name, operation):
        def read(self):
            try:
                return operation(self)
            except RuntimeError as error:
                raise unavailable(error, self, name) from error

        return property(read)

    def link(name, slot, many, on_demand, assignable):
        members = name in {"owned_member", "member"}
        if not many and not on_demand:
            return descriptor(name, lambda self: self._link(slot))

        def read(self):
            try:
                items = self._query_links(slot) if on_demand else self._links(slot)
            except RuntimeError as error:
                raised = unavailable(error, self, name)
                if not many:
                    raised.known = None
                raise raised from error
            if assignable is not None:
                return assignable(items)
            if many:
                if members and self._session.batch.editable:
                    return MemberList(items)
                return items
            if not items:
                return None
            (item,) = items
            return item

        if members:
            read.__doc__ = (
                "Derived members. Editable models return a read-only list snapshot. "
                "Call list(...) for a mutable copy or use the owner's add methods.")
        return property(read)

    def enumerator(name, slot, enum):
        def read(self):
            ordinal = self._session.batch._enumerator(self._handle, slot)
            return enum(ordinal) if ordinal is not None else None

        def write(self, value):
            if value is not None and not isinstance(value, enum):
                raise TypeError(f"expected {enum.__name__}")
            self._session.batch._set_enumerator(
                self._handle, slot, None if value is None else value.value)

        return descriptor(name, read).setter(write)

    def text(name, slot):
        def write(self, value):
            self._session.batch._set_text(self._handle, slot, value)

        return descriptor(name, lambda self: self._handle._text(slot)).setter(write)

    def flag(name, slot):
        def write(self, value):
            self._session.batch._set_boolean(self._handle, slot, value)

        return descriptor(name, lambda self: self._handle._boolean(slot)).setter(write)

    queries = frozenset(_native.Batch._completion_queries())
    for slot, (owner, name, many) in enumerate(LINKS):
        setattr(classes[owner], name, link(name, slot, many, slot in queries, ASSIGNABLE.get((owner, name))))
        if owner == "Namespace" and name in {"member", "membership"}:
            setattr(classes["Type"], name, link(name, slot, many, True, None))
    for slot, (owner, name) in enumerate(TEXTS):
        setattr(classes[owner], name, text(name, slot))
    for slot, (owner, name) in enumerate(BOOLEANS):
        setattr(classes[owner], name, flag(name, slot))
    for slot, (owner, name, key) in enumerate(ENUMERATIONS):
        setattr(classes[owner], name, enumerator(name, slot, enums[key]))
    classes["Feature"].owned_feature_value = descriptor(
        "owned_feature_value", lambda self: self._session.wrap(self._handle.owned_feature_value))

    classes["LiteralInteger"].value = descriptor("value", _integer_value).setter(_set_integer_value)
    classes["LiteralRational"].value = descriptor(
        "value", lambda self: self._handle.literal_rational).setter(
            lambda self, value: self._session.batch.set_rational(self._handle, value))

    def rename(short):
        def write(self, name):
            try:
                self._session.batch.set_member_name(self._handle, name, short=short)
            except ValueError as error:
                if isinstance(self, classes["OwningMembership"]):
                    error.add_note("This membership takes its names from the element it owns.")
                raise

        return write

    classes["Membership"].member_name = descriptor(
        "member_name", lambda self: self._handle.member_name).setter(rename(short=False))
    classes["Membership"].member_short_name = descriptor(
        "member_short_name", lambda self: self._handle.member_short_name).setter(rename(short=True))
    classes["OwningMembership"].owned_member_name = descriptor(
        "owned_member_name", lambda self: self._handle.owned_member_names[0])
    classes["OwningMembership"].owned_member_short_name = descriptor(
        "owned_member_short_name", lambda self: self._handle.owned_member_names[1])
    return enums
