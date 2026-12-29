//! What was meant, where the tokens around a mistake show it.
use super::{
    diagnostics::{starts_line, Diagnostic},
    misspelt::misspelt,
    Token,
};
use crate::LexicalDiagnostic;
use std::borrow::Cow;

const COMPARISON: &str = "a comparison is written ==";

/// Set the remedy, and move the finding to the token that is to change.
pub(super) fn remedy(
    d: &mut Diagnostic,
    tokens: &[Token<'_>],
    keywords: &[&'static str],
    nesting: Option<&(usize, bool, String)>,
    bytes: &[u8],
) {
    let at = tokens.partition_point(|t| t.byte < d.start);
    let hint = || {
        let hint = declaration_hint(d, &tokens[..at]).or_else(|| missing_operand(d, tokens, at));
        hint.map(|text| (at, text))
    };
    let known = remedy_at(d, tokens, at, bytes).or_else(hint);
    let known = known.map(|(token, text)| (token, text.into()));
    let word = || misspelt(tokens, at, &d.expected, keywords, bytes);
    let known = known.or_else(|| word().map(|(t, text)| (t, text.into())));
    let nesting = || {
        let (from, extra, advice) = nesting.filter(|n| n.0 <= at)?;
        // A member of another body, not a declaration that lacks its end.
        let inside = at > 0 && !ends(&tokens[at - 1]) && d.expects_body();
        let ended = inside && (d.found == Some("}") || starts_line(&bytes[..d.start]));
        let foreign = d.expected.len() > 8 || d.expected.contains(&"}");
        let token = if *extra { *from } else { at };
        (foreign && !ended || *from == at).then(|| (token, advice.clone().into()))
    };
    let Some((token, text)) = known.or_else(nesting) else {
        return;
    };
    d.remedy = Some(text);
    if let Some(token) = tokens.get(token).filter(|t| t.byte != d.start) {
        (d.start, d.end) = (token.byte, token.byte + token.text.len());
        d.found = Some(match token.text {
            "#" => "#",
            "/" => "/",
            "=" => "=",
            "}" => "}",
            _ => "NAME",
        });
        d.expected.clear();
    }
}

/// What a quoted text lacks that the scanner refuses.
pub(super) fn closing_quote(d: &LexicalDiagnostic, bytes: &[u8]) -> Option<Cow<'static, str>> {
    match bytes[d.start] {
        b'"' if d.end == bytes.len() => Some("a closing \" is missing".into()),
        b'\'' if d.end == bytes.len() => Some("a closing ' is missing".into()),
        b'\n' | b'\r' => Some("the line ends before the closing quote".into()),
        _ => None,
    }
}

fn remedy_at(
    d: &Diagnostic,
    tokens: &[Token<'_>],
    at: usize,
    bytes: &[u8],
) -> Option<(usize, &'static str)> {
    let expects = |label| d.expected.contains(&label);
    let found = if let Some(open) = open_comment(tokens, at) {
        (open, "a closing */ is missing")
    } else if let Some(hash) = comment(tokens, at, bytes) {
        (
            hash,
            "a comment is written // or /* */ (# applies metadata)",
        )
    } else if let Some(equal) = comparison(tokens, at) {
        (equal, COMPARISON)
    } else if d.found == Some("=") && expects("==") && continues(tokens, at, bytes) {
        (at, COMPARISON)
    } else if d.found == Some("==") && expects("=") && !states_condition(tokens, at) {
        (at, "a value is written with =")
    } else if joins_words(tokens, at) {
        (at, "a name with a - has single quotes: 'my-name'")
    } else if d.found == Some("NAME") && follows_multiplicity(tokens, at, bytes) {
        (at, "a multiplicity follows the name: name[4]")
    } else if d.found == Some("(") && expects("[") && counts(tokens, at) {
        (at, "a multiplicity has square brackets: [4]")
    } else if d.found == Some(":") && expects(":>") && !declared(tokens, at, ":") {
        (at, "a general type is written with :>")
    } else if d.found == Some("to") && declared(tokens, at, "transition") {
        (at, "the target of a transition follows then")
    } else if d.found == Some(";") && d.expected == ["}"] && text_at(tokens, at + 1) == "}" {
        (at, "an expression at the end of a body has no ;")
    } else if text_at(tokens, at) == "extends" {
        (at, "a general type is written with :>")
    } else if d.found == Some("DECIMAL_VALUE") && expects("NAME") && touches(tokens, at) {
        (
            at,
            "a name that begins with a digit has single quotes: '4x'",
        )
    } else if matches!(d.found, Some("NAME" | "(")) && follows_number(tokens, at, bytes) {
        (at, "a unit has square brackets: 5 [kg]")
    } else if matches!(d.found, Some("@@" | "meta")) && expects("as") {
        (at, "@@ and meta follow the name of an element: a::b meta T")
    } else if d.found == Some("-") && expects("..") && text_at(tokens, at + 2) == "]" {
        (at, "a range is written with two dots: [0..4]")
    } else if matches!(tokens.get(at.saturating_sub(2)..at + 3), Some([a, b, c, d, e])
        if a.text == "=" && c.text == "," && (b.kind, d.kind) == ("DECIMAL_VALUE", "DECIMAL_VALUE")
        && b.byte + b.text.len() + 1 == d.byte && e.text != ",")
    {
        (at, "a decimal number has a point: 0.5")
    } else if d.found == Some(".") && expects("::") && declared(tokens, at, "import") {
        (at, "an import is written with ::, as in A::*")
    } else if matches!(d.found, Some("and" | "->")) && expects("to") {
        (at, "the second end follows the word to")
    } else if d.found == Some("to") && expects("=") && declared(tokens, at, "bind") {
        (at, "a binding is written with =: bind a = b")
    } else if d.found == Some("NAME")
        && at > 1
        && tokens[at - 2].text == "def"
        && matches!(text_at(tokens, at + 1), ";" | "{" | ":>" | "specializes")
    {
        (at, "a name of two words is 'A B', a type follows :>")
    } else if d.found == Some("STRING_VALUE")
        && !text_at(tokens, at + 1).starts_with("/*")
        && matches!(text_at(tokens, at.wrapping_sub(1)), "doc" | "comment")
    {
        (at, "the text is written between /* and */")
    } else if d.found == Some("[") && at > 0 && lists(&tokens[at - 1..]) {
        (at, "a list has round brackets: (1, 2)")
    } else if d.found == Some(",") && expects(";") && !declared(tokens, at, "=") {
        (at, "each declaration ends with a ;")
    } else if bare_comparison(tokens, at) {
        (
            at,
            "a condition has a body of its own: constraint { x > 3 }",
        )
    } else {
        return None;
    };
    Some(found)
}

// A comment without its end is scanned as two operators.
fn open_comment(tokens: &[Token<'_>], at: usize) -> Option<usize> {
    let pairs = tokens[..tokens.len().min(at + 2)].windows(2);
    pairs
        .into_iter()
        .position(|t| t[0].text == "/" && t[1].text == "*" && t[0].byte + 1 == t[1].byte)
}

// A word directly behind the digits.
fn touches(tokens: &[Token<'_>], at: usize) -> bool {
    let next = tokens.get(at + 1);
    next.is_some_and(|t| {
        t.byte == tokens[at].byte + tokens[at].text.len()
            && t.text.starts_with(|c: char| c.is_ascii_alphabetic())
    })
}

// The word behind the number of a value, or alone in round brackets, where the
// value could end.
fn follows_number(tokens: &[Token<'_>], at: usize, bytes: &[u8]) -> bool {
    let before = at.checked_sub(1).map(|i| tokens[i].kind);
    let brackets = usize::from(text_at(tokens, at) == "(");
    let word = tokens.get(at + brackets).map(|t| t.kind);
    matches!(before, Some("DECIMAL_VALUE" | "EXPONENTIAL_VALUE"))
        && declared(tokens, at, "=")
        && word == Some("NAME")
        && matches!(
            text_at(tokens, at + 1 + 2 * brackets),
            ";" | "," | "]" | ")" | "{" | "}"
        )
        && !starts_line(&bytes[..tokens[at].byte])
}

// A value `= [1, 2]`, unlike a unit `= [kg]` that lacks its number.
fn lists(tokens: &[Token<'_>]) -> bool {
    tokens[0].text == "=" && text_at(tokens, 3) == ","
}

// `x > 3` as a member itself or behind `require`, unlike a short name in < >
// and the rest of a symbol such as :>>.
fn bare_comparison(tokens: &[Token<'_>], at: usize) -> bool {
    if !matches!(text_at(tokens, at), "<" | ">" | "<=" | ">=")
        || text_at(tokens, at + 1) == ">"
        || text_at(tokens, at + 2) == ">"
    {
        return false;
    }
    let mut operand = tokens[..at]
        .iter()
        .rev()
        .take_while(|t| !ends(t))
        .peekable();
    let named = operand.peek().is_some_and(|t| t.kind == "NAME");
    let mut rest = operand.skip_while(|t| t.kind == "NAME" || t.text == ".");
    let states = |t: &Token<'_>| matches!(t.text, "require" | "assume" | "assert");
    named && rest.next().is_none_or(states) && rest.next().is_none()
}

// A # that begins a line and has a blank or another # behind it, with nothing
// but names up to the mistake or the end of the line. A declaration without
// its ; has a keyword there, or the name of its metadata right behind the #.
fn comment(tokens: &[Token<'_>], at: usize, bytes: &[u8]) -> Option<usize> {
    let names = |t: &&Token<'_>| t.kind == "NAME";
    let hash = at.checked_sub(1 + tokens[..at].iter().rev().take_while(names).count())?;
    let start = tokens[hash].byte;
    let last = &tokens[at - 1];
    let line = &bytes[start..last.byte + last.text.len()];
    (tokens[hash].text == "#"
        && (start == 0 || starts_line(&bytes[..start]))
        && matches!(bytes.get(start + 1), Some(b' ' | b'\t' | b'#'))
        && !line.iter().any(|b| matches!(b, b'\n' | b'\r')))
    .then_some(hash)
}

fn text_at<'t>(tokens: &[Token<'t>], at: usize) -> &'t str {
    tokens.get(at).map_or("", |t| t.text)
}

// Whether the declaration has this word before the mistake.
fn declared(tokens: &[Token<'_>], at: usize, word: &str) -> bool {
    let mut words = tokens[..at].iter().rev().take_while(|t| !ends(t));
    words.any(|t| t.text == word)
}

// A name right behind `part [4]`, on the same line. `end [1]` is the start of
// another multiplicity, with a declaration behind it.
fn follows_multiplicity(tokens: &[Token<'_>], at: usize, bytes: &[u8]) -> bool {
    let open = tokens[..at].iter().rposition(|t| t.text == "[");
    let keyword = open.and_then(|i| tokens.get(i.checked_sub(1)?));
    at > 0
        && tokens[at - 1].text == "]"
        && keyword.is_some_and(|t| {
            t.kind != "NAME" && t.text.starts_with(char::is_alphabetic) && t.text != "end"
        })
        && !starts_line(&bytes[..tokens[at].byte])
}

// A number in round brackets at the end of a declaration.
fn counts(tokens: &[Token<'_>], at: usize) -> bool {
    let typed = at > 0 && tokens[at - 1].kind == "NAME" && !declared(tokens, at, "=");
    typed
        && text_at(tokens, at + 1).starts_with(|c: char| c.is_ascii_digit())
        && text_at(tokens, at + 2) == ")"
        && matches!(text_at(tokens, at + 3), ";" | "{")
}

pub(super) fn ends(token: &Token<'_>) -> bool {
    matches!(token.text, ";" | "{" | "}")
}

// Whether the declaration before this token states a condition.
fn states_condition(tokens: &[Token<'_>], at: usize) -> bool {
    let mut words = tokens[..at].iter().rev().take_while(|t| !ends(t));
    words.any(|t| {
        matches!(
            t.text,
            "constraint" | "inv" | "assert" | "assume" | "require"
        )
    })
}

// Whether the = goes on with an expression. It can also begin a declaration
// whose predecessor lacks its end, or follow the name of an argument.
fn continues(tokens: &[Token<'_>], at: usize, bytes: &[u8]) -> bool {
    let before = at.checked_sub(2).map(|i| tokens[i].text);
    !starts_line(&bytes[..tokens[at].byte]) && !matches!(before, Some("(" | ","))
}

// The = of `{ name = value }` as the condition of a constraint. This reads as
// the declaration of a feature that lacks its end.
fn comparison(tokens: &[Token<'_>], at: usize) -> Option<usize> {
    if tokens.get(at)?.text != "}" {
        return None;
    }
    let first = tokens[..at].iter().rposition(ends)? + 1;
    let declares = tokens.get(first)?.kind == "NAME" && tokens.get(first + 1)?.text == "=";
    let mut depth = 0;
    let open = tokens[..first].iter().rposition(|t| {
        depth += isize::from(t.text == "{") - isize::from(t.text == "}");
        depth > 0
    })?;
    (declares && states_condition(tokens, open)).then_some(first + 1)
}

// A - without blanks between two words, where no operator can stand.
fn joins_words(tokens: &[Token<'_>], at: usize) -> bool {
    let Some([before, dash, after]) = at.checked_sub(1).and_then(|i| tokens.get(i..i + 3)) else {
        return false;
    };
    dash.text == "-"
        && before.kind == "NAME"
        && !before.text.ends_with('\'')
        && before.byte + before.text.len() == dash.byte
        && dash.byte + 1 == after.byte
        && after
            .text
            .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
}

fn declaration_hint(d: &Diagnostic, before: &[Token<'_>]) -> Option<&'static str> {
    let last = before.last()?.text;
    if d.found == Some("::") && matches!(last, ":>" | "specializes" | ":" | "import") {
        return Some("put a name before :: or use $:: to start in the global namespace");
    }
    if !d.expected.contains(&"specializes") || !d.expects_body() {
        return None;
    }
    match d.found? {
        "=" if last == "def" => Some("write the definition name directly after def without ="),
        "[" => Some("put the multiplicity on a usage of this definition"),
        ":>>" => Some("use :> to specialize a definition or :>> to redefine a usage"),
        _ => None,
    }
}

/// Keep the recovery location and the structured expected set. Only offer a
/// completion when a delimiter or EOF follows the unfinished construct.
fn missing_operand(d: &Diagnostic, tokens: &[Token<'_>], at: usize) -> Option<&'static str> {
    let expression = d.expected.contains(&"DECIMAL_VALUE");
    match d.found {
        Some(";" | "}" | ")" | "]" | "EOF") | None => {}
        Some("," | "?" | "else") if expression => {}
        _ => return None,
    }
    let previous = tokens.get(at.checked_sub(1)?)?.text;
    let expects_name = d.expected.contains(&"NAME");
    match previous {
        "import" if expects_name => Some("add the name to import, for example P::T or P::*"),
        "specializes" if expects_name => Some("add the name of the type to specialize"),
        ":" if expects_name => Some("add a type name after the colon"),
        "as" | "istype" | "hastype" | "@" | "@@" | "meta" if expects_name => {
            Some("add the name of a type")
        }
        "=" | ":=" if expression => Some("add a value expression after the assignment"),
        "," if expression && d.found == Some(";") => {
            Some("complete the expression list before ending the declaration")
        }
        _ if expression && !matches!(previous, "," | "if" | "?" | "else") => {
            Some("add an operand after the operator, for example a name or a number")
        }
        _ => None,
    }
}
