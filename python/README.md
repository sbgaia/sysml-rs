# SysML v2 and KerML in Python

`sysml_rs` loads, checks, evaluates and edits models in the textual notation of SysML v2 and KerML. The experimental
Python distribution is named `sysml-rs`.

## Install

From the repository root, use Python 3.13 or 3.14, pip and Rust 1.95 or later with Cargo.
These commands use a POSIX shell and Python 3.13.

```sh
python3.13 -m venv .venv
. .venv/bin/activate
python -m pip install .
```

With a wheel built for your platform and Python version, replace the last command
with `python -m pip install FILE.whl`. You can skip the Rust toolchain in that case.

To distribute a wheel, follow the [release instructions](https://github.com/sbgaia/sysml-rs/blob/main/CONTRIBUTING.md#prepare-a-release).
The release script includes dependency notices and checks for local paths.

## Build a model without the standard library

Start `python` in the active environment. This example creates a spare motor in memory,
looks it up by name and prints its type.

```python
from sysml_rs import model

graph = model.new(libraries=())
with graph.edit():
    drone = graph.add_package("Drone")
    motor = drone.add_part_def("Motor")
    spare = drone.add_part("spare", type=motor)

assert graph.require("Drone::spare", model.PartUsage) is spare
print(spare.type[0].name)
```

```text
Motor
```

## Load a file with the standard library

`model.load` accepts a file, a directory or a list of both. For units, many checks and most
values you also need the [standard library](https://github.com/sbgaia/sysml-stdlib). Set `SYSML_LIBRARY`
to the directory containing `Kernel Libraries`, `Systems Library` and `Domain Libraries`.
For a sibling `sysml-stdlib` checkout, run the following in the shell from the parser repository root.

```sh
export SYSML_LIBRARY="$PWD/../sysml-stdlib"
```

Load all related files together. From the repository root, try the [drone examples](https://github.com/sbgaia/sysml-rs/blob/main/examples/README.md).

```python
from sysml_rs import model

graph = model.load(["examples/catalog.sysml", "examples/drone.sysml"], libraries=model.standard_library())
for finding in graph.report().errors:
    print(finding)
```

See [loading and caching](https://github.com/sbgaia/sysml-rs/blob/main/docs/loading.md)
or [repair a model and calculate its mass](https://github.com/sbgaia/sysml-rs/blob/main/docs/quickstart.md).
