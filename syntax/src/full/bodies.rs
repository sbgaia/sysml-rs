//! Which body lacks its closing bracket, and which bracket is one too many.
use super::{diagnostics::excess_closers, remedies::ends, Token};
use crate::positions;

/// The token from which on something fails, whether that is itself a bracket
/// too many, and the advice. The indentation of the brackets is compared with
/// that of the declarations.
pub(super) fn nesting(tokens: &[Token<'_>], bytes: &[u8]) -> Option<(usize, bool, String)> {
    // For each open body the first tokens of its declaration, of its line and
    // of the next line that is no further in, and its indentation.
    let mut open: Vec<(usize, usize, usize, usize)> = Vec::new();
    let (mut lacking, mut extra) = (Vec::new(), Vec::new());
    let (mut first, mut line, mut margin, mut alone) = ((0, 1), 0, 1, true);
    // With a bracket missing, one below no declaration is only misplaced.
    let misplaced = excess_closers(tokens) < 0;
    for (i, token) in tokens.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| &tokens[i]);
        let gap = &bytes[before.map_or(0, |t| t.byte + t.text.len())..token.byte];
        if let Some(cut) = gap.iter().rposition(|b| matches!(b, b'\n' | b'\r')) {
            (line, margin, alone) = (i, gap.len() - cut, true);
            if let Some(body) = open.last_mut().filter(|b| margin <= b.3) {
                body.2 = body.2.min(i);
            }
        }
        alone &= token.text == "}";
        if before.is_none_or(|t| ends(t) || t.kind == "REGULAR_COMMENT") {
            first = (i, margin);
        }
        if token.text == "{" {
            open.push((first.0, line, tokens.len(), first.1));
        } else if token.text == "}" {
            // It stands below its declaration or behind its last member.
            let behind = !alone && before.is_some_and(|t| t.text != "}");
            let own = |b: &(_, _, _, _)| behind || b.1 == line || alone && b.3 == margin;
            match open.iter().rposition(own) {
                Some(body) => lacking.extend(open.drain(body..).skip(1)),
                None if misplaced && lacking.is_empty() => drop(open.pop()),
                None => extra.push(i),
            }
        }
    }
    let (body, from, how, open) = match (&extra[..], lacking.first(), open.last()) {
        (&[from], None, None) => return Some((from, true, "no { belongs to it".into())),
        ([], Some(body), _) => (body.0, body.2, " for", ""),
        ([], None, Some(body)) => (body.0, tokens.len(), ",", " is still open"),
        _ => return None,
    };
    // The words up to the name or the body, without a short name or metadata.
    let words = tokens[body..].iter().take_while(|t| t.text != "{").count();
    let mut names = (body..body + words).filter(|&i| tokens[i].kind == "NAME");
    let name = names.find(|&i| i == 0 || !matches!(tokens[i - 1].text, "<" | "#"));
    let last = &tokens[name.unwrap_or(body + words.max(1) - 1)];
    let start = tokens[body].byte;
    let text = String::from_utf8_lossy(&bytes[start..last.byte + last.text.len()]);
    let (name, line) = (text.lines().next()?, positions(bytes, &[start])[0].line);
    let advice = format!("a closing }} is missing{how} {name} (line {line}){open}");
    Some((from, false, advice))
}
