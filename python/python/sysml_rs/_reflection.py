"""The reflective metadata feature that a metadata access gives for an element."""


def define(metadata_feature, unavailable, read_feature, module):
    class MetaclassFeature(metadata_feature):
        """The reflective metadata of an element. It is typed by the metaclass of
        the element and gives the values of the element's own properties.

        It is not part of the model. Only the members defined here have an answer.
        Read its features with evaluate_feature, for each of metaclass.feature.
        """

        __slots__ = ("_element",)
        __module__ = module
        __qualname__ = "MetaclassFeature"

        @staticmethod
        def _of(element):
            self = MetaclassFeature(element._session, element._handle)
            object.__setattr__(self, "_element", element)
            return self

        @property
        def _handle(self):
            raise unavailable("a metaclass feature is not part of the model. Read its "
                              "features with evaluate_feature, or its element")

        _link = _links = _query_links = _handle

        def __eq__(self, other):
            if not isinstance(other, MetaclassFeature):
                return NotImplemented
            return self._element is other._element

        def __hash__(self):
            return hash((MetaclassFeature, self._element))

        def __repr__(self):
            return f"MetaclassFeature({self._element!r})"

        @property
        def element(self):
            return self._element

        @property
        def annotated_element(self):
            return [self._element]

        @property
        def metaclass(self):
            return self._session.wrap(self._element._handle._reflective_metaclass())

        @property
        def type(self):
            metaclass = self.metaclass
            return [] if metaclass is None else [metaclass]

        def is_syntactic(self):
            return True

        def is_semantic(self):
            return False

        def syntax_element(self):
            return self._element

        def evaluate_feature(self, base_feature):
            """Read a property by the feature that stands for it in the library."""
            return read_feature(self, self._element._handle._evaluate_metaclass_feature, base_feature)

    return MetaclassFeature
