//! Present the same findings to a terminal, a text consumer or a JSON reader.
use super::{Finding, Sources};
use annotate_snippets::{
    renderer::DecorStyle, Annotation, AnnotationKind, Group, Level, Origin, Renderer, Snippet,
};
use serde_json::{json, Value};
use std::io::{self, IsTerminal, Write};
use std::ops::Range;

pub(super) fn emit(format: &str, findings: &[Finding], sources: &Sources) -> Result<(), String> {
    let result = if format == "json" {
        write_json(io::stdout().lock(), findings)
    } else {
        let stderr = io::stderr();
        let color = stderr.is_terminal() && std::env::var_os("NO_COLOR").is_none();
        let renderer = if color {
            Renderer::styled()
        } else {
            Renderer::plain()
        }
        .decor_style(DecorStyle::Unicode);
        let mut out = stderr.lock();
        findings.iter().enumerate().try_for_each(|(i, f)| {
            if format == "pretty" {
                if i > 0 {
                    writeln!(out)?;
                }
                writeln!(out, "{}", pretty(&renderer, f, sources))
            } else {
                compact(&mut out, f, sources)
            }
        })
    };
    result.map_err(|error| error.to_string())
}

// Stream one diagnostic at a time even for a rejected batch.
fn write_json(mut out: impl Write, findings: &[Finding]) -> io::Result<()> {
    out.write_all(br#"{"diagnostics":["#)?;
    for (i, f) in findings.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        let related: Vec<_> = f
            .related
            .iter()
            .map(|r| {
                json!({
                    "file": r.file, "line": r.line, "column": r.column,
                    "start_byte": r.start_byte, "end_byte": r.end_byte, "message": r.message,
                })
            })
            .collect();
        let mut record = json!({
            "file": f.file, "severity": f.severity, "code": f.code, "message": f.message,
            "line": f.line, "column": f.column, "start_byte": f.start_byte, "end_byte": f.end_byte,
            "related": related, "help": f.help, "blocked": f.blocked, "element": f.element,
            "expected": f.expected, "found": f.found,
        });
        if let Value::Object(fields) = &mut record {
            fields.retain(|_, v| !v.is_null());
        }
        serde_json::to_writer(&mut out, &record)?;
    }
    writeln!(out, "]}}")
}

// Keep one scalar per source character so columns survive sanitization.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => '�',
            c if c.is_control() && c != '\t' => '�',
            c => c,
        })
        .collect()
}

const WINDOW: usize = 240;

struct Excerpt {
    text: String,
    span: Range<usize>,
    line: usize,
    clipped_left: bool,
}

// Bound both the search and the displayed text for a long line with many errors.
// Split at the original byte offsets before replacing any unsafe characters.
fn excerpt(source: &str, start: usize, end: usize, line: usize, context: bool) -> Option<Excerpt> {
    let before = source.get(..start)?;
    let after = source.get(start..)?;
    let left = before.ceil_char_boundary(start.saturating_sub(WINDOW));
    let before = &before[left..];
    let (previous, prefix) = before.split_at(before.rfind(['\r', '\n']).map_or(0, |pos| pos + 1));
    let clipped_left = left != 0 && previous.is_empty();
    let mut text = String::new();
    let mut first_line = line;
    if context && line > 1 {
        // A CRLF pair is one break, as in the parser's position map.
        let previous = previous
            .strip_suffix("\r\n")
            .or_else(|| previous.strip_suffix(['\r', '\n']))
            .unwrap_or_default();
        let previous = previous
            .rsplit_once(['\r', '\n'])
            .map(|(_, p)| p)
            .or_else(|| (left == 0).then_some(previous));
        if let Some(p) = previous.filter(|p| !p.trim().is_empty()) {
            text.push_str(&clean(p.trim_start_matches('\u{feff}')));
            text.push('\n');
            first_line -= 1;
        }
    }
    if clipped_left {
        text.push('…');
    }
    let prefix = if line == 1 {
        prefix.strip_prefix('\u{feff}').unwrap_or(prefix)
    } else {
        prefix
    };
    text.push_str(&clean(prefix));
    let from = text.len();
    let right = after.floor_char_boundary(WINDOW);
    let tail = after[..right].split(['\r', '\n']).next()?;
    let width = tail.floor_char_boundary(end.saturating_sub(start));
    text.push_str(&clean(&tail[..width]));
    let to = text.len();
    text.push_str(&clean(&tail[width..]));
    if tail.len() == right && right < after.len() && !after[right..].starts_with(['\r', '\n']) {
        text.push('…');
    }
    // A final empty line needs a cell for a zero-width EOF diagnostic.
    if text.len() == from {
        text.push(' ');
    }
    Some(Excerpt {
        text,
        span: from..to,
        line: first_line,
        clipped_left,
    })
}

fn hidden(count: usize) -> String {
    let noun = if count == 1 { "finding" } else { "findings" };
    format!("{count} related {noun} hidden")
}

fn compact(out: &mut impl Write, f: &Finding, sources: &Sources) -> io::Result<()> {
    write!(out, "{}", clean(&f.file))?;
    if let (Some(line), Some(column)) = (f.line, f.column) {
        write!(out, ":{line}:{column}")?;
    }
    writeln!(
        out,
        ": {}[{}]: {}",
        f.severity,
        clean(&f.code),
        clean(&f.message)
    )?;
    if let (Some(source), Some(start), Some(line)) = (sources.get(&f.file), f.start_byte, f.line) {
        if let Some(view) = excerpt(source, start, start, line, false) {
            if !view.text.trim().is_empty() {
                writeln!(out, "  {}", view.text.trim())?;
            }
        }
    }
    for r in &f.related {
        writeln!(
            out,
            "  related: {}:{}:{}: {}",
            clean(&r.file),
            r.line,
            r.column,
            clean(&r.message)
        )?;
    }
    if let Some(help) = &f.help {
        writeln!(out, "  help: {}", clean(help))?;
    }
    if f.blocked != 0 {
        writeln!(out, "  {} (--all)", hidden(f.blocked))?;
    }
    Ok(())
}

// Share the source frame for two nearby declarations. Keep separate origins
// when clipping or sanitization would change the offsets within this slice.
fn paired<'a>(f: &Finding, sources: &'a Sources) -> Option<Snippet<'a, Annotation<'a>>> {
    let [r] = f.related.as_slice() else {
        return None;
    };
    let line = f.line?;
    if f.file != r.file || line.abs_diff(r.line) > 4 {
        return None;
    }
    let source = sources.get(&f.file)?;
    let first = f.start_byte?.min(r.start_byte);
    let last = f.end_byte?.max(r.end_byte);
    if last.checked_sub(first)? > 2 * WINDOW {
        return None;
    }
    let before = source.get(..first)?;
    let after = source.get(last..)?;
    let left = before.ceil_char_boundary(first.saturating_sub(WINDOW));
    let start = match before[left..].rfind(['\r', '\n']) {
        Some(i) => left + i + 1,
        None if left == 0 && source.starts_with('\u{feff}') => '\u{feff}'.len_utf8(),
        None if left == 0 => 0,
        _ => return None,
    };
    let right = after.floor_char_boundary(WINDOW);
    let end = last + after[..right].find(['\r', '\n']).unwrap_or(right);
    let text = source.get(start..end)?;
    if text.lines().any(|s| clean(s) != s) || text.ends_with('\r') {
        return None;
    }
    let span = |from: usize, to: usize| {
        let range = from.checked_sub(start)?..to.checked_sub(start)?;
        if text.get(range.clone())?.is_empty() {
            return None;
        }
        Some(range)
    };
    let primary = span(f.start_byte?, f.end_byte?)?;
    let secondary = span(r.start_byte, r.end_byte)?;
    Some(
        Snippet::source(text)
            .path(clean(&f.file))
            .line_start(line.min(r.line))
            .annotation(AnnotationKind::Primary.span(primary))
            .annotation(
                AnnotationKind::Context
                    .span(secondary)
                    .label(clean(&r.message)),
            ),
    )
}

fn pretty(renderer: &Renderer, f: &Finding, sources: &Sources) -> String {
    let level = match f.severity {
        "warning" => Level::WARNING,
        "error" => Level::ERROR,
        other => Level::INFO.with_name(other),
    };
    let mut group = Group::with_title(level.primary_title(clean(&f.message)).id(clean(&f.code)));
    if let Some(snippet) = paired(f, sources) {
        group = group.element(snippet);
    } else {
        group = separate(group, f, sources);
    }
    if let Some(help) = &f.help {
        group = group.element(Level::HELP.message(clean(help)));
    }
    if f.blocked != 0 {
        group = group.element(Level::NOTE.message(format!(
            "{}. Use --all to show every finding.",
            hidden(f.blocked)
        )));
    }
    renderer.render(&[group])
}

fn separate<'a>(mut group: Group<'a>, f: &Finding, sources: &Sources) -> Group<'a> {
    let primary = (&f.file, f.line, f.column, f.start_byte, f.end_byte, None);
    let related = f.related.iter().map(|r| {
        (
            &r.file,
            Some(r.line),
            Some(r.column),
            Some(r.start_byte),
            Some(r.end_byte),
            Some(&r.message),
        )
    });
    for (file, line, column, start, end, label) in std::iter::once(primary).chain(related) {
        let view = sources
            .get(file)
            .and_then(|s| excerpt(s, start?, end?, line?, true));
        if view.as_ref().is_none_or(|v| v.clipped_left) {
            let mut origin = Origin::path(clean(file));
            if let (Some(l), Some(c)) = (line, column) {
                origin = origin.line(l).char_column(c);
            }
            group = group.element(origin);
        }
        if let Some(view) = view {
            let mut snippet = Snippet::source(view.text).line_start(view.line).fold(false);
            if !view.clipped_left {
                snippet = snippet.path(clean(file));
            }
            let annotation = match label {
                Some(msg) => AnnotationKind::Context.span(view.span).label(clean(msg)),
                None => AnnotationKind::Primary.span(view.span),
            };
            group = group.element(snippet.annotation(annotation));
        } else if let Some(msg) = label {
            group = group.element(Level::NOTE.message(clean(msg)));
        }
    }
    group
}
