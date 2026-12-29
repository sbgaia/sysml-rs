"""Build a typed assembly in memory without a standard library."""

from sysml_rs import model


def main() -> None:
    graph = model.new(libraries=())
    with graph.edit():
        drone = graph.add_package("Drone")
        camera = drone.add_part_def("Camera")
        quad = drone.add_part_def("Quadcopter")
        front = quad.add_part("front", type=camera)
        spare = drone.add_part("spare", type=camera)

    assert graph.require("Drone::Quadcopter::front", model.PartUsage) is front
    for part in (front, spare):
        assert part.type == [camera]
        role = "component" if part.is_composite else "reference"
        print(f"{part.qualified_name} ({role}) uses {camera.name}")


if __name__ == "__main__":
    main()
