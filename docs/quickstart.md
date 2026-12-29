# Check and repair a drone model

[Install the Python package](../README.md#python) and [set up the standard library](../README.md#standard-library).
Save this as `drone.sysml` in an empty directory. The misspelled type `Camra` is intentional.

```sysml
// drone.sysml
package Drone {
    private import SI::*;
    part def Battery {
        attribute mass : ISQ::MassValue default 800 [g];
    }
    part def Camera;
    part def Quadcopter {
        part battery : Battery;
        part camera : Camra;
        attribute frameMass : ISQ::MassValue = 1200 [g];
        attribute mass : ISQ::MassValue = frameMass + battery.mass;
    }
    part scout : Quadcopter {
        part :>> battery {
            attribute :>> mass = 950 [g];
        }
    }
    attribute scoutMass = scout.mass;
}
```

## Find the error

Start Python in that directory and run the examples in order.

```python
from sysml_rs import model

graph = model.load("drone.sysml", libraries=model.standard_library())
report = graph.report()
for finding in report.errors:
    print(finding)
```

```text
drone.sysml:10:23: error: Check the spelling and scope of the unresolved Type 'Camra'. [unresolved-name]
```

The report groups findings into `errors`, `warnings` and `undecided`. A missing type can prevent other checks.

## Repair the reference in memory

```python
missing, = [r for r in graph.unbound_references if r.source.role is model.SourceRole.MODEL]
with graph.edit():
    graph.retarget(missing, "Camera")
print(graph.report().findings)
```

The empty tuple `()` means there are no remaining findings. An edit block refreshes the model on exit.
If an exception interrupts the block, earlier edits survive.

## Inspect the parts

`require` looks up a qualified name. Use `of_type` to find every element of a given type in a file.

```python
quadcopter = graph.require("Drone::Quadcopter", model.PartDefinition)
for part in quadcopter.owned_part:
    print(part.name, "is a", part.type[0].name)

own, = graph.model_sources
print([part.qualified_name for part in own.of_type(model.PartUsage)])
```

```text
battery is a Battery
camera is a Camera
['Drone::Quadcopter::battery', 'Drone::Quadcopter::camera', 'Drone::scout', 'Drone::scout::battery']
```

## Calculate the mass

The scout replaces the default battery with a 950 g battery. Its 1200 g frame brings the total to 2.15 kg.

```python
mass = graph.require("Drone::scoutMass", model.AttributeUsage)
print(mass.evaluate_quantity_in("SI::kg"))
```

## Rename a type and save

```python
with graph.edit():
    quadcopter.declared_name = "Copter"
graph.explicit_snapshot().write_json("drone.json")

again = model.load_json("drone.json")
print(again.find("Drone::scout").type[0].name)
```

The last line prints `Copter`. The reference follows the rename, and the original text file stays unchanged.
The JSON includes the library. See [Saving](saving.md#leave-out-the-library) to omit it.
