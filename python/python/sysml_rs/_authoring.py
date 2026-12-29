"""Create explicit SysML members through their owners."""

from contextlib import contextmanager
import os

from ._elements import ForeignElementError


def new(*, name="model.sysml", libraries=None):
    """Start an editable model with one empty source.

    Load the standard library if SYSML_LIBRARY is set. Pass libraries=()
    to skip it or pass a Library to reuse it across models.
    """
    from . import model

    if libraries is None:
        libraries = model.standard_library() if os.environ.get("SYSML_LIBRARY") else ()
    return model.parse("", name=name, libraries=libraries)


def _writable(graph):
    if not graph._session.batch.editable:
        raise AttributeError("read-only model")


@contextmanager
def edit(self):
    """Refresh after the outermost edit, even when an exception escapes.

    Changes apply immediately without rollback. Use returned handles inside
    the block and look up names after leaving it.
    """
    _writable(self)
    state = self._session
    state.edit_depth += 1
    try:
        yield self
    finally:
        state.edit_depth -= 1
        if not state.edit_depth:
            self.refresh()


def _check_attached(graph, element):
    graph._session.check_element(element)
    if element.is_stale or element._handle.is_generated:
        raise ValueError(f"cannot use a stale or implied element {element!r}")
    source = graph.source_of(element)
    if source is None:
        raise ValueError(f"detached element {element!r}")
    return source


def _own(graph, owner, relationship_cls, element):
    link = graph.create(relationship_cls)
    link.add_owned_related_element(element)
    owner.add_owned_relationship(link)
    return element


def _member(graph, owner, kind, name, *, typing=None, composite=None, initialize=None):
    from . import model

    _writable(graph)
    if _check_attached(graph, owner).role is model.SourceRole.LIBRARY:
        raise AttributeError("read-only library owner")
    if not isinstance(name, str):
        raise TypeError("expected a string name")
    if not name.strip():
        raise ValueError("expected a nonempty name")
    # Native string setters need valid UTF-8. Fail before allocating the member.
    str.encode(name, "utf-8")
    if typing is not None:
        expected = model.PartDefinition if kind is model.PartUsage else model.DataType
        if not isinstance(typing, expected):
            raise TypeError(f"expected a {expected.__name__} for type")
        _check_attached(graph, typing)

    nested = isinstance(owner, (model.PartDefinition, model.PartUsage))
    membership = model.FeatureMembership if nested else model.OwningMembership
    with graph.edit():
        child = graph.create(kind)
        child.declared_name = name
        if kind is model.PartUsage:
            child.is_composite = nested if composite is None else composite
        _own(graph, owner, membership, child)
        if typing is not None:
            relation = graph.create(model.FeatureTyping)
            relation.type = typing
            child.add_owned_relationship(relation)
        if initialize is not None:
            initialize(child)
        return child


def add_package(self, name, *, source=None):
    """Add a top-level package. Select a model Source if there are several."""
    from . import model

    if source is None:
        candidates = self.model_sources
        if len(candidates) != 1:
            raise ValueError("expected one model source, select one with source=")
        source = candidates[0]
    if not isinstance(source, model.Source):
        raise TypeError("expected a model Source")
    if source._session is not self._session:
        raise ForeignElementError("source belongs to another model")
    root = source.root
    if source.role is not model.SourceRole.MODEL or root is None:
        raise ValueError("expected a model source with a root namespace")
    return _member(self, root, model.Package, name)


def _graph(owner, *allowed):
    from . import model

    if not isinstance(owner, allowed):
        raise TypeError("expected an owner of kind " + " or ".join(c.__name__ for c in allowed))
    # An element retains the session, even when the original Model is gone.
    return model.Model(owner._session)


def _nested_package(self, name):
    """Add a nested package."""
    from . import model

    return _member(_graph(self, model.Package), self, model.Package, name)


def add_part_def(self, name):
    """Add a part definition to this package."""
    from . import model

    return _member(_graph(self, model.Package), self, model.PartDefinition, name)


def add_part(self, name, *, type=None, is_composite=None):
    """Add a part. By default only parts nested in parts or their definitions are composite."""
    from . import model

    graph = _graph(self, model.Package, model.PartDefinition, model.PartUsage)
    if is_composite is not None and not isinstance(is_composite, bool):
        raise TypeError("expected a bool for is_composite")
    return _member(graph, self, model.PartUsage, name, typing=type, composite=is_composite)


def add_attribute(self, name, *, value=None, unit=None, type=None):
    """Add a reference attribute with an optional data type and initial value."""
    from . import model

    graph = _graph(self, model.Package, model.PartDefinition, model.PartUsage)
    initialize = None
    if value is not None or unit is not None:
        from ._author_values import prepare

        initialize = prepare(graph, value, unit)
    return _member(graph, self, model.AttributeUsage, name, typing=type, initialize=initialize)


def install(model_cls, classes):
    model_cls.edit = edit
    model_cls.add_package = add_package
    classes["Package"].add_package = _nested_package
    classes["Package"].add_part_def = add_part_def
    for kind in ("Package", "PartDefinition", "PartUsage"):
        classes[kind].add_part = add_part
        classes[kind].add_attribute = add_attribute
