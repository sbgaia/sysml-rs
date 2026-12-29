"""Recalculate the payload mass when a third camera is added."""

from sysml_rs import model


def main() -> None:
    graph = model.new(libraries=model.standard_library())
    with graph.edit():
        kit = graph.add_package("Payload")
        cameras = kit.add_attribute("cameras", value=2)
        mass = kit.add_attribute("cameraMass", value=350, unit="SI::g")
        mount = kit.add_attribute("mountMass", value=0.1, unit="SI::kg")
        total = kit.add_attribute(
            "totalMass", value=model.expr(cameras) * model.expr(mass) + model.expr(mount)
        )

    graph.report().raise_for_errors()
    print_mass(total)
    cameras.set_value(3)
    graph.report().raise_for_errors()
    print_mass(total)


def print_mass(total: model.AttributeUsage) -> None:
    kilograms = total.evaluate_quantity_in("SI::kg")
    if kilograms is None:
        raise ValueError("The payload mass has no value")
    print(f"Payload mass = {kilograms:.3f} kg")


if __name__ == "__main__":
    main()
