# Build a model in Python

Start with `model.new()` or edit a model from `load`, `parse` or `load_json`.
Run the examples in order. The second needs [the standard library](../README.md#standard-library).

## Let the owner create its children

```python
from sysml_rs import model

graph = model.new(name="drone.sysml", libraries=())
with graph.edit():
    drone = graph.add_package("Drone")
    camera = drone.add_part_def("Camera")
    quad = drone.add_part_def("Quadcopter")
    front = quad.add_part("front", type=camera)
    spare = drone.add_part("spare", type=camera)

assert graph.require("Drone::Quadcopter::front", model.PartUsage) is front
assert front.type == spare.type == [camera]
print(front.is_composite, spare.is_composite)
```

```text
True False
```

`model.new()` starts one empty source named `model.sysml`. By default it reads the
standard library when `SYSML_LIBRARY` is set and otherwise starts without libraries.
Pass `libraries=()` to skip them, `libraries=model.standard_library()` to require
the standard library, or a `model.Library` to reuse one across models.

Every `add_` call returns the attached child. It creates the memberships and any typing.
Use objects from the same model for types, units and feature references.

| Owner | What it can add |
|---|---|
| Model | `add_package(name)` at the top level |
| Package | `add_package(name)`, `add_part_def(name)`, `add_part` and `add_attribute` |
| Part definition or part usage | `add_part` and `add_attribute` |

- `add_part(name, type=definition)` takes an optional `PartDefinition`. Nested parts are
  composite by default. Parts in packages are references. Set `is_composite` explicitly
  to override the default.
- `add_attribute(name, type=data_type, value=..., unit=...)` creates a reference
  attribute. The optional type is a `DataType`, including an `AttributeDefinition`.
- Owners must be attached and writable. Library owners are read-only for these operations.
  For other kinds of element, [create a detached element](editing.md#create-elements)
  and attach it through the appropriate relationship.
- Treat `owned_member` and `member` as read-only. To sort or filter a private copy,
  start with `list(drone.owned_member)`. Editing that list leaves the model unchanged.
  In an editable model, `append` on the property itself raises `TypeError`. Iteration and indexing work.

## Give attributes values

```python
graph = model.new(libraries=model.standard_library())
with graph.edit():
    kit = graph.add_package("Kit")
    count = kit.add_attribute("rotors", value=4)
    blades = kit.add_attribute("blades", value=model.expr(count) * 2)
    mass = kit.add_attribute("mass", value=750, unit="SI::g")

graph.report().raise_for_errors()
print(blades.evaluate_value())
print(mass.evaluate_quantity_in("SI::kg"))
```

```text
[8]
0.75
```

`value` accepts integers, finite floats, booleans, strings and expressions.
Omit it or use `None` for an attribute without a value. A string is a literal.
Start a calculation with `model.expr(feature)` and combine expressions and numbers
using unary minus, `+`, `-`, `*` or `/`. Reusing the expression creates a separate
tree for each attribute. References point to the original features. A plan may nest
at most 128 operators.

Supply a unit with a numeric value or calculation. Use a unit feature or its qualified
name. During an edit with pending changes, use an explicit name such as `SI::kg` or
look up the unit before entering the block and pass the object. While changes are
pending, each step of the name must match a unique explicit membership by name
or short name.

`evaluate_value()` evaluates the feature's own value, returning a list or `None`.
Use `try_evaluate_value()` for the status, including `NOT_EVALUABLE` when no value
is attached. [Values](values.md) explains missing answers and incompatible dimensions.

## Change a value

```python
count.set_value(6)
print(blades.evaluate_value())
```

```text
[12]
```

`set_value(value, unit=...)` updates an attached attribute. Use the same values as for
`add_attribute`, except `None`. It keeps existing default and initial flags. Replacing
an expression detaches the old tree. References to the attribute still work.

## Choose a source and group edits

```python
graph = model.parse_sources([
    ("catalog.sysml", "package Catalog { part def Camera; }"),
    ("drone.sysml", "package Drone;"),
])
catalog, assembly = graph.model_sources
camera = graph.require("Catalog::Camera", model.PartDefinition)
with graph.edit():
    extras = graph.add_package("Spares", source=assembly)
    extras.add_part("backup", type=camera)
print(graph.require("Spares::backup").qualified_name)
```

```text
Spares::backup
```

`model_sources` excludes libraries. With multiple model sources, pass one of those
`Source` objects to `graph.add_package`. Children of an existing package already have
a destination.

Inside `graph.edit()`, work with the objects returned by the methods. Look up names,
evaluate and [check](checking.md) after the outermost block closes. Its exit refreshes
the model even on an exception. **There is no rollback.** Earlier changes survive a
later failure. Each standalone creation method refreshes automatically. After direct
property edits outside a block call `graph.refresh()` yourself.

See the [example gallery](../examples/README.md) for a cross-file rename and JSON reload.
