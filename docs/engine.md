# The Rust engine

## Choose your crates

Start with the `sysml` library for the full API. It exports `Batch` from `sysml_engine` and the six component crates
as `sysml::{syntax, model, semantics, evaluation, validation, json}`. See [one model across crates](packages.md).
The examples below use the existing `sysml_engine` interface.

| Directory | Cargo package | Import | Use |
|---|---|---|---|
| `syntax` | `sysml-rs-syntax` | `sysml_syntax` | Tokenize and parse SysML and KerML, inspect trees and syntax diagnostics |
| `model` | `sysml-rs-model` | `sysml_model` | Work with `Kind`, `Handle`, `Store` and field records without dependencies |
| `semantics` | `sysml-rs-semantics` | `sysml_semantics` | Parse files into a `batch::Batch`, bind names, derive relationships and edit |
| `evaluation` | `sysml-rs-evaluation` | `sysml_evaluation` | Query calculations, members, values and quantities |
| `validation` | `sysml-rs-validation` | `sysml_validation` | Run semantic checks and report diagnostics |
| `json` | `sysml-rs-json` | `sysml_json` | Read and write JSON |
| `engine` | `sysml-rs-engine` | `sysml_engine` | Use convenience methods on `Batch` |
| `sysml` | `sysml-rs` | `sysml` | Access all components through one dependency |
| `cli` | `sysml-rs-cli` | | Run [command-line tools](command-line.md) with the `sysml-cli` binary |
| `python` | `sysml-python` | | Build the native module behind [Python](reading.md). Internal to this repository |

For a checker, add these dependencies to Cargo.toml. Adjust both paths to your checkout.

```toml
[dependencies]
sysml-semantics = { package = "sysml-rs-semantics", path = "../sysml-rs/semantics" }
sysml-validation = { package = "sysml-rs-validation", path = "../sysml-rs/validation" }
```

These crates are unpublished. Load a `sysml_semantics::batch::Batch`, call `batch.complete()?`, then
`sysml_validation::validate(&batch)?`. Validation uses the intrinsic evaluation in semantics, which also
handles filters and instance solving. It needs no `sysml-rs-evaluation`.

Add `sysml-rs-evaluation` in the same way to call `sysml_evaluation::evaluate_feature_value(&batch, handle)` or
`sysml-rs-json` for `sysml_json::write_source_json` on an explicit snapshot. Each borrows the same graph.
You can pass a handle directly from a lookup without serializing or rebuilding the model.

## Build and test

From the repository root, run `cargo test` to check the workspace and `cargo doc --open -p sysml-rs`
to browse the API. See [Contributing](../CONTRIBUTING.md) for tooling and release instructions.

## Load, read, edit

A `Batch` is one model with all its files. A `Handle` is one element in it.

```rust
use sysml_engine::batch::{Batch, Edit};
use sysml_engine::views::{definition, feature};
use sysml_engine::Error;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = "package Drone {
        part def Motor;
        part def Quadcopter { part motor : Motor; }
        alias Copter for Quadcopter;
    }";
    let mut model = Batch::parse("drone.sysml", source)?;
    assert!(model.unbound_references()?.next().is_none());

    let quadcopter = model.find("Drone::Quadcopter")?.ok_or(Error::Missing)?;
    let parts = definition::owned_part(&model, quadcopter)?;
    let types = feature::r#type(&model, parts[0])?;
    assert_eq!(model.declared_name(types[0])?, Some("Motor"));

    model.edit_model(&[Edit::Name(quadcopter, "Carrier")])?;
    model.bind()?;
    assert_eq!(model.find("Drone::Carrier")?, Some(quadcopter));
    assert_eq!(model.find("Drone::Copter")?, Some(quadcopter));
    Ok(())
}
```

- `sysml_engine::views` has a module for each metaclass, with a function for each property. A handle of the wrong metaclass
  gives `Error::WrongKind`. A single value is a `Result<Option<Handle>>`, a list a `Result<Vec<Handle>>` in model order.
- `find` gives the element, `resolve_global` the element and the membership that names it. A missing name is `Ok(None)`. An
  answer that depends on a missing name is `Err(Error::Pending)`. `resolve`, `resolve_local` and `resolve_visible` search
  from a scope.
- `of_kind` iterates over a metaclass with its subtypes, `of_kind_in` below one element.
- A handle belongs to its `Batch`. It stays valid across edits, except for implied elements.

## Files and libraries

| Call | Use |
|---|---|
| `Batch::load(path)` | A file or a directory |
| `Batch::loader().library(path).load_paths(&models)` | [Named options for libraries and workers](packages.md#load-and-check) |
| `Batch::load_paths(&models, &libraries, workers)` | Files and directories. The libraries are read first |
| `Batch::load_files(&models, &libraries, workers)` | Files in exactly this order |
| `Library::load(&paths, workers)`, then `library.load_model(&models, workers)` | One library for many models |
| `sources::prepare_files`, `sources::prepare_buffers`, then `Batch::from_prepared` | See the outcome of every file first, or mix files and text |

The loaders return the first failure as a `LoadError`. It has the diagnostics of the bytes that failed, even if the file has
changed since.

```rust
use sysml_engine::batch::{Batch, LoadError};

fn main() {
    let source = "package Drone {\r\n  part def Motor {";
    let Err(LoadError::Parse(path, failure)) = Batch::parse("drone.sysml", source) else {
        panic!("expected an incomplete package");
    };
    let error = &failure.diagnostics[0];
    eprintln!("{}: {error}", path.display());
    assert_eq!((error.line, error.column), (2, 19));
}
```

A name that is not found is no failure. `unbound_references()` gives each one with its index in `references()`, and
`reference_conflicts()` the known reasons under the same index.

## Implied relationships and checks

Rust reads never change the model. Request implied relationships explicitly.

- `complete()` adds all of them, `complete_memberships(type)` only what the inherited members of one type need.
- `validate_model_sources()` adds what the models need and checks them. `validate()` checks every source and needs
  `complete()` before.
- An edit removes the implied elements and all bindings. `bind()` resolves the names again and leaves the rest for later.
  `refresh()` also repeats the completion if a library element was edited.
- `inferred()` lists the direct proposals before anything is added. `generated()` walks the added elements. `is_implied` is
  true for the relationships among them, and `is_required` for those that a rule of the standard asks for by itself.
  Implied elements have no source location. Call `complete()` before other reads if their order in an export
  has to be the same each time.

## Edits

`edit_model(&edits)` applies a group of `Edit` values or none of them. References keep their elements. `edit(&edits)` is a
text edit. Every name is looked up again, so a rename can leave a reference unresolved.
`reference.retarget(path)` makes the edit for one name. It fails with `Error::StaleReference` if that name has changed since.

`create(kind)` gives a detached element. Attach it through a membership.

```rust
use sysml_engine::batch::{Batch, Edit, ListEdit};
use sysml_engine::builder::Field;
use sysml_engine::{Error, Kind};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut model = Batch::parse("drone.sysml", "package Drone { part spare : Motor; }")?;
    let drone = model.find("Drone")?.ok_or(Error::Missing)?;
    let motor = model.create(Kind::PartDefinition)?;
    model.edit_model(&[Edit::DeclaredName(motor, Some("Motor"))])?;
    let member = model.create(Kind::OwningMembership)?;
    model.edit_containment(member, Field::OwnedRelatedElement, ListEdit::Add(Some(motor)))?;
    model.edit_containment(drone, Field::OwnedRelationship, ListEdit::Add(Some(member)))?;
    model.bind()?;
    assert_eq!(model.references()[0].target, Some(motor));
    Ok(())
}
```

`explicit_elements()` walks what was parsed, loaded or created, `elements()` also what was added. `location(handle)` is the
original file and index, `containing_document(handle)` the file of the current owner.

## Values

`evaluate`, `evaluate_calculation` and `evaluate_quantity_in` answer as [in Python](values.md). They return an `Evaluation`, or a
`QuantityError` that names the cause. `evaluate_calculation_with(expression, Members::AllListed)` is
`all_members_listed=True`. The example `convert` prints a value in a unit.

```sysml
// span.sysml
package Trip {
    private import SI::*;
    attribute span = 1 [m] + 8 [cm];
}
```

With this file in the repository root and `SYSML_LIBRARY` [set](../README.md#standard-library),
`cargo run -p sysml-rs-engine --example convert -- span.sysml SI::cm` prints `108 SI::cm`.

## JSON

- [`save_json`](packages.md#save-after-checking) works before or after validation and returns the layout.
  Use `write_source_json` on explicit sources and `write_expanded_json` for implied elements too.
  Discard partial output on error.
- `explicit_snapshot()` copies a completed model without its implied elements. It refuses unresolved names, and
  `explicit_snapshot_with_references()` keeps their text.
- `write_model_json` leaves out the library, and `model_layout()` is its layout. `library.read_json(bytes)` reads such a file
  over a `Library`. `inferred_layout(label)` and `restore(layout)` make the model.
- `Interchange::read(bytes)` reads the records, and `into_batch(label)` makes a model of them. `into_documents`,
  `into_sources` and `into_layout` take the number of records of each file, with its language and role. `replaced_names()` lists
  the member names that were derived again. For a file with a library package of your own, use `single_source` with `restore`.

## Low-level Python

`model` is built on `sysml_rs.load_batch`, which gives plain records. It raises an exception for a file that fails, and is
read-only unless you pass `editable=True`. With `expand=True` it adds the implied relationships.

```python
from pathlib import Path
from sysml_rs import load_batch, parse_syntax, syntax_diagnostics

Path("drone.sysml").write_text("package Drone { part def Motor; part spare : Motor; }")
batch = load_batch(["drone.sysml"])
for i in range(batch.reference_count):
    reference = batch.reference(i)
    print(reference.text, reference.span, reference.target.qualified_name)

tree = parse_syntax("sysml", b"package Drone;")
print(tree.token_count, tree.token(0), tree.node(tree.node_count - 1))
problems, truncated = syntax_diagnostics("sysml", b"package Drone {")
print(problems[0].line, problems[0].column, truncated)
```

```text
Motor (45, 50) Drone::Motor
3 ('package', 0, 7) ('RootNamespace', 0, 0, 4)
1 16 False
```

- The nodes of a syntax tree are in postorder. A node has its rule, the index of its first descendant and its range of tokens.
  The last node is the root.
- `batch.unbound_indices` has the indices of the unresolved references, and `batch.element(file, index)` one element.
  `batch.validate()` checks, best with `expand=True`, and `batch.implemented_checks()` lists the checks.
- `batch.generated(i)`, up to `batch.generated_count`, gives the implied elements. Their `location` is `None`.
  `relationship.ends()` gives both ends.
- `build_document(language, data)` gives the elements of one file before any name is resolved. `finalize=True` adds the defaults
  of the metamodel. `sysml-cli build-library DIRECTORY [--finish]` does it for a tree of files.
- `element.name` is the stored name, `effective_name` the derived one. A pending answer raises `RuntimeError` here.
- `read_json(data)` reads model JSON as records, without making a model.
