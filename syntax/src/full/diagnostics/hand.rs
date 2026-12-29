//! Translate the farthest failed match into local continuation choices.
//! Failed alternatives may have consumed the same prefix. Prefer the
//! innermost open operand or delimiter to a speculative outer continuation.
use super::super::hand::Expected;
use super::{Diagnostic, DiagnosticKind, Expectations, Token};
use crate::words;

impl Expectations {
    pub(super) fn describe(
        &self,
        sysml: bool,
        tokens: &[Token<'_>],
        byte: usize,
        len: usize,
    ) -> Diagnostic {
        let at = tokens.partition_point(|t| t.byte < byte);
        let token = tokens.get(at);
        let (start, end) = token.map_or((len, len), |t| (t.byte, t.byte + t.text.len()));
        let mut d = Diagnostic::new(DiagnosticKind::Syntax, start, end);
        let found = token.copied().map_or("EOF", words::label);
        d.found = Some(found);
        let before = &tokens[..at];
        let last = before.last().map_or("", |t| t.text);
        d.lacks_end = !matches!(last, "" | "{" | "}" | ";");
        d.expected = match last {
            ":" | "typed" | "defined" | "specializes" | "redefines" | "subsets" | ":>" | ":>>"
            | "::>" => vec!["NAME", "$", "~"],
            "import" | "expose" | "::" | "alias" | "about" | "from" => vec!["NAME", "$"],
            // A type test or cast takes a type instead of a value.
            "as" | "istype" | "hastype" | "@" | "@@" | "meta" => vec!["NAME", "$"],
            "doc" | "comment" => vec!["REGULAR_COMMENT"],
            "def" if sysml => vec!["NAME", "<", ":>", "specializes", "{", ";"],
            _ if sysml
                && matches!(before, [.., keyword, name] if keyword.text == "def" && name.is_name("sysml")) =>
            {
                vec![":>", "specializes", "{", ";"]
            }
            "=" | ":=" | "if" | "?" | "else" => expression(),
            "," if matches!(self.expected, Some(Expected::Token(")"))) || in_expression(before) => {
                expression()
            }
            "{" | ";" | "}" | "" => {
                let mut options = if sysml {
                    vec![
                        "package",
                        "part",
                        "attribute",
                        "action",
                        "port",
                        "item",
                        "private",
                        "public",
                        "protected",
                    ]
                } else {
                    vec![
                        "package",
                        "namespace",
                        "class",
                        "feature",
                        "type",
                        "private",
                        "public",
                        "protected",
                        "function",
                    ]
                };
                if super::excess_closers(before) < 0 {
                    options.push("}");
                } else {
                    options.push("EOF");
                }
                options
            }
            _ => match self.expected {
                Some(Expected::Token("{" | ";")) => vec![";", "{"],
                Some(Expected::Token(label)) => vec![label],
                Some(Expected::Operand) => expression(),
                None if matches!(found, ";" | "}") => vec!["NAME"],
                None => vec![";", "{"],
            },
        };
        if found == "EOF" && super::excess_closers(before) < 0 && !d.expected.contains(&"}") {
            d.expected.push("}");
        }
        d
    }
}

fn expression() -> Vec<&'static str> {
    vec![
        "NAME",
        "DECIMAL_VALUE",
        "STRING_VALUE",
        "(",
        "true",
        "false",
        "null",
        "not",
        "new",
    ]
}

fn in_expression(tokens: &[Token<'_>]) -> bool {
    tokens
        .iter()
        .rev()
        .take_while(|t| !matches!(t.text, "{" | ";" | "}"))
        .any(|t| matches!(t.text, "=" | ":=" | "("))
}
