//! Check a two-file assembly and read a quantity in the unit used on the shop floor.
use std::{env, error::Error, path::Path};
use sysml::Model;

fn main() -> Result<(), Box<dyn Error>> {
    let library = env::var_os("SYSML_LIBRARY").ok_or("Set SYSML_LIBRARY first")?;
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples");
    let mut model = Model::loader()
        .library(library)
        .load_paths(&[here.join("catalog.sysml"), here.join("drone.sysml")])?;

    let report = model.report()?;
    for name in &report.unresolved {
        eprintln!("Unresolved name: {name}");
    }
    for finding in &report.findings {
        eprintln!("{}: {}", finding.severity.name(), finding.message);
    }
    if report.contains_errors() {
        return Err("Check the assembly before using its mass".into());
    }

    let mass = model.require("Drone::Quadcopter::frameMass")?;
    let gram = model.require("SI::g")?;
    let grams = model.evaluate_feature_quantity_in(mass, gram)?;
    println!("Frame mass = {grams} g");
    Ok(())
}
