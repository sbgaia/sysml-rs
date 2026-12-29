//! Locate primary spans and their related declarations in a single pass per file.
use super::{Batch, Finding, Handle, Related, SourceSpan, Sources};
use crate::display_path;
use std::collections::BTreeMap;
use sysml_engine::sources::read_source;
use sysml_syntax::{positions, tokenize, Token};

pub(super) struct Row {
    pub file: usize,
    pub span: Option<SourceSpan>,
    pub declaration: Option<Handle>,
    pub related: Option<(Handle, String)>,
    pub finding: Finding,
}

// Restrict a declaration to its name when it is present in the header.
// An element's span can include the entire body, including nested declarations.
fn header(tokens: &[Token<'_>], span: SourceSpan, name: &str) -> Option<SourceSpan> {
    let first = tokens.partition_point(|t| t.byte < span.start as usize);
    let token = tokens[first..]
        .iter()
        .take(32)
        .take_while(|t| t.byte < span.end as usize && !matches!(t.text, "{" | ";" | ":" | "="))
        .find(|t| t.text.trim_matches('\'') == name)?;
    let end = (token.byte + token.text.len()) as u32;
    (end <= span.end).then_some(SourceSpan {
        start: token.byte as u32,
        end,
    })
}

struct Mark {
    row: usize,
    span: SourceSpan,
    declaration: Option<Handle>,
    related: bool,
}

pub(super) fn locate(
    batch: &Batch,
    mut rows: Vec<Row>,
    mut sources: Option<&mut Sources>,
    buffers: &mut [Vec<u8>],
) -> Vec<Finding> {
    let mut files = BTreeMap::<_, Vec<Mark>>::new();
    for (row, item) in rows.iter_mut().enumerate() {
        item.finding.file = display_path(&batch.documents()[item.file].source.path).into_owned();
        if let Some(span) = item.span.filter(|s| *s != SourceSpan::ABSENT) {
            item.finding.start_byte = Some(span.start as usize);
            item.finding.end_byte = Some(span.end as usize);
            files.entry(item.file).or_default().push(Mark {
                row,
                span,
                declaration: item.declaration,
                related: false,
            });
        }
        if let Some((id, _)) = &item.related {
            if let (Ok((file, _)), Ok(Some(span))) = (batch.location(*id), batch.span(*id)) {
                files.entry(file).or_default().push(Mark {
                    row,
                    span,
                    declaration: Some(*id),
                    related: true,
                });
            }
        }
    }
    for (file, mut marks) in files {
        let source = &batch.documents()[file].source;
        let bytes = match buffers.get_mut(file) {
            Some(data) => std::mem::take(data),
            None => {
                let Ok(bytes) = read_source(&source.path) else {
                    continue;
                };
                bytes
            }
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        marks.retain(|m| {
            text.get(m.span.start as usize..m.span.end as usize)
                .is_some()
        });
        if marks.iter().any(|m| m.declaration.is_some()) {
            if let Ok(tokens) = tokenize(source.entry, text.as_bytes()) {
                for mark in &mut marks {
                    let name = mark
                        .declaration
                        .and_then(|id| batch.declared_name(id).ok().flatten());
                    if let Some(span) = name.and_then(|name| header(&tokens, mark.span, name)) {
                        mark.span = span;
                    }
                }
            }
        }
        let starts: Vec<_> = marks.iter().map(|m| m.span.start as usize).collect();
        for (mark, pos) in marks.into_iter().zip(positions(text.as_bytes(), &starts)) {
            let item = &mut rows[mark.row];
            let start_byte = mark.span.start as usize;
            let end_byte = mark.span.end as usize;
            if mark.related {
                if let Some((_, message)) = item.related.take() {
                    item.finding.related.push(Related {
                        file: display_path(&source.path).into_owned(),
                        line: pos.line,
                        column: pos.column,
                        start_byte,
                        end_byte,
                        message,
                    });
                }
            } else {
                item.finding.start_byte = Some(start_byte);
                item.finding.end_byte = Some(end_byte);
                item.finding.line = Some(pos.line);
                item.finding.column = Some(pos.column);
            }
        }
        if let Some(cache) = sources.as_deref_mut() {
            cache.insert(display_path(&source.path).into_owned(), text);
        }
    }
    rows.sort_by_key(|r| (r.file, r.finding.start_byte));
    rows.into_iter().map(|r| r.finding).collect()
}
