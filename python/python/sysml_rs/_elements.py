"""The element classes of the typed model, one for each metaclass.

The model module exports them, so they carry its name.
"""

from functools import wraps

from . import _native
from ._bases import BASES
from ._lists import ASSIGNABLE


class ForeignElementError(ValueError):
    __module__ = "sysml_rs.model"


class QueryUnavailableError(Exception):
    """An answer that the model does not have.

    When an unresolved name can change a list, known holds the elements that
    it contains in any case. It is None for every other query and cause.
    The text names the element, what was asked and the missing name.
    """

    __module__ = "sysml_rs.model"
    known = None
    _asked = None

    # Many callers catch the error without reading it, so the text waits.
    def __str__(self):
        text = super().__str__()
        if self._asked is None:
            return text
        element, name, wanted = self._asked
        whole = not isinstance(element, Element)
        if "pending" in text and "unresolved name" not in text:
            if wanted is None:
                missing = _or_none(element._handle._missing_name)
            else:
                handle = element._session.batch if whole or name == "resolve_global" \
                    else element._handle
                missing = _or_none(lambda: handle._missing_name_of_lookup(wanted))
            if missing is not None:
                text += f": unresolved name {missing!r}"
        if wanted is not None:
            name += f" {wanted!r}"
        return f"{name}: {text}" if whole else f"{name} of {_place(element)}: {text}"


def _or_none(read):
    try:
        return read()
    except (RuntimeError, ValueError):
        return None


def _place(element):
    """The qualified name of an element, or its kind and nearest line."""
    name = _or_none(lambda: element._handle.qualified_name)
    if name is not None:
        return name
    # A generated element has no text, but one that contains it does.
    handle = element._handle
    while handle is not None and _or_none(lambda: handle.location and handle.span) is None:
        handle = _or_none(lambda: handle.parent)
    if handle is None:
        return repr(element)
    session = element._session
    source = session.source(session.successful[handle.location[0]])
    place = source.line_column(handle.span[0])
    return f"{element!r} in {source.name}" + ("" if place is None else f":{place[0]}")


def unavailable(error, element, name, wanted=None):
    """Translate the native error of a query, with the part of a list it knows."""
    result = QueryUnavailableError(str(error))
    result._asked = element, name, wanted
    known = getattr(error, "known", None)
    if known is not None:
        result.known = tuple(element._session.wrap_all(known))
    return result


def refusal(error, *elements):
    """The refusal of an edit, with the reason if one of the elements is implied."""
    if type(error) is not ValueError:
        return error
    for element in elements:
        if not isinstance(element, Element):
            continue
        kind = type(element).__name__
        if element.is_stale:
            return ValueError(f"this {kind} was implied and an edit has withdrawn it. "
                              "Read it again from its owner after refresh")
        if element._handle.is_generated:
            owner = element.owning_related_element or element.owning_relationship
            return ValueError(f"the {kind} of {type(owner).__name__} {owner.path()} is implied. "
                              "The model derives it again after each edit, so it cannot be "
                              "changed, moved or assigned")
    return error


def _name_query(read):
    @wraps(read)
    def project(self):
        try:
            return read(self)
        except RuntimeError as error:
            raise unavailable(error, self, read.__name__) from error
    return project


class Element(_native.ElementBase):
    __module__ = "sysml_rs.model"
    __slots__ = ()

    def __setattr__(self, key, value):
        descriptor = getattr(type(self), key, None)
        if descriptor is None:
            raise AttributeError(f"{type(self).__name__} has no property {key}")
        if not (isinstance(descriptor, property) and descriptor.fset
                and self._session.batch.editable):
            raise AttributeError(f"read-only element property {key}")
        try:
            descriptor.fset(self, value)
        except (TypeError, ValueError) as error:
            values = value if isinstance(value, (list, tuple)) else (value,)
            reason = refusal(error, self, *values)
            reason.add_note(
                f"Cannot set {type(self).__name__}.{key} from {type(value).__name__}.")
            if reason is error:
                raise
            raise reason from error

    def __delattr__(self, key):
        raise AttributeError("read-only element")

    def __repr__(self):
        name = type(self).__name__
        if self.is_stale:
            return f"<{name}, retired>"
        declared = self.declared_name or self.declared_short_name
        return f"<{name}>" if declared is None else f"<{name} {declared!r}>"

    @property
    def is_stale(self):
        """Whether an edit retired this generated element from the model."""
        return self._handle.is_stale

    @property
    def unresolved_references(self):
        """The references written in this element that found no target.

        The relationship that states a name holds it, such as the typing in
        `part p : Missing`, whose type is then None.
        """
        return [self._session.reference(i) for i in self._handle._unresolved_references()]

    @property
    @_name_query
    def element_id(self):
        return self._handle.element_id

    @property
    def alias_ids(self):
        return ASSIGNABLE["Element", "alias_ids"](self._handle.alias_ids)

    @alias_ids.setter
    def alias_ids(self, values):
        self._session.batch.set_alias_ids(self._handle, values)

    @property
    def declared_name(self):
        return self._handle.declared_name

    @declared_name.setter
    def declared_name(self, value):
        self._session.batch.set_name(self._handle, value)

    @property
    def declared_short_name(self):
        return self._handle.declared_short_name

    @declared_short_name.setter
    def declared_short_name(self, value):
        self._session.batch.set_name(self._handle, value, short=True)

    @property
    @_name_query
    def name(self):
        return self._handle.effective_name

    @property
    @_name_query
    def short_name(self):
        return self._handle.effective_short_name

    @property
    @_name_query
    def qualified_name(self):
        return self._handle.qualified_name

    def effective_name(self):
        return self.name

    def effective_short_name(self):
        return self.short_name

    @_name_query
    def path(self):
        return self._handle.path()

    @_name_query
    def escaped_name(self):
        return self._handle.escaped_name()

    @property
    def parent(self):
        return self._session.wrap(self._handle.parent)

    @property
    def children(self):
        return self._session.wrap_all(self._handle.children)


classes = {"Element": Element}


def _metaclass(name):
    if name not in classes:
        bases = tuple(_metaclass(n) for n in BASES[name])
        classes[name] = type(name, bases, {"__slots__": (), "__module__": Element.__module__})
    return classes[name]


# BASES must match the order of the Rust Kind discriminants.
for _index, _name in enumerate(BASES):
    _metaclass(_name)._metaclass_id = _index
