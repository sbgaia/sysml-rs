use super::SourceSpan;
use sysml_syntax::SyntaxTree;

#[derive(Clone, Copy, Debug)]
pub(super) enum Child {
    Node(usize),
    Token(usize),
}

pub(super) struct Source<'a> {
    pub tree: &'a SyntaxTree<'a>,
    pub text: &'a str,
    pub entry: &'a str,
}

impl Source<'_> {
    pub fn label(&self, child: Child) -> &'static str {
        match child {
            Child::Node(i) => self.tree.label(self.tree.nodes[i]),
            Child::Token(i) => self.tree.token_label(i),
        }
    }

    pub fn bytes(&self, child: Child) -> SourceSpan {
        let (lo, hi) = match child {
            Child::Node(i) => {
                let item = self.tree.nodes[i];
                (item.start as usize, item.end as usize)
            }
            Child::Token(i) => (i, i + 1),
        };
        let tokens = &self.tree.tokens;
        let start = tokens.get(lo).map_or(self.text.len(), |t| t.byte);
        let end = if hi == lo {
            start
        } else {
            tokens
                .get(hi - 1)
                .map_or(self.text.len(), |t| t.byte + t.text.len())
        };
        SourceSpan {
            start: start as u32,
            end: end as u32,
        }
    }

    pub fn raw(&self, child: Child) -> &str {
        let span = self.bytes(child);
        &self.text[span.start as usize..span.end as usize]
    }

    /// The tokens of a child without what separates them.
    pub fn joined(&self, child: Child) -> String {
        let (lo, hi) = match child {
            Child::Node(i) => (
                self.tree.nodes[i].start as usize,
                self.tree.nodes[i].end as usize,
            ),
            Child::Token(i) => (i, i + 1),
        };
        self.tree.tokens[lo..hi].iter().map(|t| t.text).collect()
    }

    /// The parser stores subtrees contiguously in closing order. Stepping
    /// backwards from each direct child jumps over all of its descendants.
    pub fn children(&self, i: usize) -> Vec<Child> {
        let node = self.tree.nodes[i];
        let mut children = Vec::new();
        let mut right = (node.end as usize).min(self.tree.tokens.len());
        let mut cursor = i;
        while cursor > node.first as usize {
            let child = self.tree.nodes[cursor - 1];
            children.extend((child.end as usize..right).rev().map(Child::Token));
            children.push(Child::Node(cursor - 1));
            right = child.start as usize;
            cursor = child.first as usize;
        }
        children.extend((node.start as usize..right).rev().map(Child::Token));
        children.reverse();
        children
    }
}

pub(super) fn unquote(raw: &str) -> String {
    if raw.len() < 2
        || !raw.starts_with(['\'', '"'])
        || raw.as_bytes().last() != raw.as_bytes().first()
    {
        return raw.to_owned();
    }
    let mut chars = raw[1..raw.len() - 1].chars().peekable();
    let mut text = String::with_capacity(raw.len() - 2);
    while let Some(c) = chars.next() {
        if c == '\\' {
            let escaped = match chars.peek() {
                Some('b') => '\u{8}',
                Some('f') => '\u{c}',
                Some('t') => '\t',
                Some('n') => '\n',
                Some('r') => '\r',
                Some(c @ ('"' | '\'' | '\\')) => *c,
                _ => {
                    text.push(c);
                    continue;
                }
            };
            chars.next();
            text.push(escaped)
        } else {
            text.push(c)
        }
    }
    text
}

pub(super) fn comment(text: &str) -> String {
    let stripped = text.replacen("/*", "", 1);
    let trim = |c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c);
    let text = stripped.trim_start_matches(trim);
    let text = text.strip_suffix("*/").unwrap_or(text);
    if !text.contains('\n') {
        return text.to_owned();
    }
    text.replace("\r\n", "\n")
        .split('\n')
        .map(|s| {
            let line = s.trim_start_matches(trim);
            line.strip_prefix("* ")
                .or_else(|| line.strip_prefix('*'))
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}
