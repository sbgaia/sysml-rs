//! Inputs that cannot be used, each explained in one line, and places in sources.
use crate::display_path;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use sysml_engine::batch::Batch;
use sysml_engine::sources::{read_source, Source, SourceRole};
use sysml_engine::{Kind, Result as EngineResult};
use sysml_syntax::{positions, Position};

pub(super) fn unreadable(path: &Path, error: &io::Error) -> String {
    if path.is_dir() && error.kind() != io::ErrorKind::PermissionDenied {
        "is a directory".into()
    } else if error.kind() == io::ErrorKind::NotFound {
        "no such file or directory".into()
    } else {
        error.to_string()
    }
}

/// Read a whole UTF-8 file.
pub(super) fn text(path: &Path) -> Result<Vec<u8>, String> {
    let name = display_path(path);
    let bytes = std::fs::read(path).map_err(|e| format!("{name}: {}", unreadable(path, &e)))?;
    match std::str::from_utf8(&bytes) {
        Ok(_) => Ok(bytes),
        Err(e) => Err(format!("{name}: byte {}: invalid UTF-8", e.valid_up_to())),
    }
}

/// A missing path has no suffix or content to complain about.
pub(super) fn require(paths: &[PathBuf]) -> Result<(), String> {
    let missing = |path| Some((path, std::fs::metadata(path).err()?));
    match paths.iter().find_map(missing) {
        // The other files are still checked if a source is missing.
        Some((path, error))
            if !path
                .extension()
                .is_some_and(|e| e == "sysml" || e == "kerml") =>
        {
            Err(format!(
                "{}: {}",
                display_path(path),
                unreadable(path, &error)
            ))
        }
        _ => Ok(()),
    }
}

/// An empty source is a valid model without elements, but rarely meant.
pub(super) fn note_empty(path: &Path) -> Result<(), String> {
    crate::note(format_args!("{}: the file is empty", display_path(path)))
}

/// The positions of (document, byte) places. Each file is read once more, and
/// one that has become unreadable or shorter since the load has no positions.
pub(super) fn places(batch: &Batch, wanted: &[(usize, usize)]) -> Vec<Option<Position>> {
    let mut found = vec![None; wanted.len()];
    let mut files = BTreeMap::<_, Vec<_>>::new();
    for (i, &(document, _)) in wanted.iter().enumerate() {
        files.entry(document).or_default().push(i);
    }
    for (document, rows) in files {
        let offsets: Vec<_> = rows.iter().map(|&i| wanted[i].1).collect();
        let Ok(bytes) = read_source(&batch.documents()[document].source.path) else {
            continue;
        };
        if offsets.iter().all(|&offset| offset <= bytes.len()) {
            for (i, place) in rows.into_iter().zip(positions(&bytes, &offsets)) {
                found[i] = Some(place);
            }
        }
    }
    found
}

pub(super) fn role(source: &Source) -> &'static str {
    match source.role {
        SourceRole::Library => "library",
        SourceRole::Model => "model",
    }
}

/// Text for a byte range, such as `line 2, column 5, bytes 20..24`.
pub(super) fn range(place: Option<Position>, start: u32, end: u32) -> String {
    let place = place.map(|p| format!("line {}, column {}, ", p.line, p.column));
    format!("{}bytes {start}..{end}", place.unwrap_or_default())
}

/// Each root name declared in more than one document, with these documents.
/// The languages permit this, so it is information and no finding.
pub(super) fn shared_root_names(batch: &Batch) -> EngineResult<BTreeMap<String, Vec<usize>>> {
    let mut declared = BTreeMap::<String, Vec<usize>>::new();
    for (index, document) in batch.documents().iter().enumerate() {
        let mut names = BTreeSet::new();
        for &member in batch.children(document.root)? {
            let kind = batch.kind(member)?;
            if kind.is_a(Kind::OwningMembership) {
                for &element in batch.children(member)? {
                    names.extend(batch.declared_name(element)?);
                    names.extend(batch.declared_short_name(element)?);
                }
            } else if kind.is_a(Kind::Membership) {
                let view = batch.names()?;
                names.extend(view.member_name(member)?);
                names.extend(view.member_short_name(member)?);
            }
        }
        for name in names {
            declared.entry(name.to_owned()).or_default().push(index);
        }
    }
    declared.retain(|_, documents| documents.len() > 1);
    Ok(declared)
}
