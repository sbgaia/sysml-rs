//! Strict recognition, its input bounds and the public syntax tree.
use super::{decode, lexer, literals, Error, Lexed, Token, MAX_SOURCE_BYTES};

mod bodies;
mod diagnostics;
mod hand;
mod labels;
mod misspelt;
mod remedies;

use diagnostics::Expectations;
pub use diagnostics::{parse_detailed, Diagnostic, DiagnosticKind, ParseFailure};
use hand::recognize;
pub use labels::HAND_LABELS;

#[derive(Clone, Copy, Debug)]
pub struct SyntaxNode {
    rule: u16,
    /// First node in this subtree in postorder, including the node itself.
    pub first: u32,
    /// Half-open token interval. The root includes the logical EOF.
    pub start: u32,
    pub end: u32,
}

impl SyntaxNode {
    /// Index into the parser's node labels. Use the label for
    /// comparisons across builds or feature selections.
    pub fn rule_index(self) -> usize {
        self.rule as usize
    }
}

#[non_exhaustive]
pub struct SyntaxTree<'a> {
    pub tokens: Vec<Token<'a>>,
    pub nodes: Vec<SyntaxNode>,
}

impl SyntaxTree<'_> {
    pub fn label(&self, node: SyntaxNode) -> &'static str {
        HAND_LABELS[node.rule as usize]
    }

    pub fn token_label(&self, index: usize) -> &'static str {
        crate::words::label(self.tokens[index])
    }
}

/// Match the entire input strictly. Diagnostics report the farthest tested
/// token. The result retains closing order and nested rule boundaries.
pub fn parse_full<'a>(entry: &str, bytes: &'a [u8]) -> Result<SyntaxTree<'a>, Error> {
    let (sysml, input) = prepare(entry, bytes, 1)?;
    let tokens = input.into_tokens()?;
    let mut work = allowance(&tokens);
    let nodes = recognize(sysml, &tokens, bytes.len(), None, &mut work)?;
    Ok(SyntaxTree { tokens, nodes })
}

const MAX_TOKENS: usize = 1_000_000;
const MAX_NODES: usize = 4_000_000;

/// Scan within the input bounds. The flag tells SysML from KerML.
fn prepare<'a>(
    entry: &str,
    bytes: &'a [u8],
    max_diagnostics: usize,
) -> Result<(bool, Lexed<'a>), Error> {
    let literals = literals(entry)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(Error("syntax byte limit", MAX_SOURCE_BYTES));
    }
    let input = lexer::scan_until(literals, decode(bytes)?, MAX_TOKENS + 1, max_diagnostics);
    Ok((entry == "sysml", input))
}

/// Most steps that recognizing these tokens may take.
fn allowance(tokens: &[Token<'_>]) -> u32 {
    (1024 + tokens.len() as u32 * 128).min(60_000_000)
}
