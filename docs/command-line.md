# The command line

Use `sysml-cli` to check, evaluate and convert models. Run `sysml-cli --help` for commands or
`sysml-cli check --help` for options. Use [Python](reading.md) to query individual elements.

[Install the CLI and Python package](../README.md#install) and [set up the library](../README.md#standard-library).
Save these files in an empty directory and run the examples there in order.

```sysml
// catalog.sysml
package Catalog {
    part def Battery;
}
```

```sysml
// drone.sysml
package Drone {
    part def Quadcopter {
        part battery : Catalog::Battery;
        part camera : Catalog::Camera;
    }
}
```

## Exit status

| Status | Meaning |
|---|---|
| 0 | Success. Warnings and undecided checks do not change it, but see `--warnings-as-errors` below |
| 1 | `check` or `bind` found unresolved names or errors in the model. The output is complete |
| 2 | Wrong usage, a rejected or unreadable file, or an internal error |

## Check a model

`check` reads all the files together, resolves names and checks the rules. Here the catalog
declares a battery but the drone also needs a camera. To read the report from another program,
save standard output and check the exit status.

```sh
sysml-cli check --library "$SYSML_LIBRARY" --format json catalog.sysml drone.sysml > report.json ||
    echo "status $?"
python - <<'END'
import json
with open("report.json") as report:
    for finding in json.load(report)["diagnostics"]:
        if finding["severity"] == "error":
            print(finding["file"], finding["line"], finding["column"], finding["code"])
END
```

```text
status 1
drone.sysml 5 23 unresolved-name
```

- `--format pretty` marks the problem in the source. It is the default when standard error
  goes to a terminal. Set `NO_COLOR` to turn off color. Redirected output has no color.
- `--format compact` starts each finding with `file:line:column: severity[code]: message` when
  the position is known. This is the default when standard error goes to a file or pipe.
  Both text formats use standard error.
- `--format json` writes one object to standard output. Its `diagnostics` array is empty
  for a clean report. A usage error gives no JSON report.

If any file is rejected, the report lists input problems and the checker skips name resolution
and validation for the whole model.

Each JSON finding has `file`, `severity` (`error`, `warning` or `undecided`), `code`, `message`,
`related` (other locations with their own file, position and message) and `blocked` (the number
of dependent findings). It can also have `help`, `element`, `expected` and `found`.
When known, `line` and `column` start at one. A column counts Unicode characters, including
a tab and excluding a leading byte order mark. The range `start_byte` to `end_byte` counts
bytes in the original file from zero and excludes the end.

The report groups related findings by default. Use `--all` to list them separately.
Duplicate declarations in the same namespace are errors by default.
`--warnings-as-errors` turns every warning into an error. See [Checking](checking.md) for
the rules and [Known limits](limits.md) for problems the checker can miss.

Give files or directories, searched recursively. Use `--` before paths starting with a dash.
Repeat `--library PATH` for additional libraries. Library names and constraints are checked
only with `--include-libraries` or when you give libraries alone. Use `--workers N` to limit
the number of threads. Zero selects the available parallelism.

### Reuse a library between checks

On Unix, `check` can reuse a [bound model](loading.md#reopening-a-model) and rerun
validation. After an edit it can still reuse unchanged model files and the library
supplied with `--library`. Checking libraries alone or passing `--include-libraries`
with library paths bypasses caching.

To prepare a library ahead of time, run `sysml-cli library prepare [PATH ...] [--workers N]`.
With no paths it uses `SYSML_LIBRARY`. For a custom set, give files or directories in the
same order as the `--library` options on `check`. Pass `--library` on every check,
even after preparation.

`sysml-cli library status` shows the directory, entry count and total bytes.
`sysml-cli library clear` removes the cached library sets in that directory, including those
created by Python or Rust. The same commands work with `python -m sysml_rs` in place
of `sysml-cli`. See [cache settings and limits](loading.md#reuse-a-library-across-processes).

## Check the syntax

```sh
sysml-cli syntax sysml drone.sysml
echo 'package Broken {' > broken.sysml
sysml-cli syntax sysml broken.sysml || echo "status $?"
```

```text
23	65	drone.sysml
broken.sysml: byte 17: syntax
  line 2, column 1: unexpected end of input, a closing } is missing, package Broken (line 1) is still open
status 2
```

An accepted file gives its number of tokens and of syntax tree nodes. Write `kerml` for a KerML file. `sysml-cli syntax-library
DIRECTORY` checks a whole tree of both languages.

## Resolve the names

```sh
sysml-cli bind catalog.sysml drone.sysml || echo "status $?"
```

```text
"drone.sysml": line 5, column 23, bytes 120..135: unresolved "Catalog::Camera" at FeatureTyping.type[0] (expected Type) 'Camera' was not found in Catalog.
library_files=0 model_files=2 elements=20 references=2 bound=1 unresolved=1 library_unresolved=0 model_unresolved=1
status 1
```

- You can name files and directories. A directory is searched with its subdirectories.
- `--library PATH` adds a library file or directory. Repeat it for several. Libraries are loaded first. Give it the standard
  library, `--library "$SYSML_LIBRARY"`, as soon as your model uses it, and always when you check or calculate.
- `--allow-unresolved` accepts unresolved names. They are still printed, but the status is 0.
- A name that is only missing because of another one is not listed, and neither is a check that waits for it. A line below the
  missing name counts them: `2 more names and 24 checks cannot be decided until "Camera" is found`. Further lines have the
  other places of the same mistake and what can follow from it. `--all` lists everything by itself.
- Without the standard library one line has the packages that were not found, and one counts what can depend on it.
- For unresolved names in library files you get one line with their number. `--include-libraries` prints them too, and then
  they change the status.

## Check the rules

`--validate` prints the findings for people, `--validation-json` writes them for programs:

```sh
sysml-cli bind catalog.sysml --library "$SYSML_LIBRARY" --validation-json > findings.json
python -c 'import json; print(json.load(open("findings.json"))["diagnostics"])'
```

```text
[]
```

The JSON object has

- `diagnostics`: file, role (`model` or `library`), `severity`, `code`, `rule`, `message` and the element of each finding,
  with line, column and byte positions. A value that is not known is missing or `null`.
- `unresolved_names`, and their number in `unresolved`, if there are any.
- `shared_root_names`, if several files declare the same name at the top.

[Checking](checking.md) explains the findings. An error gives status 1, even with `--allow-unresolved`.
`--warnings-as-errors` makes an error of every warning. Library files are
checked only with `--include-libraries`, or if you name no model. Only then do their problems change the status. The JSON
object always has every finding and every unresolved name, also the names that libraries lack.

## Calculate the values

```sysml
// battery.sysml
package Energy {
    private import SI::*;
    attribute charge = 5 [A] * 1 [h];
}
```

```sh
sysml-cli bind battery.sysml --library "$SYSML_LIBRARY" --evaluate > values.json
python - <<'END'
import json
for row in json.load(open("values.json"))["cases"][0]["evaluations"]:
    print(row["expression"]["path"], row["calculated"][0]["quantity"]["number"])
END
```

```text
Energy::charge/1/1 {'integer': 18000}
```

There is a row for each written value, each bound of a multiplicity and each result of a calculation. `values` is the answer
of the declaration, `calculated` that of a calculation. [Values](values.md#two-questions) explains the difference. An
expression without an answer has no such entry.

## Write JSON

```sh
sysml-cli bind catalog.sysml --source-json > catalog.json
sysml-cli read-json catalog.json > copy.json
cmp catalog.json copy.json
mkdir standard
sysml-cli exchange catalog.sysml --library "$SYSML_LIBRARY" --output standard
ls standard
```

```text
catalog.json
```

- `bind --source-json` writes the [model JSON](saving.md) that `model.load_json` reads. If a name is unresolved, the file
  keeps the text of the references, and the status is 1. `--allow-unresolved` drops the text. `--expanded-json` writes the
  implied relationships too.
- `read-json` checks such a file and writes it again in its normal form. It does not resolve or check the model.
- `exchange` writes the [standard JSON](saving.md#standard-json) for other tools, one file for each model. A single
  model goes to standard output without `--output`. The directory must exist. It also reads standard `.json` files, and
  prints where they say something else than this parser. `--no-implied`, `--no-derived` and `--known-derived` leave parts
  out.
- `python -m sysml_rs pack` and `unpack` handle [project files](saving.md#project-files).

## Many files in a fixed order

`--files LIST` takes the place of all paths. Each line of the list has a language, a path and the role `model` or `library`,
separated by tabs. Without a role it is a library.

```sh
printf 'sysml\tdrone.sysml\tmodel\nsysml\tcatalog.sysml\n' > files.tsv
sysml-cli bind --files files.tsv --allow-unresolved 2> problems.txt
```

```text
library_files=1 model_files=1 ... model_unresolved=1
```

The language in the list counts, not the suffix. Paths are relative to the current directory. A path that you repeat is loaded
again.

`sysml-cli syntax --file-list LIST --diagnostics` checks the syntax of such a list and writes one JSON object for each file, in
order. Its `status` is `accepted`, `rejected` for a mistake in the file, or `refused` if the file exceeds a limit of the parser. The
exit status is 0 as soon as all files could be read. `truncated` tells that there were more problems.

`--workers N` sets how many threads read files, check the model and write JSON. Without it all processors are used.
