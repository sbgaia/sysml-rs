# Checking a model

`graph.report()` lists file errors, syntax problems, unresolved names and failed checks.
See also [CLI checks](command-line.md#check-a-model) and [known limits](limits.md).

[Set up the library](../README.md#standard-library), save this as `drone.sysml` in an empty directory
and run the Python examples there in order.

```sysml
// drone.sysml
package Drone {
    part def Battery;
    part def Quadcopter {
        part battery : Battery;
        part battery : Battery;
        part camera : Camra;
    }
}
```

## The report

```python
from sysml_rs import model

library = model.Library(model.standard_library())
graph = model.load("drone.sysml", libraries=library)
report = graph.report()
for finding in report.errors + report.warnings:
    print(finding)
print(report.contains_errors(), len(report.undecided) > 0)
```

```text
drone.sysml:5:9: error: Choose a distinct name for each member declared here. [validateNamespaceDistinguishibility]
drone.sysml:6:9: error: Choose a distinct name for each member declared here. [validateNamespaceDistinguishibility]
drone.sysml:7:23: error: Check the spelling and scope of the unresolved Type 'Camra'. [unresolved-name]
True True
```

- An **error** breaks a rule, or a name is missing.
- A **warning** is something to look at. The model still counts as usable. If you do not want that, call
  `graph.report(warnings_as_errors=True)`: every warning is then an error.
- **Undecided** means that the check lacks information, mostly because of an unresolved name. Correct the
  errors first: most of these findings then go away.

`report.raise_for_errors()` raises `model.ReportError` on errors. Its `report` holds all findings in source order.

Two declarations in one namespace conflict when they share a name or short name and their metaclasses
are the same or one specializes the other (KerML §8.3.2.4.3 and §8.3.2.4.5). For example, two
`part def Battery;` declarations are an error. A `part def Battery;` and an `action def Battery;`
can share the name.

One mistake can have many findings. If you print the report itself, it lists the mistake once, and what comes from it is
below it. A missing name has a line that counts what waits for it:

```python
print(report)
```

```text
drone.sysml:5:9: error: Choose a distinct name for each member declared here. [validateNamespaceDistinguishibility]
drone.sysml:6:9: error: Choose a distinct name for each member declared here. [validateNamespaceDistinguishibility]
drone.sysml:7:23: error: Check the spelling and scope of the unresolved Type 'Camra'. [unresolved-name]
    5 checks cannot be decided until 'Camra' is found.
```

Other lines tell where the same name is missing too, which further names the same import would supply, and what else can
follow from a type or a value of the wrong kind. For the full list print each finding of `report.findings`: all of them
are there.

`waits_for` of a finding has the name it waits for, or `None`. `cause` has the finding that it is listed below, or `None`.
A line such as `No element is called 'Wheel' either.` has the names among those that wait that no file declares. They can
be mistakes of their own, and `nowhere` of the finding is then `True`. `package` is the package whose import would supply
the name, if there is just one.

A finding also has its parts, for a tool that shows them:

```python
finding, = [f for f in report.errors if f.rule == "unresolved-name"]
print(finding.source.name, finding.line, finding.column, finding.span)
print(finding.severity, finding.rule, finding.element)
```

```text
drone.sysml 7 23 (165, 170)
Severity.ERROR unresolved-name <FeatureTyping>
```

`name` is the text of a name that was not found. `rule` is the name of the constraint in the standard, such as `validateNamespaceDistinguishibility` (the
standard writes it so). It is `unresolved-name` for a name, `removed-element` for a relationship to an element that
[an edit removed](editing.md#remove-an-element), and `read`, `encoding`, `lexical`, `syntax` or `construction` for
a file that was rejected.

## The library

The library is not checked together with your model. That would take much longer. Ask for it with
`graph.report(include_libraries=True)`, and use `report.of(model.SourceRole.MODEL)` to select one kind of file. A
model that has only library files is checked without that option. A library file that was rejected is always
reported.

The library must be loaded, though. Without it many checks cannot decide, or report that something implied is
missing. Then `report.note` says so, and it is the first line of the printed report. The line below it has the packages
that were not found. Names and checks that can depend on the library are only counted there. In `report.findings` these
have `needs_library=True`.

## `validate()`

Use `graph.report()` to check input. An undecided finding from `graph.validate()` can mean parsing failed.
`validate()` takes the same options and returns a plain list with a `code` per finding. It omits relationships
to removed elements and replaces a rejected file’s errors with one undecided finding.

```python
draft = model.parse("package Drone { port radio; action beep { send 1 to radio; } }", libraries=library)
for finding in draft.validate():
    print(finding.severity, finding.code)
    print(finding.line_column, finding.message)
```

```text
Severity.WARNING validateSendActionUsageReceiver_
(1, 53) This sends to the port itself. Use 'via' to route the message through it.
```

A code that ends with an underscore is a check of this parser, not of the standard. The others are the names of the
constraints, except for a few such as `checkQuantityDimension` and `validateBindingConnectorTypeConformance`. An
unresolved name has a code but no `rule`.

A [read-only model](loading.md#read-only-models) is checked as it was loaded. Load it with `expand=True`.

## One name from several imports

```python
draft = model.parse("""package Drone {
    package Front { part def Camera; }
    package Rear { part def Camera; }
    package Body {
        private import Front::*;
        private import Rear::*;
        part camera : Camera;
    }
}""", libraries=library)
for finding in draft.report().errors:
    print(finding.severity, finding.line)
```

```text
Severity.ERROR 7
```

Both imports supply a different `Camera`. Neither imported membership is visible under that name.
Write `part camera : Front::Camera;` to select the front camera. Swapping the imports has no effect.
If you never use the conflicting name, the imports alone produce no error.

KerML §§7.2.5.4 and 8.3.2.4.5 describe hiding conflicting imports. The OCL body for
`importedMemberships` omits this step. The parser follows the prose. An owned member also hides
a conflicting import. An inherited member takes precedence in lookup, but the import remains in
`importedMembership`.

## Parts of a collection with a number

```python
draft = model.parse("""package Drone {
    part def Rotor { attribute mass default 2; }
    part drone [1] {
        part rotors : Rotor [4];
        part front :> rotors;
    }
    attribute total = NumericalFunctions::sum(drone.front.mass);
}""", libraries=library)
for finding in draft.report().warnings:
    print(finding.line, finding.message)
print(draft.find("Drone::total").owned_feature_value.value.evaluate_calculation())
```

```text
5 'front' has no multiplicity of its own, so it has the 4 values of what it subsets. If it is one of them, add [1].
[8]
```

A usage without a multiplicity has that of what it subsets, the most restrictive one if there are several. So `front` is
all four rotors, and what you write in its body holds for each of them. Four such parts are four names for the same
four rotors, and not one rotor each. The warning does not come for a usage with a value, such as
`part front :> rotors = rotors#(1);`, for a snapshot or a time slice, or for a redefinition with `:>>`.

## Names that were not found

`explain_unbound()` pairs each such name with the reasons that are known:

```python
draft = model.parse("""package Drone {
    part def Camera;
    part spare :> Camera;
    part engine : Engin;
}""", libraries=library)
for reference, reasons in draft.explain_unbound():
    if reference.source.role is model.SourceRole.MODEL:
        print(reference.text, reference.line_column)
        for reason in reasons:
            print("  ", reason.message)
```

```text
Camera (3, 19)
   'Camera' is the PartDefinition Drone::Camera, but a Feature is needed here.
Engin (4, 19)
```

Without a reason the name does not exist where you use it. Else it can be that

- several files declare it at the top,
- the element is of another kind than this place needs,
- a redefined feature belongs to a type that is no general of the owner,
- another package or the library has it, or it is written with other capitals here,
- one part of a qualified name is missing, such as `Front` in `Front::Camera`, or is not public,
- another unresolved name, or a filter that cannot be decided, could supply it.

The names in the brackets of `import Design::**[@Approval and approved];` are never looked up through that import
itself. Import what they need separately, or qualify them.

[Editing](editing.md#repair-names) tells how to assign a name.

## Lines and columns

Lines and columns start at one. A column counts Unicode characters, not bytes. A tab counts as one, and a byte order
mark at the start of a file as none. A line ends with CRLF, LF or a lone CR. A `span` has half-open byte positions of
the original file.

Findings and references have `line_column`, and `source.line_column(byte)` converts any position. Each call reads the
file again, so use `report()` when you need many. The answer is `None` if the file has changed since the load, and
for a model from JSON, which has no text. `sysml_rs.line_columns(data, offsets)` does it for your own bytes.

## Where the answers differ from the standard

The standard, its library and its examples sometimes disagree. These choices affect common models.

| You write | What happens | What the text says |
|---|---|---|
| A local declaration clashes with an inherited member | A warning | All memberships must be distinguishable, including inherited ones |
| `part new;` | Accepted. `new` is [a name here](parser.md#the-word-new) and starts a constructor in `new Drone()` | SysML §8.2.2.1.2 and KerML §8.2.2.6 omit `new` from the reserved words, but the grammar of expressions uses it as a keyword |
| `if a ? b else c as T + d` | A syntax error at the `+`. [Add parentheses](parser.md#operators-and-parentheses), as in `(if a ? b else c as T) + d` or `if a ? b else (c as T) + d` | KerML §8.2.5.8.1, Table 6 ranks `+` above `as` and `if` last, so the addition cannot take either as its left operand without parentheses. The same holds for `istype`, `hastype`, `@`, `@@` and `meta` |
| `@ a defined by T;` | Accepted along with `typed by` or `:` | SysML §7.27.2 describes `defined by` and §8.2.2.27 uses `typed by` |
| `part engine : Engine;` in a part | It has the multiplicity `1..1`, also with `ref`. A plain `ref engine;`, or a part directly in a package, has none | The description for users says so, the rules do not mention it |
| `part rotors [*]; part front :> rotors;` | `front` is one rotor. With `rotors [4]` it is all four | It has the multiplicity `[*]`, so any number of rotors |
| `return r;` in a case | Accepted | The grammar of a case has no `return`, but the standard library writes it |
| `action stop terminate;` in a state | Accepted | The description shows it as the way to end a state, the grammar leaves it out |
| A stakeholder or an actor, and no subject before it | Accepted | The subject must be the first parameter |
| `accept at start + 5 [s];` | Undecided | The time must be a `TimeInstantValue`, but the library declares only `DataValue` as the result of `+`. The same happens to a guard such as `if n + n` for a number `n`. For a Boolean `n` it is an error |
| `new Drone()` with an input left out that has a default | The default is used | The description says so, the formal rule is not filled in |
| Two files declare `package Q` | `Q` in a third file is ambiguous. Give the packages different names | KerML permits choosing one |
| `f.A::k` for a feature `f` of type `A` | Write `f.k`. The search after a dot stays within `f` | Qualified names can search enclosing scopes |
| `expose P::x;` for a private `x` | The view shows it. An ordinary import fails | Exposure ignores visibility, but name lookup normally requires it |
| `filter @Safety;`, with `@Safety;` written in the body of a part | Finds the part | By its letter the rule sees only annotations outside a body, and nothing would pass |
| `filter not @Safety;` | Leaves out what has `@Safety`. The filter asks an element with all its metadata at once | By its letter the rule asks one annotation after the other, and the kind of the element too. That one is no `Safety`, so everything would pass |
| `:>> x` where `x` is `private` in the general | The name is not found | One clause does not mention visibility, another one hides private names |
| `attribute l[*] = (2, 2);` and `sum(l)` | 4 | A list is unique unless it says `nonunique`, so 2 would count once. Two equal masses would then weigh as one |
| An included use case without a subject binding | It normally takes its container's subject. An external binding on the original subject can leave includes open. Bind inside the use case to cover all includes | The description gives a default without saying when it ends |

An `attribute` usage may have an enumeration beside other types. It then takes only values that all of them allow.
Only an `enum` usage must have a single definition (SysML 7.8.1).
