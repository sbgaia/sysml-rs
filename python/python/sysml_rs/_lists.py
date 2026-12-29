"""List snapshots with guidance on editing the underlying model."""


class PropertyList(list):
    """A copy of the property's value, to read, sort and filter. Changing its members
    is refused: the model would stay as it is."""

    __slots__ = ()
    forms = ""

    def _refuse(self, *_args, **_named):
        raise TypeError(f"this list is a copy, so the model would not change. {self.forms}")

    append = extend = insert = remove = pop = clear = __setitem__ = __delitem__ = _refuse

    # Python assigns the result of += and *= back to the property.
    def __iadd__(self, values):
        return [*self, *values]

    def __imul__(self, count):
        return self * count

    def __reduce_ex__(self, protocol):
        return list, (list(self),)


class MemberList(PropertyList):
    """Read-only derived members. Use list(members) for a mutable copy."""

    __slots__ = ()
    forms = ("Use the owner's add_part(...) or add_package(...) where supported, "
             "or add_owned_relationship(...) for a membership. Use list(...) for a mutable copy.")
    sort = reverse = __iadd__ = __imul__ = PropertyList._refuse


def _type(name, *methods):
    calls = " or call " * bool(methods) + " or ".join(f"{method}(...)" for method in methods)
    return type("PropertyList", (PropertyList,), {
        "__slots__": (), "__module__": __name__, "forms": f"In an editable model, assign {name} = [...]{calls}."})


ASSIGNABLE = {
    ("Element", "alias_ids"): _type("alias_ids"),
    ("Element", "owned_relationship"): _type(
        "owned_relationship", "add_owned_relationship", "remove_owned_relationship"),
    ("Relationship", "owned_related_element"): _type(
        "owned_related_element", "add_owned_related_element", "remove_owned_related_element"),
    ("Relationship", "source"): _type("source", "add_source"),
    ("Relationship", "target"): _type("target", "add_target"),
    ("Dependency", "client"): _type("client", "add_client"),
    ("Dependency", "supplier"): _type("supplier", "add_supplier"),
}
