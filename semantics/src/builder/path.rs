//! Paths retained by the grammar consist of an optional global prefix and
//! one or more names. Feature chaining uses a separate reference per link.
use super::{tree::unquote, Reference, SourceSpan};
use crate::{Error, Result};
use sysml_syntax::{tokenize, MAX_SOURCE_BYTES};

#[derive(Debug, Eq, PartialEq)]
pub struct QualifiedPath {
    /// An unquoted leading dollar sign followed by a namespace separator.
    pub global: bool,
    /// Decoded names, in order, without the global marker.
    pub parts: Vec<String>,
    /// Original half-open byte ranges, including quotes and escapes.
    pub spans: Vec<SourceSpan>,
}

impl Reference {
    /// Read a path without changing its spelling for diagnostics or export.
    pub fn path(&self) -> Result<QualifiedPath> {
        let start = self.path_start();
        let mut path = segments(&self.text).map_err(|error| match error {
            Error::Syntax(message, at) => Error::Syntax(message, start as usize + at),
            other => other,
        })?;
        for span in &mut path.spans {
            if self.span == SourceSpan::ABSENT {
                *span = SourceSpan::ABSENT;
            } else {
                span.start = span.start.checked_add(start).ok_or(Error::Limit)?;
                span.end = span.end.checked_add(start).ok_or(Error::Limit)?;
            }
        }
        Ok(path)
    }

    fn path_start(&self) -> u32 {
        if self.span == SourceSpan::ABSENT {
            0
        } else {
            self.span.start
        }
    }

    /// Whether the span of every name in the text is sure to have an offset.
    /// If so, path() can only fail for a reason that lies in the text. False
    /// if only white space or a note after the last name exceeds the limit.
    pub(crate) fn offsets_fit(&self) -> bool {
        u32::try_from(self.text.len())
            .is_ok_and(|length| self.path_start().checked_add(length).is_some())
    }
}

/// Both grammars tokenize names and namespace punctuation alike. A retained
/// name can also be an unreserved keyword in its source language. Production
/// selection has already decided whether the word is legal in that context.
pub(crate) fn segments(text: &str) -> Result<QualifiedPath> {
    if text.len() > MAX_SOURCE_BYTES {
        return Err(Error::Limit);
    }
    let tokens = tokenize("kerml", text.as_bytes()).map_err(|e| Error::Syntax(e.0, e.1))?;
    let global = tokens.first().is_some_and(|t| t.kind == "DOLLAR");
    let mut name = !global;
    let mut parts = Vec::with_capacity(tokens.len().div_ceil(2));
    let mut spans = Vec::with_capacity(parts.capacity());
    for token in tokens.into_iter().skip(usize::from(global)) {
        if name {
            if token.kind != "NAME"
                && !token
                    .text
                    .starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
            {
                return Err(Error::Syntax("expected name", token.byte));
            }
            parts.push(unquote(token.text));
            spans.push(SourceSpan {
                start: token.byte as u32,
                end: (token.byte + token.text.len()) as u32,
            });
        } else if token.kind != "COLON_COLON" {
            return Err(Error::Syntax("expected namespace separator", token.byte));
        }
        name = !name;
    }
    if name || parts.is_empty() {
        return Err(Error::Syntax("expected name", text.len()));
    }
    Ok(QualifiedPath {
        global,
        parts,
        spans,
    })
}
