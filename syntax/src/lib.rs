//! Lexers, parsers and syntax trees for SysML and KerML.
#![forbid(unsafe_code)]
mod full;
mod lexer;
mod position;
mod words;
#[doc(hidden)]
pub use full::HAND_LABELS;
pub use full::{
    parse_detailed, parse_full, Diagnostic, DiagnosticKind, ParseFailure, SyntaxNode, SyntaxTree,
};
pub use lexer::{Lexed, LexicalDiagnostic, LexicalIssue};
pub use position::{positions, Position};

/// Distinguish snapshots produced from the same sources with different trees.
#[doc(hidden)]
pub const CACHE_VARIANT: &[u8] = if cfg!(feature = "compact-expressions") {
    b"compact-expressions"
} else {
    b"full-expressions"
};

/// Maximum input length in bytes for full syntax recognition.
pub const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

/// The literal tokens of one language.
struct Literals {
    keyword: fn(&str) -> &'static str,
    punctuation: fn(u8) -> &'static [(&'static str, &'static str)],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error(pub &'static str, pub usize);
#[derive(Debug, Clone, Copy)]
pub struct Token<'a> {
    pub text: &'a str,
    pub kind: &'static str,
    pub byte: usize,
}
impl Token<'_> {
    /// Whether a scanned token may be used for a name in this dialect.
    #[doc(hidden)]
    pub fn is_name(self, entry: &str) -> bool {
        words::is_name(entry == "sysml", &self)
    }
}

fn literals(entry: &str) -> Result<&'static Literals, Error> {
    match entry {
        "sysml" => Ok(&words::SYSML),
        "kerml" => Ok(&words::KERML),
        _ => Err(Error("unknown language", 0)),
    }
}

fn decode(bytes: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(bytes).map_err(|e| Error("encoding", e.valid_up_to()))
}

/// Scan through recoverable lexical errors. Diagnostic bounds are byte
/// offsets into the original input. Invalid encoding stops the scan.
pub fn scan<'a>(entry: &str, bytes: &'a [u8]) -> Result<Lexed<'a>, Error> {
    Ok(lexer::scan(literals(entry)?, decode(bytes)?))
}

/// Recognize all lexical classes independently of parser limits.
pub fn tokenize<'a>(entry: &str, bytes: &'a [u8]) -> Result<Vec<Token<'a>>, Error> {
    lexer::lex(literals(entry)?, decode(bytes)?)
}
