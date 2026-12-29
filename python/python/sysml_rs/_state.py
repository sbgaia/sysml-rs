"""What the elements, sources and references of one load share."""

from threading import RLock
from weakref import WeakValueDictionary

from . import _native
from ._bases import BASES
from ._elements import Element, ForeignElementError, classes as _classes


def install(source, reference, unbound):
    """Supply the public classes of the views, which model.py defines."""
    global Source, Reference, UnboundReference
    Source, Reference, UnboundReference = source, reference, unbound


class _State(_native.Session):
    """Wrappers retain the load without retaining the public Model object."""

    def __new__(cls, batch, files):
        return super().__new__(cls, batch, [_classes[name] for name in BASES])

    def __init__(self, batch, files):
        self.files = tuple(files)
        self.successful = [i for i, f in enumerate(self.files) if f.document is not None]
        self.cache = WeakValueDictionary()
        self.pending = {}
        self.lock = RLock()
        self.edit_depth = 0

    def _publish(self, key, current):
        # A concurrent reader or a callback inside weakref creation can
        # publish the same handle. Keep a single visible wrapper.
        with self.lock:
            if key in self.pending:
                return self.pending[key]
            self.pending[key] = current
            try:
                return self.cache.setdefault(key, current)
            finally:
                del self.pending[key]

    def source(self, index):
        current = self.cache.get(index)
        if current is None:
            current = self._publish(index, Source(self, self.files[index]))
        return current

    def of_type(self, metaclass, source=None, root=None):
        if not isinstance(metaclass, type) or _classes.get(metaclass.__name__) is not metaclass:
            raise TypeError("expected a model metaclass")
        if source is not None:
            if source._file.document is None:
                return []
            root = self.batch.source(source._file.document).root
        return self.of_kind(metaclass.__name__, root)

    def check_element(self, element):
        if not isinstance(element, Element):
            raise TypeError("expected an element")
        if element._session is not self:
            raise ForeignElementError("element belongs to another model")

    def source_of(self, element):
        self.check_element(element)
        index = element._containing_document
        return None if index is None else self.source(self.successful[index])

    def reference(self, index):
        r = self.batch.reference(index)
        owner = self.wrap(r.owner)
        cls = UnboundReference if r.target is None else Reference
        return cls(
            owner,
            self.source(self.successful[r.owner.location[0]]),
            r.text,
            r.field,
            r.position,
            r.owner.span,
            self.wrap(r.target),
            r.span,
            r.revision,
        )
