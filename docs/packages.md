# Use one model across crates

`sysml::Model` is an alias of `sysml::Batch`. The checker and JSON writer can use the same model.

```rust
use sysml::{Interchange, Model};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = "package Drone { part def Motor; part spare : Motor; }";
    let mut model = Model::parse("drone.sysml", source)?;
    let motor = model.require("Drone::Motor")?;
    model.rename(motor, "Drive")?;

    let report = model.report()?;
    assert!(report.unresolved.is_empty());
    let mut bytes = Vec::new();
    let layout = model.save_json(&mut bytes)?;
    let again = Interchange::read_with_references(&bytes)?.restore(layout)?;
    assert!(again.find("Drone::Drive")?.is_some());
    Ok(())
}
```

## Load and check

- `Model::load(path)` reads a file or directory. `Model::parse(label, text)` uses the
  suffix of the label to choose the language. Neither loads libraries by default.
- Use `Model::loader().library(path).load_paths(&[catalog, drone])?` for several files.
  Repeat `.library(path)` for additional libraries. The loader also accepts `.load(path)`
  and `.parse(label, text)`. Set `.workers(n)` to limit parallel work. The default,
  zero, uses the available parallelism.
- Reuse a bound `Library` with `library.load_model` or `library.parse_model(label, text)`.
- Handle load errors first. Then `model.report()?` checks the model sources. Inspect
  `report.findings` and `report.unresolved`. `report.contains_errors()` checks for unresolved
  names and error findings. Without the standard library, some checks remain undecided.
  [Frame mass](../examples/frame_mass.rs) loads the library and converts a quantity.
- `find` returns `Ok(None)` for a missing name. `require` returns `Err(sysml::Error::Missing)`.
  `rename` keeps references and refreshes the model. A failed refresh leaves the edit applied.

## Save after checking

`save_json` writes explicit sources including libraries and reference spellings, even after
validation has added implied relationships. Keep its returned layout with the bytes for
`restore`. Discard partial output on error. Use `write_expanded_json` to include implied
relationships. See [JSON](engine.md#json) for the other writers.

With [direct dependencies](engine.md#choose-your-crates) on `sysml-rs-semantics` and `sysml-rs-json`, use
`sysml_semantics::batch::Batch` and `sysml_json::write_source_json` for a bound model
before completion. After completion, take an explicit snapshot first.
