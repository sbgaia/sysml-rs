"""Rename a definition used in another file and reopen the saved assembly."""

from pathlib import Path
from tempfile import TemporaryDirectory

from sysml_rs import model


def main() -> None:
    here = Path(__file__).parent
    library = model.Library(model.standard_library())
    graph = model.load([here / "catalog.sysml", here / "drone.sysml"], libraries=library)
    graph.report().raise_for_errors()

    camera = graph.require("Catalog::Camera", model.PartDefinition)
    quad = graph.require("Drone::Quadcopter", model.PartDefinition)
    with graph.edit():
        camera.declared_name = "Sensor"
        quad.add_part("rear", type=camera)
    graph.report().raise_for_errors()

    with TemporaryDirectory() as directory:
        path = Path(directory) / "assembly.json"
        graph.write_json(path, include_libraries=False, unresolved="reject")
        restored = model.load_json(path, libraries=library)

    restored.report().raise_for_errors()
    sensor = restored.require("Catalog::Sensor", model.PartDefinition)
    for position in ("front", "rear"):
        part = restored.require(f"Drone::Quadcopter::{position}", model.PartUsage)
        assert part.type == [sensor]
        print(f"{part.qualified_name} uses {sensor.qualified_name}")


if __name__ == "__main__":
    main()
