# Reading a model

Each model element is a Python object. Property names use snake case, so `ownedPart` becomes `owned_part`.

[Set up the library](../README.md#standard-library), save this as `drone.sysml` in an empty directory
and run the Python examples there in order.

```sysml
// drone.sysml
package Drone {
    part def Battery { attribute charge; }
    part def Motor;
    part def Quadcopter {
        part battery : Battery;
        part motor[4] : Motor;
    }
    part def RacingDrone :> Quadcopter {
        part :>> battery { attribute limit; }
        ref part spare : Battery;
        connection cable connect battery to motor;
    }
    alias Racer for RacingDrone;
}
```

## Find an element

```python
from sysml_rs import model

library = model.Library(model.standard_library())
graph = model.load("drone.sysml", libraries=library)
racer = graph.require("Drone::RacingDrone", model.PartDefinition)
print(racer, isinstance(racer, model.PartDefinition))
print(graph.find("Drone::Racer") is racer, graph.find("Drone::Glider"))
print(graph.resolve("Drone::Racer").member_name)
```

```text
<PartDefinition 'RacingDrone'> True
True None
Racer
```

- `find` takes a qualified name and gives the element, also through an alias. `None` means that there
  is no such name.
- `require(name, metaclass)` accepts subtypes, raises `LookupError` on a miss and `TypeError` on a mismatch.
  Omit the metaclass to accept any element.
- `resolve` gives the membership that has the name. An alias has a membership of its own.
- Ask for an element twice and you get the same object, so `is` works.

To get all elements of a kind, use `of_type` on the model, on a source or on an element. Subtypes are
included, and an element counts itself.

```python
source, = graph.model_sources
print([part.name for part in source.of_type(model.PartUsage)])
print([part.path() for part in racer.of_type(model.PartUsage)])
```

```text
['battery', 'motor', 'battery', 'spare', 'cable']
['Drone::RacingDrone::battery', 'Drone::RacingDrone::spare', 'Drone::RacingDrone::cable']
```

A connection is a kind of part, so the list includes it. On the whole model, `of_type` also finds library elements and elements you created or detached.
`path()` names every element, also one without a name: it then has the position, as in `Drone::Quadcopter/2`.

## Names

`declared_name` is what the text says. `name` is the name that the element has. They differ, for example,
when a feature redefines another one and takes over its name.

```python
battery = graph.find("Drone::RacingDrone::battery")
print(battery.declared_name, battery.name, battery.qualified_name)
```

```text
None battery Drone::RacingDrone::battery
```

`declared_short_name` and `short_name` do the same for the name in `<...>`.

## Types and members

```python
print([kind.name for kind in battery.type])
print([part.name for part in racer.owned_part])
print([f.name for f in racer.feature if isinstance(f, model.PartUsage) and not f.is_library_element])
print([f.name for f in racer.inherited_feature if not f.is_library_element])
```

```text
['Battery']
['battery', 'spare', 'cable']
['battery', 'spare', 'cable', 'motor']
['motor']
```

- `type` has the effective types, stated or inherited. `part_definition`, `attribute_definition` and
  similar properties select from them.
- Properties that start with `owned_` have what stands in the element itself.
- `feature`, `member`, `membership`, `end_feature`, `input` and `output` include inherited members, also
  those from the library. So these lists are long. `is_library_element` helps to filter them.
- `names_of(element)` tells under which names a namespace knows an element.
- `imported_membership` has what the imports bring in.
- The [result expression](functions.md#the-result-expression) of a calculation is at a membership of its own.

Treat property lists as read-only. See [editing](editing.md#lists) to change the model.

## Generalization

```python
quadcopter = graph.find("Drone::Quadcopter")
print([general.name for general in racer.supertypes(exclude_implied=True)])
print([general.qualified_name for general in quadcopter.supertypes(exclude_implied=False)])
print(racer.specializes(quadcopter), racer.specializes(graph.find("Parts::Part")))
```

```text
['Quadcopter']
['Parts::Part']
True True
```

`inherited_memberships([], [], exclude_implied=True)` has what is inherited through stated generals only.
`all_supertypes()` has all of them, the type itself included. `feature.redefines(other)` and
`type.direction_of(feature)` answer the same kind of question for features.

## Connectors

`related_feature` has what a connector connects, in order. `connector_end` has the ends themselves. A
connection of a feature to itself keeps both entries.

```python
connection, = racer.owned_connection
print([feature.name for feature in connection.related_feature], len(connection.connector_end))
print([connector.name for connector in graph.find("Drone::Quadcopter::motor").attached_connector])
```

```text
['battery', 'motor'] 2
['cable']
```

`attached_connector` of a feature is the other direction: the connections, interfaces, bindings, flows and successions
that end at it, also over a path such as `scout.motor` or under the name of a feature that it redefines. Implied
connectors are left out.

If an end is written with dots, such as `scout.battery`, it is a feature chain. `chaining_feature` has the
path and `feature_target` its last feature. An association has `association_end`, `related_type`,
`source_type` and `target_type`.

## Stated and implied

The standard adds relationships that nobody writes. `part def Motor;` specializes `Parts::Part`, for
example. The parser calls them **implied**.

An editable model adds implied relationships when a question needs them. You need not care, except for
these points:

- `owned_relationship` and `owned_typing` show only what is present now. After the first question that
  needs more, `owned_relationship` can be longer. `is_implied` tells the added ones apart.
- `owned_specialization`, `owned_subclassification`, `owned_subsetting`, `owned_redefinition` and
  `owned_type_featuring` always include the implied ones.
- `graph.complete()` adds all of them at once. `is_implied_included` tells whether an element has its own.
- An edit takes the implied elements away, and they are derived again. Do not keep them across an edit:
  `is_stale` is then true for the old object, and it has no owner any more.
- A model from `frozen`, or with `editable=False`, never adds them by itself. Load it with `expand=True`.

`add_implicit_elements()` is `complete()` with a report on what was added.

An initial value (`:=`) belongs to the start of an occurrence. Its binding needs the features `that` and
`startShot` of the library. Without the library it is not added.

## Invocation arguments

Read `argument` on `InstantiationExpression`. The older `InvocationExpression.operand` always returns
an empty list and is omitted from standard JSON.

## When the answer is missing

A model with an unresolved name still answers what that name cannot change. If it could change the
answer, you get `QueryUnavailableError`.

```python
draft = model.parse("""package Drone {
    part def Quadcopter :> Vehicle { part battery; }
}""", libraries=library)
quadcopter = draft.find("Drone::Quadcopter")
print([part.name for part in quadcopter.owned_part])
try:
    quadcopter.inherited_feature
except model.QueryUnavailableError as error:
    print(error)
```

```text
['battery']
inherited_feature of Drone::Quadcopter: query pending: unresolved name 'Vehicle'
```

For a list, `error.known` has the elements that belong to it in any case, as a tuple. It can be empty, and
it is `None` for other questions. This reads on with what is known:

```python
def known(element, name):
    try:
        return getattr(element, name)
    except model.QueryUnavailableError as error:
        return list(error.known or ())

print([f.name for f in known(quadcopter, "feature") if not f.is_library_element])
```

```text
['battery']
```

Some answers never raise this error:

- A single end of a relationship, such as `typing.type`, is `None` while its name is unresolved. The
  relationship then has the text in `unresolved_references`.
- The `owned_` lists show what is there, so a walk through the whole model always works.
- `path()` always answers.

`find` and `resolve` raise it if an unresolved import could supply the name that you asked for. The error
names the import. This also holds for `import Tools::Missing;`, since any element can have a second, short
name.

Two cases give an answer **without a warning**. Check `graph.unbound_references` if it matters:

- A name such as `start` or `done` is bound to the nearest element that is known, although a missing general
  could supply a nearer one.
- A separate KerML statement such as `specialization subtype Missing :> A;` leaves no mark on `A`.

## Where an element stands in the text

```python
from pathlib import Path

start, end = source.span_of(battery)
print(source.line_column(start), Path("drone.sysml").read_bytes()[start:end])
```

```text
(10, 9) b'part :>> battery { attribute limit; }'
```

`span_of` gives half-open byte positions in the file, or `None` for an element without text, such as an
implied one. [Checking](checking.md#lines-and-columns) tells how lines and columns are counted.
