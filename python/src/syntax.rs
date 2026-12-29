//! Python keeps an immutable, source-independent index. Token spelling is
//! available by slicing the original bytes with the returned offsets.
use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use sysml_syntax::{parse_full, Error};

type Token = (&'static str, usize, usize);
type Node = (&'static str, u32, u32, u32);

#[pyclass(frozen, module = "sysml_rs")]
pub struct Syntax {
    tokens: Vec<Token>,
    nodes: Vec<Node>,
}

#[pymethods]
impl Syntax {
    #[getter]
    fn token_count(&self) -> usize {
        self.tokens.len()
    }
    #[getter]
    fn node_count(&self) -> usize {
        self.nodes.len()
    }
    /// Return (terminal label, first byte, past-the-end byte).
    fn token(&self, index: usize) -> PyResult<Token> {
        self.tokens
            .get(index)
            .copied()
            .ok_or_else(|| PyIndexError::new_err(index))
    }
    /// Return (rule label, first subtree index, first token, past-the-end token).
    /// Nodes are in postorder. The root includes an implicit EOF token.
    fn node(&self, index: usize) -> PyResult<Node> {
        self.nodes
            .get(index)
            .copied()
            .ok_or_else(|| PyIndexError::new_err(index))
    }
}

/// Parse the complete grammar without constructing or validating a model.
#[pyfunction]
pub fn parse_syntax(py: Python<'_>, language: &str, source: &[u8]) -> PyResult<Syntax> {
    py.detach(|| {
        let tree = parse_full(language, source)?;
        let tokens = tree
            .tokens
            .iter()
            .enumerate()
            .map(|(i, t)| (tree.token_label(i), t.byte, t.byte + t.text.len()))
            .collect();
        let nodes = tree
            .nodes
            .iter()
            .map(|&n| (tree.label(n), n.first, n.start, n.end))
            .collect();
        Ok(Syntax { tokens, nodes })
    })
    .map_err(|Error(reason, offset)| PyValueError::new_err((reason, offset)))
}

#[pyclass(frozen, get_all, module = "sysml_rs")]
pub struct SyntaxDiagnostic {
    kind: &'static str,
    start: usize,
    end: usize,
    line: usize,
    column: usize,
    found: Option<&'static str>,
    expected: Vec<&'static str>,
}

/// Return (reports, truncated). Limits and invalid language requests raise
/// ValueError so an empty result always means successful recognition.
#[pyfunction]
pub fn syntax_diagnostics(
    py: Python<'_>,
    language: &str,
    source: &[u8],
) -> PyResult<(Vec<SyntaxDiagnostic>, bool)> {
    use sysml_syntax::{DiagnosticKind, LexicalIssue};
    let Err(failure) = py.detach(|| sysml_syntax::parse_detailed(language, source).map(drop))
    else {
        return Ok((Vec::new(), false));
    };
    if failure.diagnostics.is_empty() {
        return Err(PyValueError::new_err((failure.error.0, failure.error.1)));
    }
    let reports = failure
        .diagnostics
        .into_iter()
        .map(|d| SyntaxDiagnostic {
            kind: match d.kind {
                DiagnosticKind::Encoding => "encoding",
                DiagnosticKind::Lexical(LexicalIssue::InvalidToken) => "invalid_token",
                DiagnosticKind::Lexical(LexicalIssue::EmptyName) => "empty_name",
                DiagnosticKind::Lexical(LexicalIssue::ControlInQuote) => "control_in_quote",
                DiagnosticKind::Syntax => "syntax",
            },
            start: d.start,
            end: d.end,
            line: d.line,
            column: d.column,
            found: d.found,
            expected: d.expected,
        })
        .collect();
    Ok((reports, failure.truncated))
}

/// Return the one-based (line, column) of each byte offset in a source.
///
/// The column counts Unicode characters. A tab counts as one, a leading byte
/// order mark as none. A line ends with CRLF, LF or a lone CR.
#[pyfunction]
pub fn line_columns(source: &[u8], offsets: Vec<usize>) -> PyResult<Vec<(usize, usize)>> {
    if let Some(&offset) = offsets.iter().find(|&&offset| offset > source.len()) {
        return Err(PyValueError::new_err(format!(
            "byte offset {offset} is past the end of the source"
        )));
    }
    let places = sysml_syntax::positions(source, &offsets);
    Ok(places.into_iter().map(|p| (p.line, p.column)).collect())
}
