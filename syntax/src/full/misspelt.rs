//! A word that is no keyword, where the grammar has one that is almost the same.
use super::{diagnostics::starts_line, Token};

/// Keywords that can stand before the one that names the kind of a declaration.
const PREFIXES: [&str; 20] = [
    "private",
    "protected",
    "public",
    "abstract",
    "composite",
    "constant",
    "const",
    "derived",
    "end",
    "in",
    "inout",
    "individual",
    "member",
    "out",
    "portion",
    "ref",
    "snapshot",
    "timeslice",
    "variation",
    "var",
];

/// The token of the word, and the keywords it can be meant for. The word is
/// the first of its declaration, which reads as a name as long as no other
/// word follows, or the one that is not expected.
pub(super) fn misspelt(
    tokens: &[Token<'_>],
    at: usize,
    expected: &[&'static str],
    keywords: &[&'static str],
    bytes: &[u8],
) -> Option<(usize, String)> {
    let token = tokens.get(at)?;
    // `input` and `output` are names in `out output : Power`.
    let named = |i: usize| i > 0 && matches!(tokens[i - 1].text, "in" | "out" | "inout");
    let word = |i: usize| match tokens[i].text {
        "input" if !named(i) => Some("'input' is not a keyword (perhaps in)".into()),
        "output" if !named(i) => Some("'output' is not a keyword (perhaps out)".into()),
        text => near(text, keywords),
    };
    first_word(tokens, at, bytes)
        .and_then(|i| Some((i, word(i)?)))
        .or_else(|| {
            let meant = (token.kind == "NAME").then(|| near(token.text, expected))?;
            Some((at, meant?))
        })
}

// The word before this token, if it begins a declaration on the same line.
fn first_word(tokens: &[Token<'_>], at: usize, bytes: &[u8]) -> Option<usize> {
    let i = at.checked_sub(1)?;
    let begins = i == 0 || {
        let before = tokens[i - 1].text;
        matches!(before, ";" | "{" | "}") || PREFIXES.contains(&before)
    };
    let word = tokens[at]
        .text
        .starts_with(|c: char| c.is_ascii_alphabetic());
    let goes_on = begins && word && !starts_line(&bytes[..tokens[at].byte]);
    (goes_on && tokens[i].kind == "NAME").then_some(i)
}

fn near(word: &str, keywords: &[&'static str]) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    let allowed = usize::from(word.len() > 2) + usize::from(word.len() > 6);
    let keywords = keywords
        .iter()
        .filter(|k| k.len() > 1 && k.bytes().all(|b| b.is_ascii_lowercase()));
    let rows: Vec<_> = keywords.map(|k| (distance(&lower, k), *k)).collect();
    let least = rows.iter().map(|r| r.0).min().filter(|&n| n <= allowed)?;
    let meant: Vec<_> = rows.iter().filter(|r| r.0 == least).map(|r| r.1).collect();
    let meant = (meant.len() < 4).then(|| meant.join(" or "))?;
    Some(format!("'{word}' is not a keyword (perhaps {meant})"))
}

/// Letters to insert, remove, replace or exchange with the next one.
fn distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut before = Vec::new();
    let mut last: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            let replaced = last[j] + usize::from(x != y);
            let mut least = replaced.min(last[j + 1] + 1).min(row[j] + 1);
            if i > 0 && j > 0 && *x == b[j - 1] && a[i - 1] == *y {
                least = least.min(before[j - 1] + 1);
            }
            row.push(least);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}
