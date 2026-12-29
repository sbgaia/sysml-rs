//! Keep source rejection separate from checks that need a complete batch.
use super::{Finding, Sources};
use crate::{bind, display_path};
use std::path::{Path, PathBuf};
use sysml_engine::batch::{Batch, LibraryInput, ModelInput};
use sysml_engine::builder::SourceSpan;
use sysml_engine::library_cache::{CleanCheck, ModelCache};
use sysml_engine::sources::{
    self, discover_readable, prepare_sources, read_source, PreparedSource, Source, SourceError,
    SourceRole,
};
use sysml_syntax::{positions, Diagnostic, DiagnosticKind};

fn error(path: &Path, code: &str, message: String) -> Finding {
    Finding {
        file: display_path(path).into_owned(),
        severity: "error",
        code: code.into(),
        message,
        ..Finding::default()
    }
}

pub(super) enum Failure {
    Rejected(Vec<Finding>),
    Binding(String),
}

pub(super) struct Prepared {
    pub batch: Batch,
    pub files: Vec<Source>,
    pub bytes: Vec<Vec<u8>>,
    /// Where to record that a check of these bytes had no findings.
    pub clean: Option<CleanCheck>,
}

// A failed read occupies the gap before the next readable file.
fn read(files: &mut Vec<Source>, workers: usize, gaps: &mut Vec<(usize, Finding)>) -> Vec<Vec<u8>> {
    let reads = sources::collect(
        files.iter().collect(),
        workers,
        || (),
        |(), file| read_source(&file.path),
    );
    let mut reads = reads.into_iter();
    let mut bytes = Vec::with_capacity(files.len());
    files.retain(|file| match reads.next().unwrap() {
        Ok(data) => {
            bytes.push(data);
            true
        }
        Err(e) => {
            gaps.push((
                bytes.len(),
                error(&file.path, "read", crate::input::unreadable(&file.path, &e)),
            ));
            false
        }
    });
    bytes
}

pub(super) fn parse(files: &[Source], bytes: &[Vec<u8>], workers: usize) -> Vec<PreparedSource> {
    ModelInput::timed("source_parse", || {
        sources::collect(
            files.iter().zip(bytes).collect(),
            workers,
            || (),
            |(), (source, bytes)| {
                PreparedSource::parse(&source.path, source.role, bytes)
                    .expect("discovery checked the file suffix")
            },
        )
    })
}

/// Returns none if this exact check is known to have no findings. That is only
/// looked up when `clean` supplies the options that distinguish checks.
pub(super) fn prepare(
    libraries: Vec<PathBuf>,
    models: Vec<PathBuf>,
    workers: usize,
    include_libraries: bool,
    clean: Option<&[u8]>,
    mut snippets: Option<&mut Sources>,
) -> Result<Option<Prepared>, Failure> {
    let mut files = Vec::new();
    // Discovery failures occupy the gap before the next file in input order.
    let mut gaps = Vec::new();
    let count = ModelInput::timed("input_discover", || {
        discover(libraries, SourceRole::Library, &mut files, &mut gaps);
        let count = files.len();
        discover(models, SourceRole::Model, &mut files, &mut gaps);
        count
    });

    let mut bytes = Vec::new();
    // Checking libraries themselves binds all records together.
    let eligible = count < files.len() && (count == 0 || !include_libraries);
    if eligible && gaps.is_empty() && ModelCache::enabled() {
        // Keep the exact input through validation for fallback and diagnostic spans.
        bytes = ModelInput::timed("input_read", || read(&mut files, workers, &mut gaps));
        if gaps.is_empty() {
            // After a miss, the check continues with the bytes of this key.
            let clean = clean.filter(|_| count > 0).and_then(|options| {
                ModelInput::timed("clean_check_fingerprint", || {
                    CleanCheck::new(&files, &bytes, options)
                })
            });
            let known = clean.as_ref().and_then(|clean| {
                ModelInput::timed_lookup(["clean_check_hit", "clean_check_miss"], || {
                    clean.found().then_some(())
                })
            });
            if known.is_some() {
                return Ok(None);
            }
            let input = Batch::cached_sources(&files, &bytes, count, workers);
            if let ModelInput::Parsed {
                library, models, ..
            } = &input
            {
                let mut findings = Vec::new();
                // A cached library has no failed sources, but its files still
                // precede the model bytes used for rendering rejections.
                if let Some(LibraryInput::Parsed(records, _)) = library {
                    for (record, data) in records.iter().zip(&mut bytes[..count]) {
                        collect(record, &mut findings, snippets.as_deref_mut(), Some(data));
                    }
                }
                for (record, data) in models.iter().zip(&mut bytes[count..]) {
                    collect(record, &mut findings, snippets.as_deref_mut(), Some(data));
                }
                if !findings.is_empty() {
                    return Err(Failure::Rejected(findings));
                }
            }
            // Covers storage and any fallback. Almost nothing remains after a hit.
            let batch = ModelInput::timed("check_bind_inclusive", || {
                input
                    .bind(workers)
                    .or_else(|_| bind::assemble(parse(&files, &bytes, workers), workers))
            })
            .map_err(Failure::Binding)?;
            return Ok(Some(Prepared {
                batch,
                files,
                bytes,
                clean,
            }));
        }
    }
    let records = if bytes.is_empty() {
        ModelInput::timed("input_read_parse", || {
            prepare_sources(std::mem::take(&mut files), workers)
        })
    } else {
        parse(&files, &bytes, workers)
    };
    let mut findings = Vec::new();
    let mut gaps = gaps.into_iter().peekable();
    for (i, record) in records.iter().enumerate() {
        while let Some((_, issue)) = gaps.next_if(|(at, _)| *at == i) {
            findings.push(issue);
        }
        collect(
            record,
            &mut findings,
            snippets.as_deref_mut(),
            bytes.get_mut(i),
        );
    }
    findings.extend(gaps.map(|(_, issue)| issue));
    if !findings.is_empty() {
        return Err(Failure::Rejected(findings));
    }
    let batch = ModelInput::timed("model_bind_uncached", || bind::assemble(records, workers))
        .map_err(Failure::Binding)?;
    Ok(Some(Prepared {
        batch,
        files,
        bytes,
        clean: None,
    }))
}

fn discover(
    paths: Vec<PathBuf>,
    role: SourceRole,
    sources: &mut Vec<Source>,
    gaps: &mut Vec<(usize, Finding)>,
) {
    for path in paths {
        let files = if path.is_dir() {
            match discover_readable(&path) {
                Ok((files, closed)) => {
                    for (folder, reason) in closed {
                        gaps.push((sources.len(), error(&folder, "read", reason.to_string())));
                    }
                    files
                }
                Err(reason) => {
                    gaps.push((sources.len(), error(&path, "read", reason.to_string())));
                    continue;
                }
            }
        } else {
            vec![path]
        };
        for path in files {
            let entry = match path.extension().and_then(|e| e.to_str()) {
                Some("sysml") => "sysml",
                Some("kerml") => "kerml",
                _ => {
                    let reason = match path.metadata() {
                        Err(e) => crate::input::unreadable(&path, &e),
                        Ok(_) => "expected a .sysml or .kerml file".to_owned(),
                    };
                    gaps.push((sources.len(), error(&path, "read", reason)));
                    continue;
                }
            };
            sources.push(Source { path, role, entry });
        }
    }
}

fn syntax(path: &Path, d: &Diagnostic) -> Finding {
    let code = match d.kind {
        DiagnosticKind::Encoding => "encoding",
        DiagnosticKind::Lexical(_) => "lexical",
        DiagnosticKind::Syntax => "syntax",
    };
    // Display includes the position. Each renderer supplies that separately.
    let text = d.to_string();
    let message = text
        .strip_prefix(&format!("line {}, column {}: ", d.line, d.column))
        .unwrap_or(&text);
    let help = d.remedy.as_deref();
    let message = help
        .and_then(|hint| message.strip_suffix(&format!(", {hint}")))
        .unwrap_or(message);
    Finding {
        line: Some(d.line),
        column: Some(d.column),
        start_byte: Some(d.start),
        end_byte: Some(d.end),
        expected: (!d.expected.is_empty()).then(|| d.expected.join(", ")),
        found: d.found.map(String::from),
        help: help.map(String::from),
        ..error(path, code, message.to_owned())
    }
}

fn collect(
    input: &PreparedSource,
    findings: &mut Vec<Finding>,
    snippets: Option<&mut Sources>,
    data: Option<&mut Vec<u8>>,
) {
    let path = &input.record().source.path;
    let first = findings.len();
    match &input.record().outcome {
        Err(SourceError::Unreadable(reason)) => {
            findings.push(error(path, "read", crate::input::unreadable(path, reason)));
            return;
        }
        Err(SourceError::Rejected(reason)) => {
            if let Some(failure) = input.parse_failure() {
                findings.extend(failure.diagnostics.iter().map(|d| syntax(path, d)));
                if failure.truncated {
                    findings.push(error(path, "syntax", "further diagnostics omitted".into()));
                }
            }
            if findings.len() == first {
                findings.push(Finding {
                    start_byte: Some(reason.1),
                    end_byte: Some(reason.1),
                    ..error(path, "syntax", reason.0.into())
                });
            }
        }
        Ok(build) => {
            for issue in &build.issues {
                let message = format!("{} ({})", issue.reason, issue.rule);
                let mut finding = error(path, "construction", message);
                if issue.span != SourceSpan::ABSENT {
                    finding.start_byte = Some(issue.span.start as usize);
                    finding.end_byte = Some(issue.span.end as usize);
                }
                findings.push(finding);
            }
            if build.issues.is_empty() && !build.is_finished() {
                findings.push(error(
                    path,
                    "construction",
                    "incomplete construction".into(),
                ));
            }
        }
    }

    let rows = &mut findings[first..];
    let starts: Vec<_> = rows
        .iter()
        .filter(|d| d.line.is_none())
        .filter_map(|d| d.start_byte)
        .collect();
    if starts.is_empty() && (snippets.is_none() || rows.is_empty()) {
        return;
    }
    let bytes = match data {
        Some(bytes) => std::mem::take(bytes),
        None => {
            let Ok(bytes) = read_source(path) else { return };
            bytes
        }
    };
    let places = positions(&bytes, &starts);
    let missing = rows
        .iter_mut()
        .filter(|d| d.line.is_none() && d.start_byte.is_some());
    for (row, pos) in missing.zip(places) {
        row.line = Some(pos.line);
        row.column = Some(pos.column);
    }
    if let Some(snippets) = snippets {
        if let Ok(text) = String::from_utf8(bytes) {
            snippets.insert(display_path(path).into_owned(), text);
        }
    }
}
