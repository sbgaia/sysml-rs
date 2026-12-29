//! Lex both languages against their keywords and ordered punctuation.
use super::{Error, Literals, Token};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexicalIssue {
    InvalidToken,
    EmptyName,
    ControlInQuote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexicalDiagnostic {
    pub issue: LexicalIssue,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug)]
pub struct Lexed<'a> {
    /// Significant tokens. EOF is implicit at the original byte length.
    pub tokens: Vec<Token<'a>>,
    pub diagnostics: Vec<LexicalDiagnostic>,
}

impl<'a> Lexed<'a> {
    pub(super) fn into_tokens(self) -> Result<Vec<Token<'a>>, Error> {
        if let Some(first) = self.diagnostics.first() {
            return Err(Error("unsupported token", first.start));
        }
        Ok(self.tokens)
    }
}

pub(super) fn lex<'a>(g: &Literals, text: &'a str) -> Result<Vec<Token<'a>>, Error> {
    scan(g, text).into_tokens()
}

pub(super) fn scan<'a>(g: &Literals, text: &'a str) -> Lexed<'a> {
    scan_until(g, text, usize::MAX, usize::MAX)
}

pub(super) fn scan_until<'a>(
    g: &Literals,
    text: &'a str,
    limit: usize,
    max_diagnostics: usize,
) -> Lexed<'a> {
    let mut at = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut output = Lexed {
        tokens: Vec::new(),
        diagnostics: Vec::new(),
    };
    let mut blocks = BlockSearch::default();
    while at < text.len()
        && output.tokens.len() < limit
        && output.diagnostics.len() < max_diagnostics
    {
        let rest = &text[at..];
        let first = rest.as_bytes()[0];
        let (width, kind) = match first {
            b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' => {
                at += 1;
                continue;
            }
            b'/' if rest.starts_with("//") => {
                // A closed note ends there, even if its line goes on.
                let block = rest.starts_with("//*").then(|| blocks.comment(rest));
                at += match block.flatten() {
                    Some(block) => block,
                    None => rest.find(['\r', '\n']).unwrap_or(rest.len()),
                };
                continue;
            }
            b'/' if rest.starts_with("/*") => {
                if let Some(block) = blocks.comment(rest) {
                    (block, "REGULAR_COMMENT")
                } else {
                    (1, "SLASH")
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let n = rest
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    .count();
                (n, (g.keyword)(&rest[..n]))
            }
            b'0'..=b'9' => number(rest.as_bytes()),
            b'"' | b'\'' => match quoted(rest, at, &mut output.diagnostics) {
                Ok(n) => (
                    n,
                    if first == b'"' {
                        "STRING_VALUE"
                    } else {
                        "NAME"
                    },
                ),
                Err(n) => {
                    output.diagnostics.push(invalid(at, n));
                    at += n;
                    continue;
                }
            },
            _ => match (g.punctuation)(first)
                .iter()
                .find(|p| rest.starts_with(p.0))
            {
                Some(&(punct, kind)) => (punct.len(), kind),
                None => {
                    let n = bad_literal_length(g, rest);
                    output.diagnostics.push(invalid(at, n));
                    at += n;
                    continue;
                }
            },
        };
        output.tokens.push(Token {
            text: &rest[..width],
            byte: at,
            kind,
        });
        at += width;
    }
    output
}

// After a failed search the remaining suffix cannot contain a closing
// delimiter. This keeps runs of unterminated multiline notes linear.
#[derive(Default)]
struct BlockSearch {
    exhausted: bool,
}

impl BlockSearch {
    /// The length of the note `//*` or comment `/*` that starts the text.
    fn comment(&mut self, rest: &str) -> Option<usize> {
        if self.exhausted {
            return None;
        }
        let offset = if rest.starts_with("//") { 3 } else { 2 };
        let end = rest[offset..].find("*/");
        self.exhausted = end.is_none();
        end.map(|i| offset + i + 2)
    }
}

fn number(bytes: &[u8]) -> (usize, &'static str) {
    let digits = |s: &[u8]| s.iter().take_while(|b| b.is_ascii_digit()).count();
    let n = digits(bytes);
    if matches!(bytes.get(n), Some(b'e' | b'E')) {
        let offset = n + 1 + usize::from(matches!(bytes.get(n + 1), Some(b'+' | b'-')));
        let exponent = digits(&bytes[offset..]);
        if exponent != 0 {
            return (offset + exponent, "EXPONENTIAL_VALUE");
        }
    }
    (n, "DECIMAL_VALUE")
}

// A closed but malformed quote remains available for syntactic recovery.
// A failed escape consumes the offending scalar, including all its bytes.
fn quoted(rest: &str, at: usize, diagnostics: &mut Vec<LexicalDiagnostic>) -> Result<usize, usize> {
    let mut chars = rest.char_indices();
    let (_, delimiter) = chars.next().unwrap();
    let mut control = None;
    while let Some((i, c)) = chars.next() {
        if c == delimiter {
            if delimiter == '\'' && i == 1 {
                diagnostics.push(LexicalDiagnostic {
                    issue: LexicalIssue::EmptyName,
                    start: at,
                    end: at + 2,
                });
            } else if let Some(diag) = control {
                diagnostics.push(diag);
            }
            return Ok(i + 1);
        }
        if c == '\\' {
            let Some((j, escaped)) = chars.next() else {
                break;
            };
            if !matches!(escaped, 'b' | 't' | 'n' | 'f' | 'r' | '"' | '\'' | '\\') {
                return Err(j + escaped.len_utf8());
            }
        } else if c.is_control() && control.is_none() {
            control = Some(LexicalDiagnostic {
                issue: LexicalIssue::ControlInQuote,
                start: at + i,
                end: at + i + c.len_utf8(),
            });
        }
    }
    Err(rest.len())
}

fn invalid(start: usize, width: usize) -> LexicalDiagnostic {
    LexicalDiagnostic {
        issue: LexicalIssue::InvalidToken,
        start,
        end: start + width,
    }
}

fn bad_literal_length(g: &Literals, rest: &str) -> usize {
    // All punctuation is ASCII. Include any matched prefix and the first
    // scalar that prevented it from completing a literal.
    let prefix = (g.punctuation)(rest.as_bytes()[0])
        .iter()
        .map(|(literal, _)| {
            literal
                .bytes()
                .zip(rest.bytes())
                .take_while(|(a, b)| a == b)
                .count()
        })
        .max()
        .unwrap_or(0);
    prefix + rest[prefix..].chars().next().map_or(0, char::len_utf8)
}
