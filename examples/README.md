# Drone examples

Run these commands from the repository root after [installation](../README.md#install).
The examples leave the input files alone. JSON stays in memory or in a temporary directory.

## Start without the standard library

| Example | Command | What to look for |
|---|---|---|
| [Build a drone in Python](build_drone.py) | `python examples/build_drone.py` | The front camera belongs to the assembly. The spare refers to the same type. |
| [Rename in Rust](rename.rs) | `cargo run -p sysml-rs --example rename` | A reference still points to the renamed sensor after a JSON round trip. |

These examples check identities and names. Many semantic checks need the library.

## Calculate and edit with the standard library

Set `SYSML_LIBRARY` as described in [installation](../README.md#install).
The last two examples read [the camera catalog](catalog.sysml) and [the assembly](drone.sysml).

| Example | Command | Result |
|---|---|---|
| [Calculate a payload in Python](payload.py) | `python examples/payload.py` | A third 350 g camera increases the payload from 0.800 kg to 1.150 kg. |
| [Edit two files in Python](change_camera.py) | `python examples/change_camera.py` | The existing front camera and the new rear camera both use `Catalog::Sensor` after reload. |
| [Check the assembly in Rust](frame_mass.rs) | `cargo run -p sysml-rs --example frame_mass` | The 1.2 kg frame weighs 1200 g. |

For a walkthrough see [Python construction](../docs/authoring.md) and [the Rust API](../docs/packages.md).
