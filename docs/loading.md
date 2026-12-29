# Loading files and libraries

Load related files together so references can resolve across files.
[Set up the library](../README.md#standard-library) and run the Python examples in order in an empty directory.

## Files and directories

Save two files. The second one uses the first.

```sysml
// catalog.sysml
package Catalog {
    part def Battery;
    part def Motor;
}
```

```sysml
// drone.sysml
package Drone {
    part def Quadcopter {
        part battery : Catalog::Battery;
        part motor[4] : Catalog::Motor;
    }
}
```

```python
from sysml_rs import model

graph = model.load(["drone.sysml", "catalog.sysml"])
print(graph.is_complete)
print([source.name for source in graph.sources])
```

```text
True
['drone.sysml', 'catalog.sysml']
```

- Pass a file, a directory, or a list that mixes both. A directory is searched with all its
  subdirectories for `.sysml` and `.kerml` files, in sorted order.
- A subdirectory or file in it that cannot be read is a warning of [the report](checking.md) with its path, and the other
  files load. What you name yourself must be readable.
- The order does not matter for names. It is the order of `graph.sources`.
- The suffix selects the language. SysML and KerML files can be mixed.
- A file that you name twice is loaded twice, as two sources.

## Text in memory

An editor has text that is not saved yet. `parse` takes one text, `parse_sources` several. The name
is only a label, but its suffix selects the language.

```python
graph = model.parse_sources([
    ("catalog.kerml", "package Catalog { class Battery; }"),
    ("drone.sysml", "package Drone { part battery : Catalog::Battery; }"),
])
print(graph.is_complete, graph.sources[0].language)
print(model.parse("package Garage;").sources[0].name)
```

```text
True Language.KERML
model.sysml
```

You can pass `str` or UTF-8 `bytes`. Positions count in the bytes that you passed.

## The standard library

`SI::kg`, `ScalarValues::Real` and the base type of every part come from the standard library. Pass its
files as `libraries`:

```python
graph = model.parse("part def Drone { attribute mass = 2 [SI::kg]; }",
                    libraries=model.standard_library())
print(graph.sources[0].role, graph.sources[-1].role)
print([source.name for source in graph.model_sources])
```

```text
SourceRole.LIBRARY SourceRole.MODEL
['model.sysml']
```

`standard_library()` lists the files below `SYSML_LIBRARY`. Nothing is ever downloaded by a load.

Without the library, names of your own files still resolve. But the implied types are missing, so most
checks and many values have no answer. Load the library for everything except a look at the names.

Your own library works the same way. `libraries` takes files, directories and lists too. Library files
are loaded first. They are not checked and not evaluated unless you ask for it.

## One library for many models

When you pass paths, each load reads the library again. To read it once, pass a `Library`:

```python
library = model.Library(model.standard_library())
small = model.parse("part def Scout :> Parts::Part;", libraries=library)
large = model.parse("part def Carrier :> Parts::Part;", libraries=library)
print(small.find("Parts::Part") is large.find("Parts::Part"))
```

```text
False
```

The models are independent. An edit in one of them, even of a library element, does not reach the
other. The `Library` never changes, and several threads can use it.

Pass it alone: all library files belong in one `Library`. Call `library.report()` once to see whether a
file is missing or has errors, since `model.Library` does not raise for that.

### Reuse a library across processes

On Unix, compatible Python, Rust and CLI builds share a disk cache. With `SYSML_LIBRARY`
set, optionally run `python -m sysml_rs library prepare` or `sysml-cli library prepare`
after installation. Passing library paths to `model.Library`, `model.load` or `model.parse`
also populates the cache. In Python, `model.Library.prepare()` returns the standard library.
Prepare custom sets together. Separate snapshots cannot be combined.

```python
catalog = model.Library.prepare(["catalog.sysml"])
graph = model.load("drone.sysml", libraries=catalog)
```

Rust offers `sysml::Library::prepare(path)` and `sysml::Library::load_cached(path)`,
or `prepare_paths(&paths, workers)` and `load_cached_paths(&paths, workers)` for sets.
Explicit preparation requires a usable cache. Ordinary loads fall back to source.
To pick up library changes, load a new `Library`. Existing objects keep their contents.

## Reopening a model

On Unix, Python `model.load`, Rust `Model::load` and `sysml-cli check` can reuse a bound
model from disk, with or without library paths. They reread the files and check path
spelling, order, model and library roles, source bytes and build compatibility.
Changing a model file invalidates the bound snapshot. For two or more model files,
a separate archive can supply the parsed records of unchanged files if the paths,
order and library contents still match. Only direct local and package-qualified type
references can reuse prior resolutions after checking the current scope. All others bind normally.
Validation runs afresh. A model with unresolved names can still be cached.
A preloaded `Library` takes part with the contents it was loaded from, as long as the cache
still has its snapshot. A model that extends a library element is then bound on each load.
Partial loads, text in memory and a partial or uncached `Library` skip model caching.
In-memory edits leave snapshots unchanged. You can safely delete cache files to free space.

The nearest directory above all model files with a `.git` or `.project.json` marker
holds `.sysml-cache`. A project snapshot must match a private checksum in the user cache.
The user cache also holds standalone and read-only project snapshots under `models/`.
[Library commands](command-line.md#reuse-a-library-between-checks) skip models and older formats.

Snapshots and archives can contain private data. Each directory keeps up to eight
of each kind, evicting the oldest write first. Each payload is limited to 128 MiB.
The user cache defaults to `$XDG_CACHE_HOME/sysml-rs` or `$HOME/.cache/sysml-rs`.
Set `SYSML_RS_CACHE_DIR` to an absolute directory you own with mode `0700`, or to
the empty string to disable caching. The older `SYSML_LIBRARY_CACHE` applies only
when `SYSML_RS_CACHE_DIR` is unset.

### What a cached load does

The first load after an upgrade that changes the cache format rebuilds from source once and
replaces the old snapshot. Later loads can reuse the new one.

A cache hit in Rust or Python returns a materialized graph in memory, with the same API as a
fresh load. Some property values are decoded when first needed.

Whole snapshots use a compact encoding. One with more than four million elements is neither
written nor decoded, and an ordinary load then binds from the source files instead.

Each source file is read once per load. The same bytes identify the snapshot and, on a miss,
go to the parser. Source hashing and verification of large library snapshots can run in
parallel, up to the `threads` or `workers` limit. The limit does not affect the result.

Only the CLI can skip building the graph for a check, through the separate opt-in marker below.

### Skip an exact repeat of a clean check

On Unix, `sysml-cli check` can remember that a check had no findings, and skip binding and
validation when it is repeated. This is experimental and off by default. Only the value `1` enables it:

```sh
SYSML_TRY_CLEAN_CHECK=1 sysml-cli check --library catalog.sysml drone.sysml
```

A repeat still finds and reads all files. It is skipped only if the source bytes, path spelling, order,
roles, `--warnings-as-errors`, `--all` and the build are the same. Its report and exit status are then
those of the full check. Modification times do not count. `--format` and `--workers` can differ.

- Only a check of models with `--library` is remembered, not one with `--include-libraries`. Any finding
  rules it out, including warnings, undecided checks and findings that the report hides.
- `sysml-cli check-worker` ignores the setting and always checks in full.
- The user cache holds up to 64 markers in `checks/`, evicting the oldest write first. They contain
  hashes, no source text or paths. Without a user cache, nothing is remembered.
- A damaged or truncated marker counts as unknown. The next clean check replaces it. Files that are not
  recognized, not private or linked elsewhere are never replaced, so that check stays uncached.
- Markers are not signed. Like the rest of the user cache, they rely on its private permissions.

`sysml-cli library clear` also removes the markers, so the next check runs in full. Its count and
`library status` cover library snapshots only. Bound models stay in the cache.

## Did it work?

A load keeps the good files when one fails to parse. Ask for the report first. To stop
on errors, call `raise_for_errors()` and handle `model.ReportError`.

```python
bad = model.parse("package Bad {", name="bad.sysml")
try:
    bad.report().raise_for_errors()
except model.ReportError as error:
    print(error.report.errors[0])
```

```text
bad.sysml:1:14: error: unexpected end of input, a closing } is missing, package Bad (line 1) is still open [syntax]
```

To inspect individual sources and unresolved names, use the graph directly.

```python
graph = model.parse_sources([
    ("good.sysml", "package Good { part camera : Camra; }"),
    ("bad.sysml", "package Bad {"),
])
print(graph.is_built, graph.is_complete)
for source in graph.sources:
    print(source.name, source.state)
    for problem in source.diagnostics:
        print("  ", problem.kind, problem.message)
for reference in graph.unbound_references:
    print(reference.source.name, reference.line_column, reference.text)
```

```text
False False
good.sysml SourceState.BUILT
bad.sysml SourceState.REJECTED
   DiagnosticKind.SYNTAX line 1, column 14: unexpected end of input, a closing } is missing, package Bad (line 1) is still open
good.sysml (1, 30) Camra
```

- `is_built` is true if every file could be read and parsed. A rejected file has `diagnostics` and no
  elements.
- `is_complete` is true if, in addition, every name in your own files was found. Names that are missing in
  a library do not count here. `graph.all_names_found(include_libraries=True)` counts these too, and
  `graph.unbound_references` lists all of them, with their `source.role`.
- Neither of them says that the model is valid. [`graph.report()`](checking.md) shows all problems at
  once, also those of the rules.

A diagnostic has `start_byte`, `end_byte`, `line`, `column`, `found` and `expected`. The last one lists
what the grammar allows at that place. It is a local guess: a file can need another correction later.
`source.diagnostics_truncated` tells that there were too many problems to list.

A file with another suffix, and a path without a usable name, raise `ValueError`.

## Two files with the same package

Two files can both declare a package `P`. The languages permit that, so it is no finding. But then a
reference to `P` from elsewhere finds two. This shows such names:

```python
graph = model.parse_sources([("a.sysml", "package P;"), ("b.sysml", "package P;")])
print({name: [source.name for source in sources]
       for name, sources in graph.shared_root_names().items()})
```

```text
{'P': ['a.sysml', 'b.sysml']}
```

The library counts too. It has packages called `Parts`, `Items`, `Actions` and `Requirements`, for example. A package of
yours with such a name makes every reference to it ambiguous, so choose another one.

## Read-only models

`frozen` has the same loading functions. Its models refuse edits and never add the
[implied relationships](reading.md#stated-and-implied) on their own. Request them with `expand=True`.

```python
from sysml_rs import frozen

graph = frozen.parse("part def Drone;", libraries=library, expand=True)
print(graph.find("Drone").supertypes(False)[0].qualified_name)
```

```text
Parts::Part
```

## Notes in the text

A note that starts with `//*` ends at the next `*/`, also on the same line, and the text after it
counts. Without a later `*/` it ends with its line.

```python
graph = model.parse("attribute rotors = 2 //* front */ + 2;", libraries=library)
print(graph.find("rotors").owned_feature_value.value.evaluate_calculation())
```

```text
[4]
```

## Options

`load`, `parse` and `parse_sources` take the same options. By default they load no libraries,
even if `SYSML_LIBRARY` is set. [`model.new()`](authoring.md) uses it automatically.

| Option | Meaning |
|---|---|
| `libraries` | Files, directories or one `Library`, loaded before the models |
| `threads` | How many threads read files, check the model and write JSON. By default as many as the machine offers |
| `expand` | `True` adds all implied relationships at once, instead of when they are needed |
| `editable` | `False` refuses edits, as `frozen` does |
