# Known limits

A clean [report](checking.md) means the checker found no problems. It cannot establish that
every binding agrees or that another tool will interpret the model the same way.
[Checking](checking.md#where-the-answers-differ-from-the-standard) covers differences in syntax,
name lookup and validation. The choices below affect calculations and exchange.

## Scope

- The parser reads SysML and KerML text. XMI and graphical diagrams are unsupported.
- Each file can contain up to 16 MiB and one million tokens. See [parser limits](parser.md#limits).
- The evaluator does not simulate actions or states. Tensor products and changes of frame are unsupported.
- Some library versions have [incorrect unit definitions](functions.md#mistakes-in-the-library).

## Restrictions on a list

A restriction on an explicit list applies when you read **through the list**. When you read an
item directly, the evaluator does not search for lists that name it. This can hide a contradiction
even when every item is known.

Here the pair requires one cell per battery, but the left battery has two. Reading the pair
reveals the conflict. Reading the left battery alone gives two. Try this with `SYSML_LIBRARY` [set](../README.md#standard-library).

```python
from sysml_rs import model

graph = model.parse("""package Drone {
    part def Battery { attribute cells : ScalarValues::Integer; }
    part left : Battery [1] { :>> cells = 2; }
    part right : Battery [1];
    ref part pair : Battery [2] = (left, right) { :>> cells = 1; }
    attribute direct = left.cells;
    attribute together [0..*] = pair.cells;
}""", libraries=model.standard_library())
print(graph.find("Drone::direct").owned_feature_value.value.evaluate_calculation())
print(graph.find("Drone::together").owned_feature_value.value.try_evaluate_calculation().status)
```

```text
[2]
EvaluationStatus.UNSUPPORTED
```

Put a restriction that must hold everywhere on the item or its type. If you also restrict a
list, check the values through that list before using the individual results.

## Checking a calculated value

A [calculation](values.md) answers a question about a particular feature. A result does not
guarantee that every binding in the model agrees. When the evaluator finds incompatible fixed
values for the same feature, it leaves the answer open. It can miss a conflict in these situations.

- A binding belongs to a part whose number of instances is unknown. The evaluator may be unable
  to establish that an instance carrying the binding must exist. Write the multiplicity explicitly
  when you know it.
- A collection is full and a required member must match one of the items. The evaluator can rule
  out a match by comparing fixed literals. If the member's properties are calculated, a total
  can still look plausible even when no item fits. Check the individual member values too.

For a quantity given by an `if` expression, validation checks the selected branch when a fixed
condition determines it. A default alone can change when a part is instantiated. If the condition
or the dimension is unknown, the absence of a dimension error does not establish that the units agree.

Validation can lose track of units when a product is stored in an attribute without a declared
type. For example, if `speed` is a speed, `attribute scaled = 2 * speed;` also gives a speed.
Subtracting `scaled` from a power may go unreported. Declare the intermediate quantity's type
explicitly so validation can check how it is used.

## When a value is missing

The evaluator follows bindings through parts that refer back to one another. It can leave a
question open when a chain of equations does not establish which instances are the same or how
many there are. It does not solve general systems of equations.

Deep expressions and large groups of interconnected parts can reach the limit on evaluation work.
Following a chain of references is simplest when each reference names one part. Additional bindings
or redefinitions can require checking the same parts through several paths.
See [Values](values.md#no-answer) for how to distinguish an unavailable result from an empty list.

## Where calculations differ from the standard

- **Multiplicity and identity.** In KerML, the evaluator treats `feature k : K;` as one thing when
  reading `k.a`, although no multiplicity requires that. Write `[0..*]` to leave the count open.
  Two differently named parts count separately unless the model identifies them, for example
  with a binding. The standard does not guarantee that they are distinct.
- **Lists.** In a part, `attribute l = (1, 2);` keeps both values despite the implicit
  multiplicity of one. With an explicit `[1]` the calculation has no answer and the checker
  can still give a clean report. Write the intended multiplicity and use `nonunique` when
  repeats matter. An explicit list keeps repeated numbers even without it.
- **Operators.** The library declares `==` for at most one value on each side. The evaluator
  also compares lists item by item. Use `SequenceFunctions::equals` for that comparison in
  portable models. Remainder also works on quantities, so `7 [m] % 4 [m]` gives 3 m.
- **Requirements.** The evaluator treats the constraints written in the model as complete,
  although the library allows further constraints. With none, the verdict stays open.

## Saving

Save edits as [JSON or project files](saving.md). Text export is unsupported.

A strict reader can reject [unresolved names](saving.md#unresolved-names) or
[standard JSON](saving.md#standard-json) with missing required values. Some derived properties
also disagree with the subset rules. For example, a requirement can inherit a framed concern
that does not appear among its own required constraints.
