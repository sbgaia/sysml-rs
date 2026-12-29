# Values

Evaluate numbers, quantities, calculations, constraints and requirements. Actions and states do not run.

[Set up the library](../README.md#standard-library) first. It defines even basic operators such as `+`.
Save this as `drone.sysml` in an empty directory and run the Python examples there in order.

```sysml
// drone.sysml
package Drone {
    private import SI::*;
    part def Component { attribute mass : ISQ::MassValue; }
    part def Battery :> Component { attribute :>> mass default 800 [g]; }
    part def Quadcopter {
        part battery : Battery;
        attribute frameMass : ISQ::MassValue = 1200 [g];
        attribute mass : ISQ::MassValue = frameMass + battery.mass;
    }
    part scout : Quadcopter {
        part :>> battery { attribute :>> mass = 950 [g]; }
    }
    attribute scoutMass = scout.mass;
    attribute payload : ISQ::MassValue;
    attribute takeoffMass = scoutMass + payload;
}
```

## Ask for a value

`evaluate_value()` runs the feature's own expression. It gives `None` for an absent value.
Use `try_evaluate_value()` for a status. To inspect the expression itself use `value_of` below.

```python
from sysml_rs import model

library = model.Library(model.standard_library())
graph = model.load("drone.sysml", libraries=library)

def value_of(name, graph=graph):
    return graph.find(name).owned_feature_value.value

mass = graph.require("Drone::scoutMass", model.AttributeUsage)
print(mass.evaluate_value())
print(mass.evaluate_quantity_in("SI::kg"))
```

```text
[EvaluatedQuantity(number=2150, units=((<AttributeUsage 'gram'>, 1),))]
2.15
```

- `evaluate_calculation()` gives a list, because an expression can have several values. `[]` is the value `null`.
  A quantity comes in the reference units of the library, each with its power.
- `evaluate_quantity_in(unit)` gives the number in a unit of your choice. A unit of another dimension raises
  `ValueError`.
- `owned_feature_value` is the value written at this feature, or `None`. It does not look at redefined features.
  A second one raises `ValueError`.
  Its `is_default` and `is_initial` tell `default` and `:=` from `=`.

## The value in one part

`Quadcopter::mass` alone means any quadcopter. To get the value for one part, write the question as a model and load
it together with yours:

```sysml
// question.sysml
package Question {
    attribute mass = Drone::scout.mass;
    attribute light : ScalarValues::Boolean = mass < 2.5 [SI::kg];
}
```

```python
graph = model.load(["drone.sysml", "question.sysml"], libraries=library)
print(value_of("Question::light", graph).evaluate_calculation())
```

```text
[True]
```

## No answer

When a calculation needs a missing value, `evaluate_calculation()` can raise `QueryUnavailableError`.
It returns `None` if the operation has no result. To inspect the outcome, use `try_evaluate_calculation()`.

```python
outcome = value_of("Drone::takeoffMass").try_evaluate_calculation()
print(outcome.status, outcome.values, outcome.reason)
```

```text
EvaluationStatus.UNSUPPORTED None Drone::payload has no value
```

| Status | Meaning |
|---|---|
| `VALUES` | `values` has the answer as a tuple. It is empty for `null` |
| `UNRESOLVED` | A name in the expression was not found. `unresolved` is the element that needs it |
| `UNSUPPORTED` | The model gives no value for something, as here for `payload`, or the operation is not implemented. `reason` says which element leaves it open |
| `TOO_CLOSE` | Rounding could change the answer, such as `sqrt(2.0) ** 2 <= 2`. `reason` says which expression is too close |
| `NOT_EVALUABLE` | The operation has no result, such as metres plus seconds. From `try_evaluate`: this expression needs a calculation |
| `UNBOUNDED` | The values depend on each other in a circle |
| `PENDING` | The question needs implied relationships that a read-only model does not have |

A name alone, such as `= payload`, returns the feature itself when it has no value. Invalid arguments
and calls before `refresh()` can still raise. If the calculation exceeds its work limit, even
`try_evaluate_calculation()` can raise `QueryUnavailableError`.

## Two questions

- `evaluate_calculation()`: which value does this part have? Everything that the model says about the part counts:
  redefinitions, bindings, defaults and calculations.
- `evaluate(target)`: what does the declaration say? This is the "model-level evaluation" of the standard. It is meant
  for filters and metadata. It reads the value written at the feature that a name leads to, and nothing else.

```python
graph = model.parse("""package Drone {
    part def Arm { attribute length default 30; }
    part long : Arm { attribute wanted = 50; bind length = wanted; }
    attribute answer = long.length;
}""", libraries=library)
print(value_of("Drone::answer", graph).evaluate(None))
print(value_of("Drone::answer", graph).evaluate_calculation())
```

```text
[30]
[50]
```

`evaluate` gives `None` for an expression that may not be used this way. Its target is the element on which the names
are read, or `None`. `try_evaluate(target)` gives the outcome instead. `check_condition(target)` tells whether the
result is a single `true`, as a filter needs it.

## What counts for a part

- **Bindings.** `bind a = b;` requires the same values under both names. A binding inside a part
  applies to each instance of that part. A fixed value takes precedence over a default.
  A [restriction on a list](limits.md#restrictions-on-a-list) can be missed when reading an item directly.
- **One thing under several names.** What one name says holds under all: for the end of a connection and its part, a
  parameter and its value, and for what is `constant` in the usages of one `individual def`. A usage without a
  multiplicity has the one of what it names. A part, action or requirement that has none can be several: what `drone`
  says holds for `part small :> drone`, not the other way, unless you write `part drone[1]`.
- **Members of a collection.** If `part :>> wheels` says `:>> size = 4`, a member with `:>> size = 2` contradicts it: no
  value. Nor do values count that need more places than it has: three sizes in `wheels[2]`. `reason` names both places.
- **Initial values.** A value written with `:=` can change later. It counts only if the feature is `constant`.

## Collections

`part items[*]` can have more members than the model shows. So a sum over it has no answer, unless you say that the
model lists all of them. Then `drone` above is also nothing but its one `small`, and has what that says:

```python
graph = model.parse("""package Drone {
    private import SI::*;
    part def Component { attribute mass : ISQ::MassValue; }
    part items : Component[*];
    part battery :> items { attribute :>> mass = 950 [g]; }
    part camera :> items { attribute :>> mass = 150 [g]; }
    attribute total = NumericalFunctions::sum(items.mass);
}""", libraries=library)
total = value_of("Drone::total", graph)
print(total.try_evaluate_calculation().status)
print(total.evaluate_calculation(all_members_listed=True)[0].number)
```

```text
EvaluationStatus.UNSUPPORTED
1100
```

The members are the features that subset the collection. Their order in the text means nothing: `items#(1)` is open,
also if `ordered`, unless a list gives the places. `part arm[4] :> items` counts as four. There is no answer if the
number does not fit the multiplicity, if a member is optional (`[0..1]`), if something else can add one, such as a
missing name, an assignment, a flow or `part spare :> drone.items`, if it is open whether a member belongs to this
instance, if the collection is a parameter or a result, or if two members are equal numbers and it is not `nonunique`.
An exact multiplicity needs no option: parts that are not listed have the defaults of their type.

## Constraints and requirements

Ask the element itself. The answer is `[True]` or `[False]`.

```python
graph = model.parse("""package Drone {
    private import SI::*;
    part def Quadcopter { attribute mass : ISQ::MassValue; }
    part scout : Quadcopter { attribute :>> mass = 2150 [g]; }
    requirement def Light {
        subject drone : Quadcopter;
        require constraint { drone.mass < 2 [kg] }
    }
    requirement light : Light;
    satisfy light by scout;
}""", libraries=library)
satisfaction, = graph.sources[-1].of_type(model.SatisfyRequirementUsage)
print(satisfaction.evaluate_calculation())
```

```text
[False]
```

- A requirement holds if an assumption is false, or if all its required constraints are true. It fails if all assumptions
  are true and a required constraint is false. Anything else is open, also a requirement without any constraint.
- For `assert not` and `inv false` you get the result of the constraint. The assertion holds if that is false.
- A constraint need not hold just because it is written down. So its content never changes a value outside it.
- An analysis or verification gives the value that it returns. A verdict that contradicts the objective gives no answer,
  and a verification that returns no verdict has none.

## Your own calculations

```python
graph = model.parse("""package Drone {
    private import SI::*;
    calc def FlightTime {
        in energy : ISQ::EnergyValue;
        in power : ISQ::PowerValue default 150 [W];
        return : ISQ::DurationValue = energy / power;
    }
    attribute time = FlightTime(180 [kJ]);
    attribute prices = (3, 12, 8);
    attribute cheap = prices->ControlFunctions::reject { in price; price > 10 };
    attribute total = prices->ControlFunctions::reduce { in sum; in price; sum + price };
}""", libraries=library)
print(value_of("Drone::time", graph).evaluate_quantity_in(graph.find("SI::min")))
print(value_of("Drone::cheap", graph).evaluate_calculation())
print(value_of("Drone::total", graph).evaluate_calculation())
```

```text
20.0
[3, 8]
[23]
```

Arguments can be named. An omitted argument takes its default, which may depend on other inputs.
Calls can be nested and recursive up to the work limit. A function or expression passed as an argument
must have the declared number of inputs. A calculation without a body has no result.

[Units and library functions](functions.md) tells how numbers and units are treated, and which functions of the library
have a value.

## Metadata

`annotation.evaluate_feature(feature)` reads a value of a metadata annotation, its own or the one of its definition. The
last value of `P::a.metadata` describes the element `a` itself. It is a `model.MetaclassFeature`, and its
`evaluate_feature` reads properties such as `KerML::Root::Element::declaredName`. You can also pass it as the target of
`evaluate` and `check_condition`. Then the names in the expression can be properties of the element, as in a filter.
