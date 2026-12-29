# Editing

Edit a model in memory without changing the original files. See [creating elements](authoring.md)
and [saving a model](saving.md).

[Set up the library](../README.md#standard-library) and run the Python examples in order.

## Change and refresh

```python
from sysml_rs import model

library = model.Library(model.standard_library())
graph = model.parse("""package Drone {
    part def Battery;
    part def Quadcopter { part battery : Battery; }
}""", name="drone.sysml", libraries=library)

battery = graph.find("Drone::Battery")
battery.declared_name = "PowerPack"
graph.refresh()
print(graph.find("Drone::PowerPack") is battery, graph.find("Drone::Battery"))
print(graph.find("Drone::Quadcopter::battery").type[0].name)
```

```text
True None
PowerPack
```

- Set a property to change it. The names are those of [reading](reading.md). A property that the standard derives from
  others, such as `name` or `qualified_name`, cannot be set.
- Call `graph.refresh()` after a group of edits and before the next question. Else you get a
  `ValueError` that says so.
- References keep their element, whatever it is called now. Set the target of a relationship to `None` to look its text up
  again.
- Refused edits raise an exception. Previous changes in an edit block remain in effect.
- An edit takes the [implied relationships](reading.md#stated-and-implied) away. They come back when they are needed.
  Edits that use an implied element are refused with the reason.

## Change a value

A value is an expression. A number alone has a `value`. `950 [g]` is the operator `[` with two arguments, the number and
the unit. [Build an expression](#build-an-expression) shows how to write a new one.

```python
scout = model.parse("package Scout { attribute mass = 950 [SI::g]; attribute rotors = 4; }", libraries=library)
rotors = scout.find("Scout::rotors").owned_feature_value.value
mass = scout.find("Scout::mass").owned_feature_value.value
mass.argument[0].value, rotors.value = 900, 6
scout.refresh()
print(rotors.evaluate_calculation(), mass.evaluate_quantity())
```

```text
[6] (900.0, [(<AttributeUsage 'gram'>, 1)])
```

## Repair names

A reference is one name in the text. `retarget` gives it another text, and `refresh` looks that up:

```python
graph = model.parse("""package Drone {
    part def Motor;
    part left : Moter;
    part right : Motro;
}""", libraries=library)
wrong = [r for r in graph.unbound_references if r.source.role is model.SourceRole.MODEL]
graph.retarget_many((reference, "Motor") for reference in wrong)
graph.refresh()
print([part.type[0].name for part in graph.find("Drone").owned_member if part.name != "Motor"])
```

```text
['Motor', 'Motor']
```

`retarget(reference, name)` changes a single one. `retarget_many` changes all or, if one of them is refused, none. A name
that does not exist is not refused: it is unresolved after the refresh.

`graph.references` and `source.references` list all names. A reference is a snapshot. After an edit of the same name, read
it again: the old one is refused. Its `span` stays the place in the original text.

A corrected name can change the meaning of other names, for instance when it is a general. `retarget(reference, name,
rebind_all=True)` looks up **every** name of the model again, as if the text was loaded anew. Names that refer to an
element that you have renamed can then be lost. It works only for a model that was loaded from text.

## Create elements

Use `drone.add_part_def("Camera")` for a part definition. Here is how to build its membership by hand.

```python
graph = model.parse("package Drone { part spare : Camera; }", libraries=library)
drone = graph.find("Drone")

camera = graph.create(model.PartDefinition)
camera.declared_name = "Camera"
membership = graph.create(model.OwningMembership)
membership.add_owned_related_element(camera)
drone.add_owned_relationship(membership)
graph.refresh()
print(graph.find("Drone::spare").type == [camera])
```

```text
True
```

The new definition also gave `spare` the type that it lacked. An edit that names, creates or attaches an element, or
gives an unresolved reference its element, also moves the names that were found elsewhere for lack of it. `retarget` does
not, unless with `rebind_all=True`. A reference that you gave an element keeps it.

A part inside a type or a usage needs a `FeatureMembership` instead, and a type is a `FeatureTyping`:

```python
def own(owner, metaclass, element):
    membership = graph.create(metaclass)
    membership.add_owned_related_element(element)
    owner.add_owned_relationship(membership)

lens_type, lens = graph.create(model.PartDefinition), graph.create(model.PartUsage)
lens_type.declared_name, lens.declared_name = "Lens", "lens"
lens.is_composite = True
typing = graph.create(model.FeatureTyping)
typing.type = lens_type
lens.add_owned_relationship(typing)
own(drone, model.OwningMembership, lens_type)
own(camera, model.FeatureMembership, lens)
graph.refresh()
print(graph.find("Drone::Camera::lens").type[0].name, graph.report().findings)
```

```text
Lens ()
```

A new element starts with the defaults of the metamodel, not with those of the text. `part lens;` in a definition is
composite, but a created `PartUsage` is a reference until you set `is_composite = True`. A value that you set is kept,
and the report tells if it is wrong. A relationship without a source starts at its owner.

## Move elements

Add the membership to another owner. The element, its `element_id` and all references to it stay the same.

```python
rack = graph.create(model.Package)
rack.declared_name = "Rack"
own(drone, model.OwningMembership, rack)
rack.add_owned_relationship(camera.owning_relationship)
graph.refresh()
print(camera.qualified_name, graph.find("Drone::spare").type == [camera])
```

```text
Drone::Rack::Camera True
```

The order of the members matters for `then`. Where its source or target is not written, it leads from the nearest
occurrence before it to the one directly after it, also after an edit. If there is none, the report says so. A
shorthand such as `accept Go then off;` is different: it takes its source once, when the file is loaded. For another one,
assign `transition.owned_membership[0].member_element`.

## Remove an element

```python
rack.remove_owned_relationship(camera.owning_relationship)
graph.refresh()
for finding in graph.report().errors:
    print(finding)
```

```text
model.sysml:1:30: error: The FeatureTyping refers to the PartDefinition 'Camera', which is not in the model. Assign another target or attach it again. [removed-element]
```

The relationships that lead to it are not removed. The report has an error for each, until you assign another target,
remove the relationship or add the element again. The element itself still exists: `graph.elements` has it, and
`graph.source_of(element)` is `None`. A name that is unresolved in it does not count any more, but `source.references`
still lists it.

## Lists

In editable models `member` and `owned_member` reject mutation. Use [owner methods](authoring.md) or `list(...)` for your own copy.
For `owned_relationship`, use `add_` or `remove_` methods, assign a new list or use `+=` on the property.

The list can hold implied relationships. You can assign it back to the same element: they are left out and derived again.

`alias_ids` is a list of strings for identifiers of your own: `camera.alias_ids = ["stock-42"]`. The `element_id` cannot
be set. [Identities](saving.md#identities) tells how long it stays the same.

`is_variable` can be set on a KerML feature. On a SysML usage it follows from the owner, as `may_time_vary` does.

## More about `refresh`

After an edit, the implied relationships are added when a question needs them. If you changed a library element, `refresh`
adds them at once, as far as they were there before. `refresh(expand=False)` always waits, for example before you save.
`refresh(expand=True)` always adds all of them.

## Build an expression

Text is the shortest way to an expression. This builds `2 * (x + 3)` from elements and gives it to `y`. Each operand is
the value of an `in` parameter, and every operator and reference owns a result parameter.

```python
graph = model.parse("package P { attribute x = 4; attribute y; }", libraries=library)

def add_result(expression):
    result = graph.create(model.Feature)
    result.direction = model.FeatureDirectionKind.OUT
    own(expression, model.ReturnParameterMembership, result)
    return expression

def number(value):
    literal = graph.create(model.LiteralInteger)
    literal.value = value
    return literal

def reference(feature):
    expression = graph.create(model.FeatureReferenceExpression)
    name = graph.create(model.Membership)
    name.member_element = feature
    expression.add_owned_relationship(name)
    return add_result(expression)

def operation(operator, *operands):
    expression = graph.create(model.OperatorExpression)
    expression.operator = operator
    for operand in operands:
        parameter = graph.create(model.Feature)
        parameter.direction = model.FeatureDirectionKind.IN
        own(parameter, model.FeatureValue, operand)
        own(expression, model.ParameterMembership, parameter)
    return add_result(expression)

x, y = graph.find("P::x"), graph.find("P::y")
product = operation("*", number(2), operation("+", reference(x), number(3)))
own(y, model.FeatureValue, product)
graph.refresh()
print(product.evaluate_calculation(), graph.report().findings)

x.owned_feature_value.value.value = 10  # the number that the text gives to x
graph.refresh()
print(product.evaluate_calculation())
```

```text
[14] ()
[26]
```
