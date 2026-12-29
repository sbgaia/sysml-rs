//! Rename the camera and follow the original reference through a JSON round trip.
use std::error::Error;
use sysml::{views::feature, Interchange, Model};

fn main() -> Result<(), Box<dyn Error>> {
    let source = "package Drone { part def Camera; part spare : Camera; }";
    let mut model = Model::parse("drone.sysml", source)?;
    let camera = model.require("Drone::Camera")?;
    model.rename(camera, "Sensor")?;

    // No library here. Check name resolution even if some constraints are undecided.
    let report = model.report()?;
    if !report.unresolved.is_empty() {
        return Err(format!("Unresolved names: {:?}", report.unresolved).into());
    }

    let mut bytes = Vec::new();
    let layout = model.save_json(&mut bytes)?;
    let restored = Interchange::read_with_references(&bytes)?.restore(layout)?;
    let sensor = restored.require("Drone::Sensor")?;
    let spare = restored.require("Drone::spare")?;
    assert_eq!(feature::r#type(&restored, spare)?, [sensor]);
    println!("Drone::spare still refers to the renamed Drone::Sensor");
    Ok(())
}
