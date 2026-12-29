"""Typed relationship edits. Validate the Python arguments before locking the model."""

from . import _native
from ._elements import refusal
from ._links import ENDPOINTS


def _wrong_kind(edge, side, values, classes):
    """What a stored end needs, if one of these elements is something else."""
    needed = edge._session.batch.end_kind(edge._handle, side)
    for value in values:
        if needed is not None and not isinstance(value, classes[needed]):
            return f"it takes elements of kind {needed}, not {type(value).__name__}"
    return None


def _end_reason(edge, values, current, classes):
    """Why the ends of this relationship cannot become these elements, if that is known."""
    kind = type(edge).__name__
    if isinstance(edge, (classes["Connector"], classes["Association"])):
        return f"a {kind} relates what its end features stand for, so change these"
    if len(set(values)) < len(values):
        return "an element appears twice"
    if not isinstance(edge, classes["Dependency"]):
        if len(values) > 1:
            return f"a {kind} has one"
        if current:
            return "it has one already, so assign a list with the new one"
    elif current and values[0] in current:
        return "the element is there already"
    return None


def _end_setter(name, side, classes):
    assign = _native.Batch.set_source if side == "source" else _native.Batch.set_target

    def write(self, value):
        if value is not None:
            self._session.check_element(value)
        try:
            assign(self._session.batch, self._handle, None if value is None else value._handle)
        except ValueError:
            kind = type(self).__name__
            if side == "target" and isinstance(self, classes["OwningMembership"]):
                raise ValueError(f"the member of this {kind} is the element that it owns") from None
            reason = value is not None and _wrong_kind(self, side, [value], classes)
            if reason:
                raise ValueError(
                    f"unexpected metaclass for {kind}.{name}, {reason} (WrongKind)") from None
            raise

    return write


def _containment(cls, name, child_type, related):
    def checked(self, value):
        if not isinstance(value, child_type):
            raise TypeError(f"expected a {child_type.__name__}")
        self._session.check_element(value)
        return value._handle

    def replace(self, values):
        handles = []
        for value in values:
            if value is None:
                raise _native.InvalidContainmentError("null child")
            handle = checked(self, value)
            # What an edit has withdrawn is derived again, like the implied
            # elements that the list still holds.
            if not value.is_stale:
                handles.append(handle)
        self._session.batch.set_containment(self._handle, handles, related=related)

    def update(self, value, add):
        if not self._session.batch.editable:
            raise AttributeError("read-only element")
        child = None if value is None else checked(self, value)
        try:
            self._session.batch.edit_owned_relationship(
                self._handle, child, add=add, related=related)
        except ValueError as error:
            raise refusal(error, self, value) from None

    def add(self, value):
        """Append or move a child without changing its identity."""
        update(self, value, True)

    def remove(self, value):
        """Detach a child without deleting it from the model."""
        update(self, value, False)

    setattr(cls, name, getattr(cls, name).setter(replace))
    setattr(cls, "add_" + name, add)
    setattr(cls, "remove_" + name, remove)


def _end_list(cls, name, source, classes):
    read = getattr(cls, name).fget

    def edit(self, values, append):
        if not self._session.batch.editable:
            raise AttributeError("read-only element")
        values, handles = list(values), []
        for value in values:
            if value is None:
                raise ValueError(f"{cls.__name__}.{name} refuses None")
            self._session.check_element(value)
            handles.append(value._handle)
        try:
            self._session.batch.edit_end(self._handle, handles, source=source, append=append)
        except ValueError as error:
            reason = refusal(error, self, *values)
            if reason is error:
                side = "source" if source else "target"
                reason = (_end_reason(self, values, append and read(self), classes)
                          or _wrong_kind(self, side, values, classes) or error)
            raise ValueError(f"{cls.__name__}.{name} refuses this edit ({reason})") from error

    def replace(self, values):
        edit(self, values, False)

    def add(self, value):
        edit(self, [value], True)

    setattr(cls, name, getattr(cls, name).setter(replace))
    setattr(cls, "add_" + name, add)


def install(classes):
    for owner, name, side in ENDPOINTS:
        cls = classes[owner]
        setattr(cls, name, getattr(cls, name).setter(_end_setter(name, side, classes)))

    element, relationship = classes["Element"], classes["Relationship"]
    _containment(element, "owned_relationship", relationship, related=False)
    _containment(relationship, "owned_related_element", element, related=True)
    _end_list(relationship, "source", source=True, classes=classes)
    _end_list(relationship, "target", source=False, classes=classes)
    _end_list(classes["Dependency"], "client", source=True, classes=classes)
    _end_list(classes["Dependency"], "supplier", source=False, classes=classes)
