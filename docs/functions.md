# Units and library functions

This guide covers numbers, units and supported library functions. For model queries, see [Values](values.md).

[Set up the library](../README.md#standard-library) and run the Python examples in order.
Use this helper to evaluate an expression.

```python
from sysml_rs import model

library = model.Library(model.standard_library())

def expression(text):
    graph = model.parse("""package Q {
        private import SI::*; private import SequenceFunctions::*; private import ComplexFunctions::*;
        attribute x = %s;
    }""" % text, libraries=library)
    return graph.find("Q::x").owned_feature_value.value

def show(text):
    outcome = expression(text).try_evaluate_calculation()
    values = outcome.values
    if values and isinstance(values[0], model.EvaluatedQuantity):
        quantity, = values
        print(quantity.number, {unit.short_name: power for unit, power in quantity.units})
    else:
        print(outcome.status.name if values is None else values)
```

## Numbers

Integers are exact and have no size limit. A decimal number such as `0.1` is exact too, and so are the sums,
differences, products, quotients, remainders and whole powers of such numbers. The answer that you get is the nearest
64-bit floating-point number.

```python
show("2 ** 100 + 1")
show("7 / 2")
show("(1e16 + 1) - 1e16")
show("0.1 + 0.2 == 0.3")
show("RealFunctions::sqrt(2.0) ** 2 == 2")
```

```text
(1267650600228229401496703205377,)
(3.5,)
(1.0,)
(True,)
TOO_CLOSE
```

Any other function, such as `sqrt` or `sin`, gives a rounded number. So does an operation whose ratio needs more than
1024 bits. The answer is `TOO_CLOSE` if that rounding could change it. A rounded number is still equal to itself.

## Quantities

A quantity is reduced to the reference units of the library. These are the metre, the second and, for the mass, the
**gram**.

```python
show("1 [m] + 8 [cm]")
show("36 [km] / (1 [h])")
show("1 [m] + 1 [s]")
show("7 [m] % 4 [m]")
```

```text
1.08 {'m': 1}
10.0 {'m': 1, 's': -1}
NOT_EVALUABLE
3 {'m': 1}
```

- To add or compare, both sides need the same dimension and the same kind of quantity. Metres plus seconds have no
  result, which is what `NOT_EVALUABLE` says. A torque and an energy have the
  same dimension, but cannot be added.
- `%` between quantities is an extension. The library declares no such function.
- The factor between two units comes from the library as it is written there. A degree is 1.745329E-02 rad, so
  `90 ['°'] == TrigFunctions::pi / 2` is false.

### Mistakes in the library

The library that the OMG published has mistakes in `SI.sysml`. The parser reads the units as they are written there:

- A `tonne`, or `'metric ton'`, is 0.001 kg instead of 1000 kg, and an `'astronomical unit'` (`ua`) is too large by 10^11.
  **There is no warning.** Correct the two factors in a copy of the library and set `SYSML_LIBRARY` to it, or write `1000 [kg]`.
- Seven units contradict their own type, so a value in them is refused with "incompatible dimensions": `'W/kg'`, `'Sv/s'`,
  `'m²⋅s⁻³'`, `'eV⋅m⁻²/kg'`, `'J⋅s⋅eV⋅s'`, `'J⁻¹⋅m⁻³⋅eV⁻¹⋅m⁻³'` and `'m³/C⋅m³⋅s⁻¹⋅A⁻¹'`.

### Two more calls

Two more calls work on quantities only. They also tell why there is no answer:

```python
print(expression("1 [m] + 8 [cm]").evaluate_quantity())
try:
    expression("1 [m] + 1 [s]").evaluate_quantity()
except ValueError as error:
    print(error)
```

```text
(1.08, [(<AttributeUsage 'metre'>, 1)])
incompatible dimensions
```

`evaluate_quantity()` gives the number, always as a float, and the reference units. `evaluate_quantity_in(unit)` gives
the number in that unit. `None` means that a feature in the expression has no value. `ValueError` means that the
operation makes no sense, and `QueryUnavailableError` that a conversion is missing, not supported or not exact.

**Scales.** A temperature in `'°C_abs'` is a point on a scale, not an amount. The difference of two points is an amount. A
point plus an amount is a point. Two points cannot be added. Compare a point with an amount after `ConvertQuantity(t, K)`.
Cyclic and logarithmic scales need a modulus, or a base, factor, exponent and reference. Convert a cyclic one to calculate.

**Units of your own.** A unit takes its conversion or its defining expression first, and otherwise its list of
`UnitPowerFactor`. Each of these factors needs a multiplicity of one. A prefix must be positive. A negative factor needs
a whole power. A unit without a dimension, as `EUR` in `attribute def MoneyUnit :> SimpleUnit; attribute EUR : MoneyUnit;`,
is known only as itself: `3 [EUR] + 4 [EUR]` is 7 EUR. With another unit it needs a stated conversion.

**Rounding.** `floor`, `round` and `abs` work on the number as it was read: `floor(2.4 [km])` is 2 km. A sum or a product has
only reference units, so convert it first with `ConvertQuantity`. `round` takes the even number in the middle.

**Powers.** `3 [m^0.5]` has the power 0.5. Powers are only combined if the result is exact.

## Functions with a value

A function has a value here if the standard leaves no choice about it. The operators and the usual functions on numbers,
strings, sequences and quantities have one. This table has the points that surprise.

| Functions | What to know |
|---|---|
| `size` | Counts every occurrence. A feature without a value has no size |
| `reduce` | From left to right. Each step must give one value. No values give no value, a single one is the result |
| `hastype` | `car hastype Car` is open (`UNSUPPORTED`) for `part car : Car;`, as the car can be of a subtype. `reason` says so. Use `istype` or `@`. It answers if the type is known exactly: `new Car()`, an enumerated value, metadata, `0.5` |
| `min`, `max` | Keep the type and the unit of the selected value |
| `allTrue`, `anyTrue` | Of an empty list: true and false |
| `ToString` | Of integers, truth values and reals such as `2.5`. Not of `3.0`, of very large or small reals, or of a quantity with a unit. A unit gives its short name, a product of units nothing |
| `ToInteger` | Only whole numbers. Use `floor` or `round` for others |
| `ToReal`, `ToRational`, `ToInteger` | Read a quantity only if its dimension is one |
| Texts to numbers | The text must have the notation of a literal, with an optional sign |
| `Substring` | Counts from 1 and includes both bounds |
| `rect`, `polar` and other `ComplexFunctions` | The answer is a Python `complex`. `arg` lies above -π and up to π. The angle of zero, an order and the text of a number with an imaginary part have no value. A function of real numbers refuses a complex one |
| `VectorOf`, `inner`, `norm`, `angle` | Need vectors with known components. The length of a vector quantity needs orthogonal axes in one unit |
| `outer` | The cross product of two vectors in one frame with three orthogonal axes in one unit |
| `transform` | See below |
| `MeasurementRefCalculations::'*'`, `'/'`, `'^'`, `'**'` | Name a unit in brackets, as the operators do |

```python
show('StringFunctions::Substring("quadcopter", 1, 4)')
show("size((4, 4, 7))")
show("rect(3, 4) * rect(1, -2)")
show("RealFunctions::ToString(3.0)")
```

```text
('quad',)
(3,)
((11-2j),)
UNSUPPORTED
```

## Vectors

`(1, 2, 3)[frame]` is a vector in a coordinate frame. The answer is a `model.TransientFeature`, whose `fields` pair the
feature `num` with the numbers. `v#(1)` is the first component.

- Two vectors can be added or compared only in the same frame.
- `2 [min] * v` doubles the numbers and gives the frame the unit `min`. Write the factor with its unit: the number of a
  computed quantity depends on the unit in which it is read. `(1, 2, 3)[frame / s]` equals `(1, 2, 3)[frame] / (1 [s])`.
- In a bound frame a vector must say with `isBound` whether it is a position or free, as the types of `ISQSpaceTime` do.
  Position plus or minus free is a position, position minus position is free. The sum of two positions and a multiple of
  a position have no value. `outer` is free if both sides are.

`transform` gives a vector in the target frame of a transformation, which must start in the frame of the vector. Both
frames need orthogonal axes in one unit. A position is counted from the new origin, a free vector only turns. It works for
`NullTransformation`, for `CoordinateFramePlacement` with its `origin` and `basisDirections` (write `()` if the axes do
not turn), and for a `TranslationRotationSequence` of translations with at most one intrinsic rotation at the end. The
standard does not settle how to read the others, such as `AffineTransformationMatrix3d`.

## Constructed values

`new T(x = 5)` gives a `model.TransientFeature`. Its `fields` pair the features that an argument supplies with their
values. `evaluate_feature` reads any feature of the type, so that defaults and calculated values count too:

```python
graph = model.parse("""package Shop {
    attribute def Tile { attribute width; attribute height default 2; attribute area = width * height; attribute glaze; }
    attribute tile = new Tile(width = 5);
}""", libraries=library)
tile, = graph.find("Shop::tile").owned_feature_value.value.evaluate_calculation()
print([(feature.name, values) for feature, values in tile.fields])
for feature in graph.find("Shop::Tile").owned_feature:
    try:
        print(feature.name, tile.evaluate_feature(feature))
    except model.QueryUnavailableError as error:
        print(feature.name, "has no value:", error)
```

```text
[('width', (5,))]
width [5]
height [2]
area [10]
glaze has no value: TransientFeature.evaluate_feature: unsupported
```

The answer is that of `new Tile(width = 5).height` in the text, also for what the feature that has the value says about
it. The expression is evaluated again each time, so read what you need before you edit the model.

## Arrays and tensors

`array#(2, 1)` reads an array row by row. Numbers with a `TensorMeasurementReference` that states its `dimensions` are a
tensor in the same order.

Tensors in one reference can be added and compared. They can be multiplied by a number, or by a quantity written with a
unit, and `isZeroTensorQuantity` has a value. The products `tensorVectorMult`, `vectorTensorMult` and `tensorTensorMult`,
`transform` of a tensor and `isUnitTensorQuantity` have none, because the standard does not say in which reference the
result is measured, or what a unit tensor is.

## The result expression

The expression at the end of a calculation or constraint gives its result. The standard has a property for it at the
membership that owns the expression, and none at the calculation. With `return`, the expression is the value of the
result parameter:

```python
graph = model.parse("""package Rules {
    calc def Area { in width; in height; width * height }
    constraint def Light { in mass; mass < 2 }
    calc def Half { in total; return share = total / 2; }
}""", libraries=library)

def result_expression(element):
    for membership in element.owned_feature_membership:
        if isinstance(membership, model.ResultExpressionMembership):
            return membership.owned_result_expression
    value = element.result.owned_feature_value
    return None if value is None else value.value

for name in "Area", "Light", "Half":
    print(name, result_expression(graph.find(f"Rules::{name}")).operator)
```

```text
Area *
Light <
Half /
```

To find an inherited expression too, use `feature_membership`. Analysis cases have a `result_expression` of their own.
