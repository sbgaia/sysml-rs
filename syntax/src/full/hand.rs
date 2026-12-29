//! Recursive descent for both languages. The nodes of the tree are in
//! postorder. A miss discards the entire attempt before recovery.
use super::{Error, Expectations, SyntaxNode, Token, HAND_LABELS, MAX_NODES, MAX_TOKENS};
use std::collections::HashMap;
use std::sync::OnceLock;

mod behavior;
mod expression;
mod kerml;
mod namespace;
mod sysml;
#[cfg(test)]
mod tests;

type Parsed = Option<()>;

#[derive(Clone, Copy)]
pub(super) enum Expected {
    Token(&'static str),
    Operand,
}

struct Rules {
    by_name: HashMap<&'static str, u16>,
    // A single literal can pass through every level. Resolve these labels once.
    levels: [u16; expression::LEVELS.len()],
}

#[derive(Clone, Copy)]
struct Mark {
    pos: usize,
    first: usize,
}

struct Parser<'t, 's> {
    tokens: &'t [Token<'s>],
    rules: &'static Rules,
    sysml: bool,
    pos: usize,
    farthest: usize,
    nodes: Vec<SyntaxNode>,
    depth: usize,
    depth_limit: usize,
    exhausted_depth: bool,
    expected: Option<Expected>,
    fuel: usize,
}

/// `budget` is lowered by the steps taken.
pub(super) fn recognize(
    sysml: bool,
    tokens: &[Token<'_>],
    len: usize,
    trace: Option<&mut Expectations>,
    budget: &mut u32,
) -> Result<Vec<SyntaxNode>, Error> {
    if let Some(t) = tokens.get(MAX_TOKENS) {
        return Err(Error("syntax token limit", t.byte));
    }
    let mut fuel = *budget as usize;
    let mut result = attempt(sysml, tokens, 32, &mut fuel);
    // Keep ordinary files on the caller's stack. Retry only actual nesting
    // overflow. All attempts spend the same finite budget. Reserve stack
    // space geometrically so moderately nested files need a smaller stack.
    for limit in [2048, 16384] {
        if !matches!(result, Err(Failure { depth: true, .. })) || fuel == 0 {
            break;
        }
        result = std::thread::scope(|scope| {
            let builder = std::thread::Builder::new().stack_size(limit * 32 * 1024);
            match builder.spawn_scoped(scope, || attempt(sysml, tokens, limit, &mut fuel)) {
                Ok(thread) => thread
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e)),
                Err(_) => result,
            }
        });
    }
    *budget = fuel as u32;
    result.map_err(|failed| {
        if let Some(trace) = trace {
            trace.expected = failed.expected;
        }
        let message = if failed.depth || fuel == 0 {
            "syntax work limit"
        } else {
            "syntax"
        };
        Error(message, tokens.get(failed.at).map_or(len, |t| t.byte))
    })
}

struct Failure {
    at: usize,
    expected: Option<Expected>,
    depth: bool,
}

fn attempt(
    sysml: bool,
    tokens: &[Token<'_>],
    depth_limit: usize,
    fuel: &mut usize,
) -> Result<Vec<SyntaxNode>, Failure> {
    static RULES: OnceLock<Rules> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let by_name: HashMap<_, _> = HAND_LABELS
            .iter()
            .enumerate()
            .map(|(i, &name)| (name, i as u16))
            .collect();
        Rules {
            levels: expression::LEVELS.map(|name| by_name[name]),
            by_name,
        }
    });
    let mut p = Parser {
        tokens,
        rules,
        sysml,
        pos: 0,
        farthest: 0,
        nodes: Vec::new(),
        depth: 0,
        depth_limit,
        exhausted_depth: false,
        expected: None,
        fuel: *fuel,
    };
    let ok = p.root();
    *fuel = p.fuel;
    if ok.is_some() && !p.exhausted_depth && p.fuel != 0 {
        Ok(p.nodes)
    } else {
        Err(Failure {
            at: p.farthest,
            expected: p.expected,
            depth: p.exhausted_depth,
        })
    }
}

impl<'s> Parser<'_, 's> {
    fn root(&mut self) -> Parsed {
        let start = self.mark();
        while self.pos < self.tokens.len() {
            let before = self.pos;
            self.namespace_member()?;
            if self.pos <= before {
                return None;
            }
        }
        self.pos += 1;
        self.finish(
            start,
            if self.sysml {
                "RootNamespace"
            } else {
                "KermlRootNamespace"
            },
        )
    }

    fn peek(&self) -> &'s str {
        self.nth(0)
    }

    fn nth(&self, offset: usize) -> &'s str {
        self.tokens.get(self.pos + offset).map_or("", |t| t.text)
    }

    fn kind(&self) -> &'static str {
        self.tokens.get(self.pos).map_or("EOF", |t| t.kind)
    }

    fn at_name(&self) -> bool {
        self.tokens
            .get(self.pos)
            .is_some_and(|t| crate::words::is_name(self.sysml, t))
    }

    fn bump(&mut self) -> Parsed {
        if self.pos >= self.tokens.len() {
            return None;
        }
        self.fuel = self.fuel.checked_sub(1)?;
        self.pos += 1;
        if self.pos > self.farthest {
            self.farthest = self.pos;
            self.expected = None;
        }
        Some(())
    }

    fn eat(&mut self, text: &str) -> bool {
        self.peek() == text && self.bump().is_some()
    }

    fn expect(&mut self, text: &str) -> Parsed {
        if self.eat(text) {
            return Some(());
        }
        if self.pos == self.farthest {
            self.expected = crate::words::spelling(text).map(Expected::Token);
        }
        None
    }

    fn mark(&self) -> Mark {
        Mark {
            pos: self.pos,
            first: self.nodes.len(),
        }
    }

    fn reset(&mut self, mark: Mark) {
        self.pos = mark.pos;
        self.nodes.truncate(mark.first);
    }

    fn finish(&mut self, mark: Mark, label: &'static str) -> Parsed {
        self.finish_rule(mark, *self.rules.by_name.get(label)?)
    }

    fn finish_rule(&mut self, mark: Mark, rule: u16) -> Parsed {
        self.fuel = self.fuel.checked_sub(1)?;
        if self.nodes.len() >= MAX_NODES {
            return None;
        }
        self.nodes.push(SyntaxNode {
            rule,
            start: mark.pos as u32,
            end: self.pos as u32,
            first: mark.first as u32,
        });
        Some(())
    }

    fn nested(&mut self, parse: impl FnOnce(&mut Self) -> Parsed) -> Parsed {
        if self.depth >= self.depth_limit {
            self.exhausted_depth = true;
            return None;
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }
}
