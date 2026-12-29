//! Construct source records from a syntax tree. Linking and
//! derived values have separate phases. Any reported issue means construction
//! is partial and the records must not enter a semantic session.

mod expressions;
mod finish;
mod hand;
pub(crate) mod path;
use hand as bindings;
#[doc(hidden)]
pub use hand::{reference_route, ReferenceRoute};
pub use path::QualifiedPath;
mod records;
mod references;
mod tree;

use crate::{Kind, KINDS};
use bindings::{lookup as rule, Mode, Op, Rule, Step};
pub use records::*;
pub use sysml_model::Field;
use sysml_syntax::{parse_full, Error, SyntaxTree};
use tree::{Child, Source};

/// The source of a relationship whose source follows its containing element.
#[doc(hidden)]
pub fn source_owner(kind: Kind) -> Option<Kind> {
    bindings::source_owner(kind)
}

/// The effective name of a conjugated port follows its original port.
pub(crate) fn conjugate_name(owner: Kind, declared: Option<&str>) -> Option<String> {
    declared
        .filter(|_| owner.is_a(Kind::PortDefinition))
        .map(|name| format!("~{name}"))
}

/// A Function can leave the result unnamed. Other return memberships
/// take the conventional result name in the absence of a declaration.
pub(crate) fn return_member_name(owner: Option<Kind>) -> Option<&'static str> {
    (owner != Some(Kind::Function)).then_some("result")
}

#[doc(hidden)]
pub fn stored_end(kind: Kind, side: Field) -> Option<(Field, Kind)> {
    match side {
        Field::Source => bindings::source_end(kind),
        Field::Target => bindings::target_end(kind),
        _ => None,
    }
}

/// The kind selected from the first owned related element of a membership.
#[doc(hidden)]
pub fn target_member(kind: Kind) -> Option<Kind> {
    bindings::target_member(kind)
}

pub fn build(entry: &str, bytes: &[u8]) -> Result<Build, Error> {
    let syntax = parse_full(entry, bytes)?;
    build_tree(entry, bytes, &syntax)
}

/// The tree must come from parse_full(entry, bytes) and remain unmodified.
/// Restrict this entry to the engine's loader so the two cannot be mixed.
pub(crate) fn build_tree(entry: &str, bytes: &[u8], tree: &SyntaxTree<'_>) -> Result<Build, Error> {
    let source = Source {
        entry,
        text: std::str::from_utf8(bytes).map_err(|e| Error("encoding", e.valid_up_to()))?,
        tree,
    };
    Ok(Walk {
        source,
        owners: vec![None; KINDS.len()],
        out: Build::default(),
    }
    .run())
}

struct Walk<'a> {
    source: Source<'a>,
    owners: Vec<Option<Id>>,
    out: Build,
}

struct Frame {
    label: &'static str,
    span: SourceSpan,
    rule: &'static Rule,
    element: Option<Id>,
    restore: Option<(Kind, Option<Id>)>,
    delegated: Option<Id>,
    deferred: Vec<(Field, String, Mode)>,
    children: Vec<Child>,
    /// Punctuation of the steps that occurs among the children.
    present: Vec<&'static str>,
    cursor: usize,
    expression: Option<expressions::Expression>,
}

impl Frame {
    fn delegates(&self) -> bool {
        matches!(
            self.rule.op,
            Op::Delegate | Op::Primary | Op::Operator | Op::Rewrite
        )
    }
}

impl Walk<'_> {
    fn run(mut self) -> Build {
        let root = self.source.tree.nodes.len() - 1;
        let mut stack = Vec::new();
        if let Some(frame) = self.open(root, None, None) {
            stack.push(frame);
        }
        while let Some(frame) = stack.last_mut() {
            if let Some(child) = frame.children.get(frame.cursor).copied() {
                frame.cursor += 1;
                match child {
                    Child::Node(i) => {
                        // ImportDeclaration constructs the relationship before its body,
                        // ActionTargetSuccession the usage. Keep the surrounding
                        // element as the delegate's caller.
                        let body = ["RelationshipBody", "UsageBody"];
                        let owner = if body.contains(&self.source.label(child)) {
                            frame.delegated.or(frame.element)
                        } else {
                            frame.element
                        };
                        if let Some(nested) = self.open(i, owner, Some(frame.label)) {
                            stack.push(nested);
                        } else {
                            self.apply(frame, None);
                        }
                    }
                    Child::Token(_) => self.apply(frame, frame.element),
                }
            } else {
                let frame = stack.pop().unwrap();
                let built = self.close(frame);
                if let Some(parent) = stack.last_mut() {
                    self.apply(parent, built);
                } else {
                    self.out.root = built;
                }
            }
        }
        self.out
    }

    fn issue(&mut self, frame: &Frame, reason: &'static str) {
        self.out.issues.push(BuildIssue {
            span: frame.span,
            rule: frame.label,
            reason,
        });
    }

    fn open(&mut self, index: usize, owner: Option<Id>, parent: Option<&str>) -> Option<Frame> {
        let node = self.source.tree.nodes[index];
        let label = self.source.tree.label(node);
        let span = self.source.bytes(Child::Node(index));
        let Some(rule) = rule(self.source.entry, node.rule_index(), label) else {
            self.out.issues.push(BuildIssue {
                span,
                rule: label,
                reason: "missing instruction",
            });
            return None;
        };
        // EffectBehaviorUsage delegates to an explicitly empty action
        // in "do then". Visit its zero-width child (SysML 8.2.2.18.3).
        if !rule.zero_width && span.start == span.end && label != "EffectBehaviorUsage" {
            return None;
        }
        let children = self.source.children(index);
        let groups = rule.steps.iter().flat_map(|s| s.group).copied();
        let present = groups
            .filter(|&lit| children.iter().any(|&c| self.source.label(c) == lit))
            .collect();
        let mut frame = Frame {
            label,
            span,
            rule,
            element: owner,
            restore: None,
            delegated: None,
            deferred: Vec::new(),
            children,
            present,
            cursor: 0,
            expression: None,
        };
        match rule.op {
            Op::Create(kind) => {
                // The table shares one production with EntryTransitionMember
                // (TargetSuccession). Only TransitionSuccessionMember owns a
                // KerML Succession (SysML 8.2.2.18.3).
                let kind = match (label, parent) {
                    ("TransitionSuccession", Some("TransitionSuccessionMember")) => {
                        Kind::Succession
                    }
                    _ => kind,
                };
                let id = self.out.create(kind, span);
                frame.element = Some(id);
                frame.restore = Some((kind, self.owners[kind as usize].replace(id)));
            }
            Op::Fragment(kind) => {
                if !owner.is_some_and(|id| self.out[id].kind.is_a(kind)) {
                    frame.element = self.owners[kind as usize].or(owner);
                }
            }
            Op::Operator | Op::Primary | Op::Rewrite => self.expression(&mut frame),
            _ => {}
        }
        if let Some(id) = frame.element {
            if frame.rule.chain {
                self.chains(&frame, id, parent)
            }
            if !frame.rule.refs.is_empty() {
                self.record_names(&frame, id)
            }
        }
        Some(frame)
    }

    fn close(&mut self, frame: Frame) -> Option<Id> {
        if let Some((kind, previous)) = frame.restore {
            self.owners[kind as usize] = previous;
        }
        let target = frame.delegated.or(frame.element)?;
        if let Some(expr) = frame.expression {
            expr.finish(&mut self.out, target, frame.span);
            return Some(target);
        }
        for (field, text, mode) in frame.deferred {
            self.out.scalar(target, field, text, mode)
        }
        for action in frame.rule.actions {
            if action.guard.is_none() {
                self.out
                    .scalar(target, action.field, action.value.into(), Mode::Set)
            }
        }
        if frame.rule.result {
            self.out.result(target, frame.span);
        }
        Some(target)
    }

    fn select(&self, frame: &Frame, child: &str) -> Option<&'static Step> {
        let mut options = frame.rule.steps.iter().filter(|s| {
            if s.name && s.child == "NAME" {
                if let Child::Token(i) = frame.children[frame.cursor - 1] {
                    return self.source.tree.tokens[i].is_name(self.source.entry);
                }
            }
            s.child == child
        });
        let first = options.next()?;
        if options.clone().all(|other| other.field == first.field) {
            return Some(first);
        }
        // Repeated bindings of one symbol are disambiguated by the adjacent
        // punctuation, then by position among equivalent occurrences.
        let pos = frame.cursor - 1;
        let children = &frame.children;
        let labels = |n: usize| children.get(n).map(|&c| self.source.label(c));
        let rank = |step: &Step| {
            let present = step.group.iter().all(|lit| frame.present.contains(lit));
            let adjacent = step.group.iter().all(|&lit| {
                labels(pos.wrapping_sub(1)) == Some(lit) || labels(pos + 1) == Some(lit)
            });
            (
                present,
                adjacent,
                if present { step.group.len() } else { 0 },
            )
        };
        let pool = std::iter::once(first).chain(options);
        let best = pool.clone().map(rank).max().unwrap();
        let ordinal = children[..pos]
            .iter()
            .filter(|&&c| self.source.label(c) == child)
            .take(frame.rule.steps.len())
            .count();
        let mut matching = pool.filter(|s| rank(s) == best);
        matching.clone().nth(ordinal).or_else(|| matching.next())
    }

    fn apply(&mut self, frame: &mut Frame, built: Option<Id>) {
        if frame.expression.is_some() {
            self.expression_child(frame, built);
            return;
        }
        let nested = built.filter(|id| Some(*id) != frame.element);
        if frame.delegates() && nested.is_some() {
            frame.delegated = nested;
        }
        let Some(owner) = frame.element else { return };
        let child = frame.children[frame.cursor - 1];
        let label = self.source.label(child);
        let Some(step) = self.select(frame, label) else {
            for action in frame.rule.actions {
                if action.guard == Some(label) {
                    self.out
                        .scalar(owner, action.field, action.value.into(), Mode::Set);
                }
            }
            return;
        };
        let leaf = match child {
            Child::Token(_) => true,
            Child::Node(i) => {
                let n = self.source.tree.nodes[i];
                n.first as usize == i && n.start == n.end
            }
        };
        if step.name || (nested.is_none() && (leaf || step.keyword || step.datatype)) {
            let mut text = tree::unquote(self.source.raw(child));
            if step.field == Field::Body
                && (self.out[owner].kind.is_a(Kind::Comment)
                    || self.out[owner].kind.is_a(Kind::TextualRepresentation))
            {
                text = tree::comment(&text);
            }
            // White space and notes can separate the tokens of a real number.
            if self.out[owner].kind == Kind::LiteralRational && step.field == Field::Value {
                text = self.source.joined(child);
            }
            if frame.delegates() {
                frame.deferred.push((step.field, text, step.mode));
            } else {
                self.out.scalar(owner, step.field, text, step.mode);
            }
        } else if let Some(child) = nested {
            if step.owns {
                self.out
                    .bind(owner, Field::OwnedRelatedElement, child, Mode::Append);
            }
            self.out.bind(owner, step.field, child, step.mode);
        }
    }
}

// SysML 7.6.3, first condition. Usage ends have a default of any kind.
pub(crate) fn default_multiplicity_kind(kind: Kind) -> bool {
    (kind.is_a(Kind::AttributeUsage) || kind.is_a(Kind::ItemUsage) || kind.is_a(Kind::PortUsage))
        && !kind.is_a(Kind::ConnectionUsage)
}

// SysML 7.6.3, third condition. No "explicit owned subsettings or owned
// redefinitions", so any explicit subsetting suppresses the default.
pub(crate) fn suppresses_default_multiplicity(kind: Kind) -> bool {
    kind.is_a(Kind::Subsetting)
}
