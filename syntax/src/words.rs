//! SysML 8.2.2.1.2 and KerML 8.2.2.6–7. A token label can identify a
//! keyword of the other language without reserving that spelling here.

use super::{Literals, Token};

pub(super) static SYSML: Literals = Literals {
    keyword: |word| keyword(true, word),
    punctuation,
};
pub(super) static KERML: Literals = Literals {
    keyword: |word| keyword(false, word),
    punctuation,
};

pub(crate) fn is_name(sysml: bool, token: &Token<'_>) -> bool {
    // Neither reserved word list contains the constructor introducer.
    if matches!(token.kind, "NAME" | "NEW") {
        return true;
    }
    if sysml {
        kerml_only(token.text).is_some()
    } else {
        matches!(
            token.kind,
            "ACCEPT" | "DO" | "ENTRY" | "EXIT" | "FRAME" | "REF"
        )
    }
}

// Keep the scanner label and canonical display spelling together.
// Only diagnostics need an enumeration of possible keyword corrections.
macro_rules! vocabulary {
    ($lookup:ident, $list:ident, $($text:literal => $kind:literal),+ $(,)?) => {
        fn $lookup(word: &str) -> Option<(&'static str, &'static str)> {
            match word {
                $($text => Some(($text, $kind)),)+
                _ => None,
            }
        }
        const $list: &[&str] = &[$($text,)+];
    };
}

fn keyword(sysml: bool, word: &str) -> &'static str {
    common(word)
        .or_else(|| if sysml { sysml_only(word) } else { None })
        .or_else(|| kerml_only(word))
        .map_or("NAME", |(_, kind)| kind)
}

pub(crate) fn label(t: Token<'_>) -> &'static str {
    match t.kind {
        "NAME" | "STRING_VALUE" | "DECIMAL_VALUE" | "EXPONENTIAL_VALUE" | "REGULAR_COMMENT" => {
            t.kind
        }
        _ => spelling(t.text).unwrap_or(t.kind),
    }
}

pub(crate) fn spelling(text: &str) -> Option<&'static str> {
    let first = *text.as_bytes().first()?;
    if first.is_ascii_lowercase() {
        common(text)
            .or_else(|| sysml_only(text))
            .or_else(|| kerml_only(text))
            .map(|(s, _)| s)
    } else {
        punctuation(first)
            .iter()
            .find(|(s, _)| *s == text)
            .map(|p| p.0)
    }
}

pub(crate) fn keywords(sysml: bool) -> Vec<&'static str> {
    let words = if sysml { SYSML_WORDS } else { KERML_WORDS };
    COMMON
        .iter()
        .chain(words)
        .copied()
        .filter(|s| {
            sysml
                || !matches!(
                    *s,
                    "accept" | "do" | "entry" | "exit" | "frame" | "ref" | "new"
                )
        })
        .collect()
}

vocabulary! { common, COMMON,
    "new" => "NEW",
    "about" => "ABOUT",
    "abstract" => "ABSTRACT",
    "alias" => "ALIAS",
    "all" => "ALL",
    "and" => "AND",
    "as" => "AS",
    "binding" => "BINDING",
    "by" => "BY",
    "comment" => "COMMENT",
    "crosses" => "CROSSES_LIT",
    "default" => "DEFAULT",
    "dependency" => "DEPENDENCY",
    "derived" => "DERIVED",
    "doc" => "DOC",
    "else" => "ELSE",
    "end" => "END",
    "false" => "FALSE",
    "filter" => "FILTER",
    "first" => "FIRST",
    "flow" => "FLOW",
    "for" => "FOR",
    "from" => "FROM",
    "hastype" => "HASTYPE",
    "if" => "IF",
    "implies" => "IMPLIES",
    "import" => "IMPORT",
    "in" => "IN",
    "inout" => "INOUT",
    "istype" => "ISTYPE",
    "language" => "LANGUAGE",
    "library" => "LIBRARY",
    "locale" => "LOCALE",
    "meta" => "META",
    "metadata" => "METADATA",
    "nonunique" => "NONUNIQUE",
    "not" => "NOT",
    "null" => "NULL",
    "of" => "OF",
    "or" => "OR",
    "ordered" => "ORDERED",
    "out" => "OUT",
    "package" => "PACKAGE",
    "private" => "PRIVATE",
    "protected" => "PROTECTED",
    "public" => "PUBLIC",
    "redefines" => "REDEFINES_LIT",
    "references" => "REFERENCES_LIT",
    "rep" => "REP",
    "return" => "RETURN",
    "specializes" => "SPECIALIZES_LIT",
    "standard" => "STANDARD",
    "subsets" => "SUBSETS_LIT",
    "succession" => "SUCCESSION",
    "then" => "THEN",
    "to" => "TO",
    "true" => "TRUE",
    "xor" => "XOR",
    "accept" => "ACCEPT",
    "do" => "DO",
    "entry" => "ENTRY",
    "exit" => "EXIT",
    "frame" => "FRAME",
    "ref" => "REF",
}

vocabulary! { sysml_only, SYSML_WORDS,
    "action" => "ACTION",
    "actor" => "ACTOR",
    "after" => "AFTER",
    "allocate" => "ALLOCATE",
    "allocation" => "ALLOCATION",
    "analysis" => "ANALYSIS",
    "assert" => "ASSERT",
    "assign" => "ASSIGN",
    "assume" => "ASSUME",
    "at" => "AT",
    "attribute" => "ATTRIBUTE",
    "bind" => "BIND",
    "calc" => "CALC",
    "case" => "CASE",
    "concern" => "CONCERN",
    "connect" => "CONNECT",
    "connection" => "CONNECTION",
    "constant" => "CONSTANT",
    "constraint" => "CONSTRAINT",
    "decide" => "DECIDE",
    "def" => "DEF",
    "defined" => "DEFINED",
    "enum" => "ENUM",
    "event" => "EVENT",
    "exhibit" => "EXHIBIT",
    "expose" => "EXPOSE",
    "fork" => "FORK",
    "include" => "INCLUDE",
    "individual" => "INDIVIDUAL",
    "interface" => "INTERFACE",
    "item" => "ITEM",
    "join" => "JOIN",
    "loop" => "LOOP",
    "merge" => "MERGE",
    "message" => "MESSAGE",
    "objective" => "OBJECTIVE",
    "occurrence" => "OCCURRENCE",
    "parallel" => "PARALLEL",
    "part" => "PART",
    "perform" => "PERFORM",
    "port" => "PORT",
    "render" => "RENDER",
    "rendering" => "RENDERING",
    "require" => "REQUIRE",
    "requirement" => "REQUIREMENT",
    "satisfy" => "SATISFY",
    "send" => "SEND",
    "snapshot" => "SNAPSHOT",
    "stakeholder" => "STAKEHOLDER",
    "state" => "STATE",
    "subject" => "SUBJECT",
    "terminate" => "TERMINATE",
    "timeslice" => "TIMESLICE",
    "transition" => "TRANSITION",
    "until" => "UNTIL",
    "use" => "USE",
    "variant" => "VARIANT",
    "variation" => "VARIATION",
    "verification" => "VERIFICATION",
    "verify" => "VERIFY",
    "via" => "VIA",
    "view" => "VIEW",
    "viewpoint" => "VIEWPOINT",
    "when" => "WHEN",
    "while" => "WHILE",
}

vocabulary! { kerml_only, KERML_WORDS,
    "assoc" => "ASSOC",
    "behavior" => "BEHAVIOR",
    "bool" => "BOOL",
    "chains" => "CHAINS",
    "class" => "CLASS",
    "classifier" => "CLASSIFIER",
    "composite" => "COMPOSITE",
    "conjugate" => "CONJUGATE",
    "conjugates" => "CONJUGATES_LIT",
    "conjugation" => "CONJUGATION",
    "connector" => "CONNECTOR",
    "const" => "CONST",
    "datatype" => "DATATYPE",
    "differences" => "DIFFERENCES",
    "disjoining" => "DISJOINING",
    "disjoint" => "DISJOINT",
    "expr" => "EXPR",
    "feature" => "FEATURE",
    "featured" => "FEATURED",
    "featuring" => "FEATURING",
    "function" => "FUNCTION",
    "interaction" => "INTERACTION",
    "intersects" => "INTERSECTS",
    "inv" => "INV",
    "inverse" => "INVERSE",
    "inverting" => "INVERTING",
    "member" => "MEMBER",
    "metaclass" => "METACLASS",
    "multiplicity" => "MULTIPLICITY",
    "namespace" => "NAMESPACE",
    "portion" => "PORTION",
    "predicate" => "PREDICATE",
    "redefinition" => "REDEFINITION",
    "specialization" => "SPECIALIZATION",
    "step" => "STEP",
    "struct" => "STRUCT",
    "subclassifier" => "SUBCLASSIFIER",
    "subset" => "SUBSET",
    "subtype" => "SUBTYPE",
    "type" => "TYPE",
    "typed" => "TYPED",
    "typing" => "TYPING",
    "unions" => "UNIONS",
    "var" => "VAR",
}

// Longest match first. The expression grammar adds @@ to the symbol list.
fn punctuation(first: u8) -> &'static [(&'static str, &'static str)] {
    match first {
        b'(' => &[("(", "LPAREN")],
        b')' => &[(")", "RPAREN")],
        b'{' => &[("{", "LBRACE")],
        b'}' => &[("}", "RBRACE")],
        b'[' => &[("[", "LBRACK")],
        b']' => &[("]", "RBRACK")],
        b';' => &[(";", "SEMI")],
        b',' => &[(",", "COMMA")],
        b'~' => &[("~", "TILDE")],
        b'@' => &[("@@", "AT_SIGN_AT_SIGN"), ("@", "AT_SIGN")],
        b'#' => &[("#", "HASH")],
        b'%' => &[("%", "PERCENT")],
        b'&' => &[("&", "AMP")],
        b'^' => &[("^", "CARET")],
        b'|' => &[("|", "PIPE")],
        b'*' => &[("**", "STAR_STAR"), ("*", "STAR")],
        b'+' => &[("+", "PLUS")],
        b'-' => &[("->", "MINUS_GT"), ("-", "MINUS")],
        b'/' => &[("/", "SLASH")],
        b'$' => &[("$", "DOLLAR")],
        b'.' => &[("..", "DOT_DOT"), (".?", "DOT_QUESTION"), (".", "DOT")],
        b':' => &[
            ("::>", "COLON_COLON_GT"),
            (":>>", "COLON_GT_GT"),
            ("::", "COLON_COLON"),
            (":=", "COLON_EQ"),
            (":>", "COLON_GT"),
            (":", "COLON"),
        ],
        b'<' => &[("<=", "LT_EQ"), ("<", "LT")],
        b'=' => &[
            ("===", "EQ_EQ_EQ"),
            ("==", "EQ_EQ"),
            ("=>", "EQ_GT"),
            ("=", "EQ"),
        ],
        b'>' => &[(">=", "GT_EQ"), (">", "GT")],
        b'?' => &[("??", "QUESTION_QUESTION"), ("?", "QUESTION")],
        b'!' => &[("!==", "BANG_EQ_EQ"), ("!=", "BANG_EQ")],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_label_and_reservation_are_independent() {
        for (text, sysml_kind, kerml_kind, sysml_name, kerml_name) in [
            ("class", "CLASS", "CLASS", true, false),
            ("entry", "ENTRY", "ENTRY", false, true),
            ("new", "NEW", "NEW", true, true),
            ("part", "PART", "NAME", false, true),
            ("package", "PACKAGE", "PACKAGE", false, false),
            ("Package", "NAME", "NAME", true, true),
        ] {
            for (sysml, literals, kind, name) in [
                (true, &SYSML, sysml_kind, sysml_name),
                (false, &KERML, kerml_kind, kerml_name),
            ] {
                assert_eq!((literals.keyword)(text), kind, "{text}");
                let token = Token {
                    text,
                    kind,
                    byte: 0,
                };
                assert_eq!(is_name(sysml, &token), name, "{text}");
            }
        }
    }

    #[test]
    fn longer_symbols_precede_their_prefixes() {
        for first in 0..=u8::MAX {
            let entries = punctuation(first);
            for (i, (text, _)) in entries.iter().enumerate() {
                assert_eq!(text.as_bytes()[0], first);
                assert!(
                    !entries[..i]
                        .iter()
                        .any(|(earlier, _)| text.starts_with(earlier)),
                    "{text}"
                );
            }
        }
    }
}
