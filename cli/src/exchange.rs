//! Read and write models in the standard JSON serialization, for other tools.
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use sysml_engine::batch::{Batch, Contents, Derived, Reading, StandardFile};
use sysml_engine::sources::{read_source, Source, SourceRole};

const USAGE: &str = "sysml-cli exchange [--library PATH ...] [--output DIR] \
    [--no-implied] [--no-derived | --known-derived] [--] PATH ...";

const OPTIONS: &str = "\
Write each model file as the standard JSON array of its root namespace.
PATH is a .sysml, .kerml or standard .json file, or a directory to scan
recursively for the first two.
  --library PATH   Load the file or tree of a used project. May be repeated.
  --output DIR     Write FILE.json into this directory for each FILE. Without it,
                   the array of the only model goes to stdout.
  --no-implied     Leave out implied relationships. Derived values then describe
                   the model without them.
  --no-derived     Leave out derived values. The published schema requires them.
  --known-derived  Leave out only the derived values that are not known

Derived values and implied relationships in a .json file are derived again. What
the file says otherwise goes to stderr, as do members that the language lacks
and references to an element that only its position in a library identifies.
For project files (.kpar) use 'python -m sysml_rs pack' and 'unpack'.

Exit status:
  0  Every file was written. Differences do not change it.
  2  An input that was rejected, an unresolved name or unknown value, or wrong
     usage. The message names the element.";

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    let mut libraries = Vec::new();
    let mut models = Vec::new();
    let mut output = None;
    let mut contents = Contents {
        derived: Derived::All,
        implied: true,
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                crate::output(format_args!("{USAGE}\n\n{OPTIONS}"))?;
                return Ok(ExitCode::SUCCESS);
            }
            Some("--library") => {
                let path = args.next().ok_or("--library needs a file or directory")?;
                libraries.push(PathBuf::from(path));
            }
            Some("--output") if output.is_none() => {
                let path = args.next().ok_or("--output needs a directory")?;
                output = Some(PathBuf::from(path));
            }
            Some("--no-implied") if contents.implied => contents.implied = false,
            Some("--no-derived") if contents.derived == Derived::All => {
                contents.derived = Derived::Omitted
            }
            Some("--known-derived") if contents.derived == Derived::All => {
                contents.derived = Derived::Known
            }
            Some("--") => {
                models.extend(args.map(PathBuf::from));
                break;
            }
            Some(flag) if flag.starts_with('-') => {
                return Err(format!("Unknown or repeated option {flag:?}\n{USAGE}"))
            }
            _ => models.push(PathBuf::from(arg)),
        }
    }
    if models.is_empty() {
        return Err(format!("Supply a model\n{USAGE}"));
    }
    crate::input::require(&libraries)?;
    crate::input::require(&models)?;
    let (libraries, mut standard) = split(libraries, SourceRole::Library);
    let (models, own) = split(models, SourceRole::Model);
    standard.extend(own);
    let mut batch = Batch::load_paths(&models, &libraries, 0).map_err(|e| e.to_string())?;
    if !standard.is_empty() {
        let data = standard.iter().map(|source| {
            read_source(&source.path).map_err(|e| crate::input::unreadable(&source.path, &e))
        });
        let data = data.collect::<Result<Vec<_>, _>>()?;
        let files = standard.into_iter().zip(&data);
        let files = files.map(|(source, data)| StandardFile { source, data });
        let reading;
        (batch, reading) = batch
            .read_standard(files.collect())
            .map_err(|e| e.to_string())?;
        report(&batch, &reading)?;
    }
    let files: Vec<_> = batch
        .documents()
        .iter()
        .enumerate()
        .filter(|(_, document)| document.source.role == SourceRole::Model)
        .map(|(i, document)| (i, document.source.path.clone()))
        .collect();
    let targets = match &output {
        None if files.len() == 1 => None,
        None => return Err(format!("Several models need --output DIR\n{USAGE}")),
        Some(directory) => Some(targets(directory, &files)?),
    };
    // A link can give one file two names.
    let documents = batch.documents().iter();
    let inputs: HashSet<_> = documents.filter_map(|d| identity(&d.source.path)).collect();
    let mut outputs = HashSet::new();
    for target in targets.iter().flatten() {
        if let Some(file) = identity(target) {
            if inputs.contains(&file) {
                return Err(format!("{target:?} is an input"));
            }
            if !outputs.insert(file) {
                return Err(format!("{target:?} is the same file as another output"));
            }
        }
    }
    batch
        .standard_json(contents, |standard| {
            for (i, (document, path)) in files.iter().enumerate() {
                // A refused file leaves nothing behind.
                let mut data = Vec::new();
                standard
                    .write(*document, &mut data)
                    .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
                match &targets {
                    Some(targets) => File::create(&targets[i])
                        .and_then(|mut file| file.write_all(&data))
                        .map_err(|e| {
                            let name = crate::display_path(&targets[i]);
                            io::Error::other(format!("{name}: {e}"))
                        })?,
                    None => io::stdout().lock().write_all(&data)?,
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    Ok(ExitCode::SUCCESS)
}

fn split(paths: Vec<PathBuf>, role: SourceRole) -> (Vec<PathBuf>, Vec<Source>) {
    let (standard, text): (Vec<_>, Vec<_>) = paths
        .into_iter()
        .partition(|path| path.is_file() && path.extension().is_some_and(|e| e == "json"));
    let source = |path| Source {
        path,
        role,
        entry: "json",
    };
    (text, standard.into_iter().map(source).collect())
}

fn report(batch: &Batch, reading: &Reading) -> Result<(), String> {
    let open = batch.unbound_references().map_err(|e| e.to_string())?;
    for (_, site) in open {
        let id = batch.element_id(site.owner).map_err(|e| e.to_string())?;
        let property = site.field.name();
        crate::note(format_args!(
            "element {id}: no input has {property} {}",
            site.text
        ))?;
    }
    if reading.unchecked {
        crate::note(format_args!(
            "derived values and implied relationships were not compared, \
             they need the Kernel Semantic Library"
        ))?;
    }
    for d in &reading.differences {
        let computed = d.computed.as_deref().unwrap_or("not known");
        crate::note(format_args!(
            "element {}: {} is {} in the file, {computed} here",
            d.element_id, d.property, d.stated
        ))?;
    }
    for d in &reading.implied {
        let place = if d.in_file { "the file" } else { "this model" };
        crate::note(format_args!(
            "element {}: only {place} has the implied {}",
            d.owner_id,
            d.kind.name()
        ))?;
    }
    for (id, member) in &reading.unknown_members {
        crate::note(format_args!("element {id}: unknown member {member:?}"))?;
    }
    for r in &reading.positional {
        crate::note(format_args!(
            "element {}: {} {} is {} in this library, which holds only for the \
             library that the file was written with",
            r.element_id, r.property, r.target_id, r.found
        ))?;
    }
    Ok(())
}

#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let info = path.metadata().ok()?;
    Some((info.dev(), info.ino()))
}

#[cfg(not(unix))]
fn identity(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

fn targets(directory: &Path, files: &[(usize, PathBuf)]) -> Result<Vec<PathBuf>, String> {
    let mut taken = HashSet::new();
    files
        .iter()
        .map(|(_, path)| {
            let mut name = path.file_stem().unwrap_or_default().to_owned();
            name.push(".json");
            let target = directory.join(name);
            if !taken.insert(target.clone()) {
                return Err(format!("two models would be written to {target:?}"));
            }
            Ok(target)
        })
        .collect()
}
