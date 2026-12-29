//! Ordered UTF-8 input lists shared by the standalone drivers.
use std::path::Path;
use sysml_engine::sources::{Source, SourceRole};

pub(super) fn read(path: &Path) -> Result<Vec<Source>, String> {
    let name = crate::display_path(path);
    let bytes = std::fs::read(path)
        .map_err(|error| format!("{name}: {}", crate::input::unreadable(path, &error)))?;
    let mut sources = Vec::new();
    for (index, row) in bytes.split(|&byte| byte == b'\n').enumerate() {
        let error = |message| format!("{name}:{}: {message}", index + 1);
        let row = std::str::from_utf8(row).map_err(|_| error("invalid UTF-8"))?;
        let row = row.strip_suffix('\r').unwrap_or(row);
        if row.is_empty() {
            continue;
        }
        let mut fields = row.split('\t');
        let entry = match fields.next() {
            Some("sysml") => "sysml",
            Some("kerml") => "kerml",
            _ => return Err(error("expected sysml or kerml followed by a tab")),
        };
        let file = fields.next().ok_or_else(|| error("missing path"))?;
        if file.is_empty() || file.contains('\0') {
            return Err(error("invalid path"));
        }
        let role = match fields.next() {
            None | Some("library") => SourceRole::Library,
            Some("model") => SourceRole::Model,
            _ => return Err(error("expected model or library")),
        };
        if fields.next().is_some() {
            return Err(error("extra column"));
        }
        sources.push(Source {
            path: file.into(),
            role,
            entry,
        });
    }
    if sources.is_empty() {
        return Err(format!("{name}: empty file list"));
    }
    Ok(sources)
}
