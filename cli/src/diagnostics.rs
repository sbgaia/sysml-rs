//! Machine-readable syntax and validation reports.
use serde_json::{json, Value};
use std::io::{self, Write};
use std::path::Path;
use sysml_engine::batch::{validation, Batch};
use sysml_engine::sources::{read_source, SourceRole};
use sysml_engine::Error;
use sysml_syntax::{parse_detailed, Diagnostic, DiagnosticKind, ParseFailure, Position};

pub(super) fn write_list(path: &Path) -> Result<(), String> {
    // Keep only the reports so an unreadable input cannot leave a partial
    // stream that looks like a complete answer to a shorter request.
    let mut reports = Vec::new();
    for source in crate::file_list::read(path)? {
        let bytes = read_source(&source.path).map_err(|error| {
            let reason = crate::input::unreadable(&source.path, &error);
            format!("{}: {reason}", crate::display_path(&source.path))
        })?;
        serde_json::to_writer(&mut reports, &report(source.entry, &bytes))
            .map_err(|error| error.to_string())?;
        reports.push(b'\n');
    }
    io::stdout()
        .lock()
        .write_all(&reports)
        .map_err(|error| error.to_string())
}

/// One indented line for each finding after the first `skip`.
pub(super) fn findings(failure: &ParseFailure, skip: usize) -> String {
    let lines = failure.diagnostics.iter().skip(skip);
    let mut text: String = lines.map(|d| format!("\n  {d}")).collect();
    if failure.truncated {
        text.push_str("\n  further diagnostics omitted");
    }
    text
}

/// The first position followed by every finding on its own line. A file that
/// is not UTF-8 has one finding and one line.
pub(super) fn rejection(failure: &ParseFailure) -> String {
    let error = failure.primary_error();
    if let [only] = failure.diagnostics.as_slice() {
        if only.kind == DiagnosticKind::Encoding {
            return format!("byte {}: {} ({only})", error.1, error.0);
        }
    }
    format!("byte {}: {}{}", error.1, error.0, findings(failure, 0))
}

fn report(entry: &str, bytes: &[u8]) -> Value {
    let Err(failure) = parse_detailed(entry, bytes) else {
        return json!({"accepted": true, "status": "accepted", "refusal": null, "diagnostics": []});
    };
    let status = if failure.diagnostics.is_empty() {
        "refused"
    } else {
        "rejected"
    };
    let error = failure.primary_error();
    let mut record = json!({
        "accepted": false,
        "status": status,
        "refusal": format!("byte {}: {}", error.1, error.0),
        "diagnostics": failure.diagnostics.iter().map(diagnostic).collect::<Vec<_>>(),
    });
    if failure.truncated {
        record["truncated"] = true.into();
    }
    record
}

fn diagnostic(item: &Diagnostic) -> Value {
    let kind = match item.kind {
        DiagnosticKind::Encoding => "encoding",
        DiagnosticKind::Lexical(_) => "lexical",
        DiagnosticKind::Syntax => "syntax",
    };
    json!({
        "kind": kind, "start_byte": item.start, "end_byte": item.end,
        "line": item.line, "column": item.column,
        "message": item.to_string(),
    })
}

pub(super) fn write_validation(
    batch: &Batch,
    findings: &[validation::Diagnostic],
    unresolved: Vec<Value>,
) -> Result<(), String> {
    let names = batch.names().map_err(|error| error.to_string())?;
    let mut rows = Vec::with_capacity(findings.len());
    for (d, place) in findings.iter().zip(finding_places(batch, findings)) {
        let source = &batch.documents()[d.source].source;
        let kind = batch.kind(d.element).map_err(|error| error.to_string())?;
        let mut row = json!({
            "file": crate::display_path(&source.path),
            "role": crate::input::role(source),
            "severity": d.severity.name(),
            "code": d.code.name(),
            "rule": d.code.rule(),
            "message": d.message,
            "element": {
                "metaclass": kind.name(),
                "path": name_value(names.path(d.element))?,
            },
        });
        if source.role == SourceRole::Library {
            row["element"]["id"] = name_value(batch.element_id(d.element))?;
        }
        if let Some(span) = d.span {
            row["start_byte"] = span.start.into();
            row["end_byte"] = span.end.into();
            row["line"] = place.map(|p| p.line).into();
            row["column"] = place.map(|p| p.column).into();
        }
        rows.push(row);
    }
    let mut report = json!({});
    report["diagnostics"] = Value::Array(rows);
    if !unresolved.is_empty() {
        report["unresolved"] = unresolved.len().into();
        report["unresolved_names"] = unresolved.into();
    }
    let shared = crate::input::shared_root_names(batch).map_err(|error| error.to_string())?;
    if !shared.is_empty() {
        let file = |&d: &usize| crate::display_path(&batch.documents()[d].source.path);
        let rows = shared.iter();
        report["shared_root_names"] = rows
            .map(|(name, files)| json!({"name": name, "files": files.iter().map(file).collect::<Vec<_>>()}))
            .collect();
    }
    crate::output(report)
}

pub(super) fn finding_places(
    batch: &Batch,
    findings: &[validation::Diagnostic],
) -> Vec<Option<Position>> {
    // A finding without a span reads no position, whatever its place here.
    let start = |d: &validation::Diagnostic| d.span.map_or(0, |span| span.start as usize);
    let wanted: Vec<_> = findings.iter().map(|d| (d.source, start(d))).collect();
    crate::input::places(batch, &wanted)
}

fn name_value(value: sysml_engine::Result<impl ToString>) -> Result<Value, String> {
    match value {
        Ok(value) => Ok(Value::String(value.to_string())),
        Err(Error::Pending) => Ok(Value::Null),
        Err(error) => Err(error.to_string()),
    }
}
