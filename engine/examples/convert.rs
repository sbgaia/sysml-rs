//! Express the span from docs/engine.md in a model-defined unit.
use std::env;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use sysml_engine::batch::Batch;

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("expected the path to span.sysml")?);
    let requested = args.next().ok_or("expected a unit such as SI::cm")?;
    let name = requested.to_str().ok_or("unit name must be UTF-8")?;

    let root = env::var_os("SYSML_LIBRARY").ok_or("set SYSML_LIBRARY")?;
    let model = Batch::load_paths(&[path], &[PathBuf::from(root)], 0)?;
    let span = model.find("Trip::span")?.ok_or("missing Trip::span")?;
    let binding = model.owned_feature_value(span)?.ok_or("missing binding")?;
    let expression = model.ends(binding)?.1.ok_or("missing value")?;
    let unit = model.find(name)?.ok_or("unit not found")?;
    let number = model.evaluate_quantity_in(expression, unit)?;
    println!("{number} {name}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
