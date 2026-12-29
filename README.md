# SysML v2 and KerML in Rust

`sysml-rs` reads `.sysml` and `.kerml` files, resolves names across files, checks constraints and
evaluates expressions with units. Use Rust or Python to inspect and edit models, or run checks from the command line.

The API is experimental. See [known limits](docs/limits.md) and [differences from the standard](docs/checking.md#where-the-answers-differ-from-the-standard).

## Install

Build from the repository root with Rust 1.95 or later. These examples work without the standard library.

### Rust

Run the [rename example](examples/rename.rs) to see how a reference survives a rename and a JSON round trip.

```sh
cargo run -p sysml-rs --example rename
```

To use the parser in a sibling project, add this to its `Cargo.toml` and import `sysml::Model`.

```toml
[dependencies]
sysml = { package = "sysml-rs", path = "../sysml-rs/sysml" }
```

See [one model across crates](docs/packages.md) for a complete Rust example.

### Python

Use Python 3.13 or 3.14. Install `sysml-rs` and import `sysml_rs`.

```sh
python3.13 -m venv .venv
. .venv/bin/activate
python -m pip install .
python examples/build_drone.py
```

If you have a compatible wheel, use `python -m pip install FILE.whl` instead of building from source.

### Command line

```sh
cargo build --release -p sysml-rs-cli
export PATH="$PWD/target/release:$PATH"
sysml-cli syntax sysml examples/catalog.sysml examples/drone.sysml
```

Each line shows the token count, syntax tree node count and file path.

## Standard library

Most models need the [standard library](https://github.com/sbgaia/sysml-stdlib) for units, calculations
and base types. With a sibling checkout, run the following from the parser repository root.

```sh
export SYSML_LIBRARY="$PWD/../sysml-stdlib"
sysml-cli check --library "$SYSML_LIBRARY" examples/catalog.sysml examples/drone.sysml
```

For another location, point `SYSML_LIBRARY` at the directory containing `Kernel Libraries`,
`Systems Library` and `Domain Libraries`. Pass all related model files together so names resolve across files.

Use `--format json` for machine-readable diagnostics and `--warnings-as-errors` for stricter checks.
A clean report can still leave questions undecided. The parser does not simulate behavior or prove requirements.

Loading a project can create `.sysml-cache` in its root. Set `SYSML_RS_CACHE_DIR=""` to disable both
[model and library caching](docs/loading.md#reopening-a-model).

## Guides

Start with the [drone examples](examples/README.md) or [check and repair a model in Python](docs/quickstart.md).

| Task | Guide |
|---|---|
| Use Rust or the CLI | [Crates and API](docs/engine.md) · [Commands and exit codes](docs/command-line.md) |
| Load and inspect a model | [Files and libraries](docs/loading.md) · [Names and types](docs/reading.md) |
| Work with diagnostics and values | [Checks](docs/checking.md) · [Evaluation](docs/values.md) · [Units and library functions](docs/functions.md) |
| Build and edit a model | [Create elements](docs/authoring.md) · [Edit references](docs/editing.md) · [Save and exchange](docs/saving.md) |
| Work on the parser | [Contributing](CONTRIBUTING.md) · [Parser internals](docs/parser.md) · [Changelog](CHANGELOG.md) |

## License

Use the original code under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
Release wheels and CLI archives include their dependency notices.
