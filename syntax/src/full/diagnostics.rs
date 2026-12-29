//! Construct findings and try bounded local repairs only after strict recognition fails.
use super::{
    allowance,
    bodies::nesting,
    prepare, recognize,
    remedies::{closing_quote, remedy},
    Error, SyntaxTree, Token,
};
use crate::{positions, LexicalDiagnostic, LexicalIssue};
use std::borrow::Cow;

mod hand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticKind {
    Encoding,
    Lexical(LexicalIssue),
    Syntax,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    /// Half-open offsets into the original bytes. EOF has zero width.
    pub start: usize,
    pub end: usize,
    /// Position of the first byte, see [crate::Position].
    pub line: usize,
    pub column: usize,
    /// Grammar labels for the encountered token and possible continuations.
    /// These are local predictions. A replacement can still fail later.
    pub found: Option<&'static str>,
    pub expected: Vec<&'static str>,
    /// The declaration before it has no end yet, and the next one or the end
    /// of the body around it is here.
    pub lacks_end: bool,
    /// What to write instead, if the tokens show what was meant.
    pub remedy: Option<Cow<'static, str>>,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "line {}, column {}: ", self.line, self.column)?;
        match self.kind {
            DiagnosticKind::Encoding => out.write_str("invalid UTF-8"),
            DiagnosticKind::Lexical(issue) => {
                out.write_str(match issue {
                    LexicalIssue::InvalidToken => "invalid token",
                    LexicalIssue::EmptyName => "empty quoted name",
                    LexicalIssue::ControlInQuote => "control character in quoted text",
                })?;
                match &self.remedy {
                    Some(remedy) => write!(out, ", {remedy}"),
                    None => Ok(()),
                }
            }
            DiagnosticKind::Syntax => {
                match self.found {
                    Some("EOF") | None => out.write_str("unexpected end of input")?,
                    Some(label) => write!(out, "unexpected {}", spoken(label))?,
                }
                let expects = |label| self.expected.contains(&label);
                // A long prediction set is more useful as structured data.
                if let Some(remedy) = &self.remedy {
                    // The CLI separates the remedy into a help field. Keep a
                    // missing name visible to readers of the message alone.
                    if matches!(self.found, Some(";" | "}" | ")" | "]" | "EOF") | None)
                        && expects("NAME")
                        && self
                            .expected
                            .iter()
                            .all(|l| matches!(*l, "NAME" | "$" | "~" | "new" | "typed" | "all"))
                    {
                        out.write_str(", expected a name")?;
                    }
                    write!(out, ", {remedy}")?;
                } else if self.found.is_none_or(|l| l == "EOF") && expects("}") {
                    out.write_str(", a closing } is missing")?;
                } else if self.lacks_end {
                    out.write_str(", the declaration before it needs a ; or a body in { }")?;
                } else if self.found == Some("STRING_VALUE") && expects("NAME") {
                    out.write_str(", a quoted name has single quotes: 'my name'")?;
                } else if (1..=8).contains(&self.expected.len()) {
                    let mut expected: Vec<_> = self.expected.iter().map(|l| spoken(l)).collect();
                    expected.dedup();
                    write!(out, ", expected {}", expected.join(", "))?;
                } else if self.found == Some("import") && self.expected.contains(&"private") {
                    out.write_str(", write private, protected or public before it")?;
                } else if let Some(word) = self.found.filter(|w| self.reserved_name(w)) {
                    write!(out, ", a reserved word (as a name: '{word}')")?;
                }
                Ok(())
            }
        }
    }
}

/// A label of the grammar in the words of a message.
fn spoken(label: &str) -> &str {
    match label {
        "NAME" => "name",
        "DECIMAL_VALUE" | "EXPONENTIAL_VALUE" => "number",
        "STRING_VALUE" => "text in double quotes",
        "REGULAR_COMMENT" => "comment",
        "EOF" => "end of input",
        _ => label,
    }
}

impl Diagnostic {
    fn new(kind: DiagnosticKind, start: usize, end: usize) -> Self {
        Self {
            kind,
            start,
            end,
            line: 1,
            column: 1,
            found: None,
            expected: Vec::new(),
            lacks_end: false,
            remedy: None,
        }
    }

    /// A reserved word stands where a name could.
    fn reserved_name(&self, found: &str) -> bool {
        self.expected.contains(&"NAME") && found.bytes().all(|b| b.is_ascii_lowercase())
    }

    /// A member can end or open its body here. An expression can start with
    /// a brace too, but not end there.
    pub(super) fn expects_body(&self) -> bool {
        self.expected.contains(&"{") && self.expected.contains(&";")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseFailure {
    /// Same category and byte as `parse_full`. A syntax diagnostic with a
    /// remedy can point at an earlier token, the one that is to change.
    pub error: Error,
    /// Source errors in byte order. Invalid requests and resource limits
    /// alone yield an empty list.
    pub diagnostics: Vec<Diagnostic>,
    /// A bound ended the search, so the source may have further errors.
    pub truncated: bool,
}

impl ParseFailure {
    /// Category and byte offset for the first reported source diagnostic.
    /// This can precede `error` when a remedy points at an earlier token or
    /// a syntax error comes before a lexical one. With no source diagnostics,
    /// return `error`.
    pub fn primary_error(&self) -> Error {
        let Some(first) = self.diagnostics.first() else {
            return Error(self.error.0, self.error.1);
        };
        let category = match first.kind {
            DiagnosticKind::Encoding => "encoding",
            DiagnosticKind::Lexical(_) => "unsupported token",
            DiagnosticKind::Syntax => "syntax",
        };
        Error(category, first.start)
    }

    fn finish(
        error: Error,
        bytes: &[u8],
        mut diagnostics: Vec<Diagnostic>,
        truncated: bool,
    ) -> Self {
        diagnostics.sort_by_key(|d| d.start);
        let starts: Vec<_> = diagnostics.iter().map(|d| d.start).collect();
        for (d, place) in diagnostics.iter_mut().zip(positions(bytes, &starts)) {
            d.line = place.line;
            d.column = place.column;
            let word = |l: &str| l.bytes().all(|b| b.is_ascii_lowercase());
            let next = |l| l == "}" || word(l) && starts_line(&bytes[..d.start]);
            d.lacks_end &= d.expects_body() && d.found.is_some_and(next);
        }
        Self {
            error,
            diagnostics,
            truncated,
        }
    }
}

#[derive(Default)]
pub(super) struct Expectations {
    pub(super) expected: Option<super::hand::Expected>,
}

enum Repair {
    Insert(Vec<u8>),
    ReplacePunctuation(u8),
    Skip(Vec<std::ops::Range<usize>>),
    CloseComment,
}

// Complete a member from the grammar's predictions. At a declaration
// boundary, close nested expressions from the inside out. Only scanned
// punctuation counts, so strings, quoted names and notes keep their meaning.
fn complete(d: &Diagnostic, tokens: &[Token<'_>]) -> Option<Repair> {
    let found = d.found?;
    let expects = |label| d.expected.contains(&label);
    let at = tokens.partition_point(|t| t.byte < d.start);
    if expects("REGULAR_COMMENT") {
        let previous = at.checked_sub(1).map(|i| tokens[i].text);
        if matches!(previous, Some("doc" | "comment")) {
            // An unclosed block is scanned as two operators. Close it
            // immediately so no subsequent source is swallowed as prose.
            if found == "/"
                && tokens
                    .get(at + 1)
                    .is_some_and(|t| t.text == "*" && t.byte == d.end)
            {
                return Some(Repair::CloseComment);
            }
            if found == "}" {
                return Some(Repair::Insert(b" /**/ ".to_vec()));
            }
        }
    }
    let mut insert = Vec::new();
    if matches!(found, ";" | "{" | "," | ")" | "]" | "=") {
        if expects("DECIMAL_VALUE") {
            insert.extend_from_slice(b" 0 ");
        } else if expects("NAME") && !expects(";") {
            insert.extend_from_slice(b" 'missing' ");
        }
    }
    if found == ";" || (insert.is_empty() && matches!(found, ")" | "]")) {
        let mut stack = Vec::new();
        for token in tokens.iter().take_while(|t| t.byte < d.start) {
            match token.text {
                "(" => stack.push(")"),
                "[" => stack.push("]"),
                "{" => stack.push("}"),
                ")" | "]" | "}" if stack.last() == Some(&token.text) => {
                    stack.pop();
                }
                _ => {}
            }
        }
        while let Some(close) = stack.pop() {
            if close == "}" || (insert.is_empty() && !expects(close)) {
                break;
            }
            if found != ";" {
                return Some(Repair::ReplacePunctuation(close.as_bytes()[0]));
            }
            insert.extend_from_slice(close.as_bytes());
        }
    }
    if insert.is_empty() && expects(";") {
        insert.push(b';');
    }
    (!insert.is_empty()).then_some(Repair::Insert(insert))
}

// Drop the unexpected token. Removing one side of a pair of braces moves later
// members to another body, so do that only to a brace without a partner.
fn drop_token(d: &Diagnostic, tokens: &[Token<'_>]) -> Option<Repair> {
    let token = tokens.get(tokens.partition_point(|t| t.byte < d.start))?;
    let braces = excess_closers(tokens);
    let paired = (token.text == "}" && braces <= 0) || (token.text == "{" && braces >= 0);
    let span = token.byte..token.byte + token.text.len();
    (!paired).then(|| Repair::Skip(vec![span]))
}

pub(super) fn excess_closers(tokens: &[Token<'_>]) -> isize {
    let count = |text| tokens.iter().filter(|t| t.text == text).count() as isize;
    count("}") - count("{")
}

// Drop the whole member around a finding when nothing smaller helps. It runs
// from the previous boundary to its own terminator or body, or up to the end
// of the enclosing body. An unmatched closer leaves its extent unknown.
fn skip_member(tokens: &[Token<'_>], byte: usize) -> Option<Repair> {
    let at = tokens.partition_point(|t| t.byte < byte);
    let mut nested = 0;
    let boundary = tokens[..at].iter().rposition(|t| {
        match t.text {
            ")" | "]" => nested += 1,
            "(" | "[" if nested > 0 => nested -= 1,
            _ => {}
        }
        nested == 0 && matches!(t.text, ";" | "{" | "}")
    });
    let first = boundary.map_or(0, |i| i + 1);
    let mut open = Vec::new();
    let mut end = tokens.len();
    for (i, token) in tokens.iter().enumerate().skip(first) {
        match token.text {
            "(" => open.push(")"),
            "[" => open.push("]"),
            "{" => open.push("}"),
            "}" if open.is_empty() && i >= at => {
                end = i;
                break;
            }
            ")" | "]" | "}" if open.pop() != Some(token.text) => return None,
            _ => {}
        }
        if open.is_empty() && i >= at && matches!(token.text, ";" | "}") {
            end = i + 1;
            break;
        }
    }
    if !open.is_empty() || end <= at {
        return None;
    }
    let spans = tokens[first..end].iter();
    Some(Repair::Skip(
        spans.map(|t| t.byte..t.byte + t.text.len()).collect(),
    ))
}

// A copy of the source with the findings so far repaired. Trials progress
// from left to right, so a single byte delta maps spans back.
#[derive(Clone)]
struct Trial {
    bytes: Vec<u8>,
    lexical: Vec<LexicalDiagnostic>,
    offset: usize,
}

impl Trial {
    /// Apply one repair of a finding at `d`. Return the original position
    /// from which a later finding needs at least one token of progress.
    fn apply(&mut self, repair: &Repair, d: &Diagnostic) -> Option<usize> {
        let at = d.start + self.offset;
        // After inserting a terminator or completing a member before
        // a closing brace, the original token itself counts as progress.
        let resume = match repair {
            Repair::Insert(bytes) if matches!(&bytes[..], b";" | b"{") || d.found == Some("}") => {
                d.start
            }
            Repair::Skip(spans) => spans.last()?.end - self.offset,
            _ => d.end,
        };
        let before = self.bytes.len();
        match repair {
            Repair::Insert(bytes) => {
                self.bytes.splice(at..at, bytes.iter().copied());
            }
            Repair::Skip(spans) => {
                for span in spans {
                    // A skipped string can itself contain a reported control.
                    self.lexical.retain(|issue| !span.contains(&issue.start));
                    self.bytes[span.clone()].fill(b' ');
                }
            }
            Repair::ReplacePunctuation(byte) => self.bytes[at] = *byte,
            Repair::CloseComment => {
                self.bytes.splice(at + 2..at + 2, *b"*/");
            }
        }
        // The scanner already omits bad literals and retains malformed
        // quoted tokens. Permit only the original lexical findings, shifted
        // with their source bytes. Never edit a quoted name to sanitize it.
        let added = self.bytes.len() - before;
        self.offset += added;
        for issue in &mut self.lexical {
            if issue.start >= at {
                issue.start += added;
                issue.end += added;
            }
        }
        Some(resume)
    }
}

/// Findings after the first are sought up to these bounds, since each repair
/// needs another scan of the source and recognition up to the next finding.
/// The work counts bytes scanned and recognition steps over all repairs.
const MAX_FINDINGS: usize = 20;
const MAX_REPAIR_WORK: u32 = 120_000_000;

/// What recognition of a repaired copy came to.
enum Outcome<'a> {
    Accepted,
    /// The next finding and the tokens of the copy around it.
    Failed(Diagnostic, Vec<Token<'a>>),
    /// No token after the repair was recognized, or a limit was reached.
    Stuck,
}

impl Trial {
    /// Recognize the repaired copy. `resume` is what `apply` returned.
    fn recognize(&self, entry: &str, resume: usize, work: &mut u32) -> Outcome<'_> {
        *work = work.saturating_sub(self.bytes.len() as u32);
        let Ok((sysml, input)) = prepare(entry, &self.bytes, self.lexical.len() + 1) else {
            return Outcome::Stuck;
        };
        if input.diagnostics != self.lexical || input.tokens.len() > super::MAX_TOKENS {
            return Outcome::Stuck;
        }
        let mut trace = Expectations::default();
        let len = self.bytes.len();
        let mut budget = allowance(&input.tokens).min(*work);
        *work -= budget;
        // Every recovery trial draws from the shared work budget.
        let result = recognize(sysml, &input.tokens, len, Some(&mut trace), &mut budget);
        *work += budget;
        match result {
            Ok(_) => Outcome::Accepted,
            Err(Error("syntax", byte)) => {
                let next = trace.describe(sysml, &input.tokens, byte, len);
                let after = resume + self.offset..next.start;
                if input.tokens.iter().any(|t| after.contains(&t.byte)) {
                    Outcome::Failed(next, input.tokens)
                } else {
                    Outcome::Stuck
                }
            }
            Err(_) => Outcome::Stuck,
        }
    }
}

// Find mistakes after the first one. Alternate input exists only during a
// private check. Each finding is repaired in the way that lets recognition
// get farthest, and a member that no small repair completes is dropped, so a
// mistake is reported once and not again for the text it leaves behind.
// The flag tells whether a bound ended the search.
fn additional(
    entry: &str,
    bytes: &[u8],
    first: &Diagnostic,
    original: &[Token<'_>],
    lexical: &[LexicalDiagnostic],
) -> (Vec<Diagnostic>, bool) {
    let mut later: Vec<Diagnostic> = Vec::new();
    let mut trial = Trial {
        bytes: bytes.to_vec(),
        lexical: lexical.to_vec(),
        offset: 0,
    };
    let unclosed = excess_closers(original) < 0;
    let mut work = MAX_REPAIR_WORK;
    let mut repairs = candidates(first, original);
    loop {
        let d = later.last().unwrap_or(first);
        if d.start == bytes.len() {
            return (later, false);
        }
        let mut best: Option<(usize, Diagnostic, Trial, Repairs)> = None;
        for (i, repair) in repairs.iter().enumerate() {
            // Dropping the member also hides its body.
            if i + 1 == repairs.len() && best.is_some() {
                break;
            }
            let Some(repair) = repair else { continue };
            let mut next_trial = trial.clone();
            let Some(resume) = next_trial.apply(repair, d) else {
                continue;
            };
            let (mut next, tokens) = match next_trial.recognize(entry, resume, &mut work) {
                Outcome::Accepted => return (later, false),
                Outcome::Failed(next, tokens) => (next, tokens),
                Outcome::Stuck => continue,
            };
            let following = candidates(&next, &tokens);
            next.start -= next_trial.offset;
            next.end -= next_trial.offset;
            // Failing again within the same declaration proves nothing. A
            // terminator missing at the end of a line ended the declaration.
            let ended = matches!(repair, Repair::Insert(text) if text.ends_with(b";"))
                && starts_line(&bytes[..d.start]);
            let separate = i + 1 == repairs.len()
                || ended
                || original
                    .iter()
                    .skip_while(|t| t.byte < d.start)
                    .take_while(|t| t.byte < next.start)
                    .any(|t| matches!(t.text, ";" | "{" | "}"));
            if separate && best.as_ref().is_none_or(|b| b.0 < next.start) {
                best = Some((next.start, next, next_trial, following));
            }
        }
        let Some((_, next, next_trial, following)) = best else {
            return (later, work == 0);
        };
        // Bodies left open by a repair are not left open by the source.
        if next.start == bytes.len() && !unclosed && !next.expected.contains(&";") {
            return (later, false);
        }
        if later.len() + 1 == MAX_FINDINGS || work == 0 {
            return (later, true);
        }
        later.push(next);
        trial = next_trial;
        repairs = following;
    }
}

// A body without its opening brace leaves a closing one over at the end.
// That is one mistake, reported where the brace could have been.
fn drop_explained(diagnostics: &mut Vec<Diagnostic>) {
    let mut missing = 0;
    diagnostics.retain(|d| {
        let stray = d.found == Some("}") && d.expected.contains(&"EOF");
        if stray && missing > 0 {
            missing -= 1;
            return false;
        }
        missing += usize::from(d.expects_body());
        true
    });
}

pub(super) fn starts_line(before: &[u8]) -> bool {
    let mut gap = before.iter().rev();
    gap.find(|b| !matches!(b, b' ' | b'\t'))
        .is_some_and(|b| matches!(b, b'\n' | b'\r'))
}

type Repairs = [Option<Repair>; 4];

/// Repairs from the least to the most intrusive.
fn candidates(d: &Diagnostic, tokens: &[Token<'_>]) -> Repairs {
    let opens = d.expects_body() && excess_closers(tokens) > 0;
    [
        complete(d, tokens),
        opens.then(|| Repair::Insert(b"{".to_vec())),
        drop_token(d, tokens),
        skip_member(tokens, d.start),
    ]
}

/// Strict recognition with bounded reporting. No syntax tree is returned
/// for an input that needed recovery.
pub fn parse_detailed<'a>(entry: &str, bytes: &'a [u8]) -> Result<SyntaxTree<'a>, ParseFailure> {
    const MAX_LEXICAL: usize = 64;
    let (sysml, input) = prepare(entry, bytes, MAX_LEXICAL + 1).map_err(|error| {
        let mut diagnostics = Vec::new();
        if error.0 == "encoding" {
            diagnostics.push(Diagnostic::new(
                DiagnosticKind::Encoding,
                error.1,
                error.1 + 1,
            ));
        }
        ParseFailure::finish(error, bytes, diagnostics, false)
    })?;
    let tokens = input.tokens;
    let mut truncated = input.diagnostics.len() > MAX_LEXICAL;
    let mut diagnostics: Vec<_> = input
        .diagnostics
        .iter()
        .take(MAX_LEXICAL)
        .map(|d| Diagnostic {
            remedy: closing_quote(d, bytes),
            ..Diagnostic::new(DiagnosticKind::Lexical(d.issue), d.start, d.end)
        })
        .collect();
    let lexical = diagnostics
        .first()
        .map(|d| Error("unsupported token", d.start));
    if truncated {
        return Err(ParseFailure::finish(
            lexical.unwrap(),
            bytes,
            diagnostics,
            true,
        ));
    }
    let mut trace = Expectations::default();
    let mut work = allowance(&tokens);
    let error = match recognize(sysml, &tokens, bytes.len(), Some(&mut trace), &mut work) {
        Ok(nodes) => match lexical {
            None => return Ok(SyntaxTree { tokens, nodes }),
            Some(error) => error,
        },
        Err(error) => {
            if error.0 == "syntax" {
                let first = trace.describe(sysml, &tokens, error.1, bytes.len());
                let (later, more) = additional(entry, bytes, &first, &tokens, &input.diagnostics);
                truncated = more;
                diagnostics.push(first);
                diagnostics.extend(later);
                drop_explained(&mut diagnostics);
                let keywords = crate::words::keywords(sysml);
                let nesting = nesting(&tokens, bytes);
                for d in diagnostics.iter_mut() {
                    remedy(d, &tokens, &keywords, nesting.as_ref(), bytes);
                }
                // An open comment explains all that fails behind it.
                diagnostics.dedup_by(|b, a| b.start == a.start && b.remedy == a.remedy);
            }
            lexical.unwrap_or(error)
        }
    };
    Err(ParseFailure::finish(error, bytes, diagnostics, truncated))
}
