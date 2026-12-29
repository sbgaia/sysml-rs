use super::bindings::{lookup as rule, ChainEnd, Mode, Op};
use super::tree::Child;
use super::{Field, Frame, Id, Reference, Walk};
use crate::Kind;

impl Walk<'_> {
    // Only significant tokens determine the shape of the chain. Source
    // spelling between names can include whitespace and skipped notes.
    fn joined_by_dot(&self, left: Child, right: Child) -> bool {
        let (Child::Node(a), Child::Node(b)) = (left, right) else {
            return false;
        };
        let tree = self.source.tree;
        let dot = tree.nodes[a].end;
        dot + 1 == tree.nodes[b].start && tree.tokens[dot as usize].kind == "DOT"
    }

    fn names(&self, frame: &Frame) -> Vec<SourceName> {
        let mut names = Vec::new();
        let mut todo = Vec::new();
        for child in frame.children.iter().copied().rev() {
            if frame.rule.endpoints.is_empty()
                || frame.rule.endpoints.contains(&self.source.label(child))
            {
                todo.push((child, true));
            }
        }
        let mut comma = false;
        while let Some((child, direct)) = todo.pop() {
            let label = self.source.label(child);
            match child {
                Child::Token(_) => comma = label == ",",
                Child::Node(_) if label == "QualifiedName" => {
                    let dotted = names
                        .last()
                        .is_some_and(|last: &SourceName| self.joined_by_dot(last.child, child));
                    names.push(SourceName {
                        child,
                        comma,
                        dotted,
                    });
                    comma = false;
                }
                Child::Node(i) => {
                    if frame.rule.direct_name {
                        continue;
                    }
                    if !(direct && !frame.rule.endpoints.is_empty())
                        && rule(
                            self.source.entry,
                            self.source.tree.nodes[i].rule_index(),
                            label,
                        )
                        .is_some_and(|r| !r.refs.is_empty() || matches!(r.op, Op::Create(_)))
                    {
                        continue;
                    }
                    todo.extend(
                        self.source
                            .children(i)
                            .into_iter()
                            .rev()
                            .map(|x| (x, false)),
                    );
                }
            }
        }
        names
    }

    pub(super) fn record_names(&mut self, frame: &Frame, id: Id) {
        let refs = frame.rule.refs;
        let names = self.names(frame);
        if names.is_empty() && frame.rule.direct_name {
            return;
        }
        let mut groups = Vec::new();
        let mut repeat = false;
        for x in refs {
            if groups.last() == Some(&x.field) {
                repeat = true;
                continue;
            }
            if groups.contains(&x.field) {
                self.out.dropped_references += 1;
                self.issue(frame, "interleaved reference list");
                return;
            }
            groups.push(x.field);
        }
        let mut runs = Vec::<Vec<Child>>::new();
        for name in names {
            if runs.is_empty() || !(if repeat { name.comma } else { name.dotted }) {
                runs.push(Vec::new());
            }
            runs.last_mut().unwrap().push(name.child);
        }
        if groups.len() != runs.len() {
            self.out.dropped_references += 1;
            self.issue(frame, "reference count");
            return;
        }
        for (field, run) in groups.into_iter().zip(runs) {
            if !repeat && run.len() > 1 {
                continue;
            }
            let expected = refs.iter().find(|r| r.field == field).unwrap().expected;
            for child in run {
                self.out.references.push(Reference {
                    owner: id,
                    field,
                    expected,
                    span: self.source.bytes(child),
                    text: self.source.raw(child).into(),
                });
            }
        }
    }

    pub(super) fn chains(&mut self, frame: &Frame, id: Id, parent: Option<&str>) {
        let mut runs = Vec::<Vec<Child>>::new();
        for &child in &frame.children {
            if self.source.label(child) != "QualifiedName" {
                continue;
            }
            let follows = runs
                .last()
                .and_then(|r| r.last())
                .is_some_and(|&prev| self.joined_by_dot(prev, child));
            if !follows {
                runs.push(Vec::new())
            }
            runs.last_mut().unwrap().push(child);
        }
        let writers = frame.rule.chain_writers;
        let callers = frame.rule.chain_callers;
        let typed = runs.len() == writers.len()
            && (callers.is_empty()
                || parent.is_some_and(|name| {
                    callers.contains(&name)
                        || (self.source.entry == "kerml"
                            && frame.label == "GeneralType"
                            && name == "FeatureTyping")
                }));
        for (i, run) in runs.into_iter().enumerate() {
            let chain = match frame.rule.end {
                ChainEnd::Element => id,
                _ if run.len() < 2 => continue,
                _ => {
                    if self.out[id].kind == Kind::Membership {
                        self.out[id].kind = Kind::OwningMembership;
                    }
                    let chain = self.out.create(Kind::Feature, frame.span);
                    self.out
                        .bind(id, Field::OwnedRelatedElement, chain, Mode::Append);
                    if typed {
                        self.out.bind(id, writers[i], chain, Mode::Set)
                    }
                    chain
                }
            };
            for child in run {
                let relation = self.out.create(Kind::FeatureChaining, frame.span);
                self.out
                    .bind(chain, Field::OwnedRelationship, relation, Mode::Append);
                self.out.references.push(Reference {
                    owner: relation,
                    field: Field::ChainingFeature,
                    expected: Kind::Feature,
                    span: self.source.bytes(child),
                    text: self.source.raw(child).into(),
                });
            }
        }
    }
}

struct SourceName {
    child: Child,
    comma: bool,
    dotted: bool,
}
