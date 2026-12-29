# Changelog

## 0.1.0 (2026-12-29)

The initial version. It is experimental, and its interfaces can change.

- Parse SysML v2 and KerML text and report syntax errors with their position. See [how the parser works](docs/parser.md).
- Suggest a correction for common mistakes, such as a missing operand in `attribute x = 1 * ;`.
- Leave out expression nodes that only pass on one child with the optional `compact-expressions` feature of
  `sysml-rs-syntax`. The full syntax tree is the default.
- Load several files with a standard library and resolve names across them.
- Report duplicate declarations and collisions between inherited members as errors. Hide conflicting imports
  before resolving names. See [checking a model](docs/checking.md#one-name-from-several-imports).
- Check model constraints. Questions that a check cannot settle are reported as undecided.
- Evaluate expressions, including quantities with units.
- Create and edit models in memory from Rust and Python.
- Save and load models as JSON and project files, and write standard JSON for other tools.
- Run checks, evaluation and export with the `sysml-cli` command.
- Use Python 3.13 or 3.14 through the `sysml_rs` module.
- Include dependency and Rust standard library notices in release wheels and CLI archives.

The Cargo packages are named `sysml-rs` and `sysml-rs-*`. The Rust import names are `sysml` and `sysml_*`.
See [Known limits](docs/limits.md) for gaps in coverage.
