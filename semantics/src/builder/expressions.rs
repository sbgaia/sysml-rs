//! Expression-specific construction. The general walker visits operands in
//! source order. The continuation records when to create the parameter layer.
use super::bindings::{operator, rewrite, role, suffix, Mode, Op, Operator, Role, Suffix};
use super::tree::Child;
use super::{Build, Field, Frame, Id, Reference, SourceSpan, Walk};
use crate::Kind;

#[derive(Clone, Copy)]
enum Shape {
    Binary(Operator),
    Rewrite,
    Suffix(Suffix),
}

pub(super) struct Expression {
    shape: Shape,
    inputs: Vec<Id>,
    first: Option<Id>,
}

impl Expression {
    fn new(shape: Shape) -> Self {
        Self {
            shape,
            inputs: Vec::new(),
            first: None,
        }
    }

    pub(super) fn finish(self, out: &mut Build, id: Id, span: SourceSpan) {
        if matches!(self.shape, Shape::Binary(_)) {
            return;
        }
        for input in self.inputs {
            out.input(id, input, span);
        }
        out.result(id, span);
        if matches!(self.shape, Shape::Suffix(Suffix { chain: true, .. })) {
            if let Some(first) = self.first {
                let feature = out.create(Kind::Feature, span);
                let membership = out.create(Kind::FeatureMembership, span);
                out.relate(first, membership, feature);
            }
        }
    }
}

impl Build {
    fn relate(&mut self, source: Id, relationship: Id, target: Id) {
        self.bind(source, Field::OwnedRelationship, relationship, Mode::Append);
        self.bind(
            relationship,
            Field::OwnedRelatedElement,
            target,
            Mode::Append,
        );
    }

    fn input(&mut self, expression: Id, operand: Id, span: SourceSpan) -> Id {
        let m = self.create(Kind::ParameterMembership, span);
        self.scalar(m, Field::Visibility, "private".into(), Mode::Set);
        let parameter = self.create(Kind::Feature, span);
        self.scalar(parameter, Field::Direction, "in".into(), Mode::Set);
        self.relate(expression, m, parameter);
        let value = self.create(Kind::FeatureValue, span);
        self.relate(parameter, value, operand);
        parameter
    }

    fn wrapped(&mut self, operand: Option<Id>, span: SourceSpan) -> Id {
        let reference = self.create(Kind::FeatureReferenceExpression, span);
        if let Some(target) = operand {
            let membership = self.create(Kind::FeatureMembership, span);
            self.relate(reference, membership, target);
        }
        self.result(reference, span);
        reference
    }
}

impl Walk<'_> {
    fn construct_expression(
        &mut self,
        frame: &mut Frame,
        kind: Kind,
        op: Option<&str>,
        span: SourceSpan,
    ) -> Id {
        let e = self.out.create(kind, span);
        if let Some(text) = op {
            self.out.scalar(e, Field::Operator, text.into(), Mode::Set);
        }
        let previous = self.owners[kind as usize].replace(e);
        frame.restore.get_or_insert((kind, previous));
        frame.element = Some(e);
        e
    }

    /// The access to the metadata of the element that the operand names.
    fn metadata(&mut self, name: Child, span: SourceSpan) -> Id {
        let access = self.out.create(Kind::MetadataAccessExpression, span);
        let membership = self.out.create(Kind::Membership, span);
        self.out.references.push(Reference {
            owner: membership,
            field: Field::MemberElement,
            expected: Kind::Element,
            span: self.source.bytes(name),
            text: self.source.raw(name).into(),
        });
        self.out
            .bind(access, Field::OwnedRelationship, membership, Mode::Append);
        access
    }

    fn binary(&mut self, frame: &mut Frame, next: usize, left: Option<Id>) {
        let Some((&token, &right)) = frame.children.get(next).zip(frame.children.get(next + 1))
        else {
            self.issue(frame, "incomplete binary expression");
            return;
        };
        let Some(op) = operator(self.source.entry, frame.label, self.source.label(token)) else {
            self.issue(frame, "unknown binary operator");
            return;
        };
        let span = SourceSpan {
            start: frame.span.start,
            end: self.source.bytes(right).end,
        };
        let id =
            self.construct_expression(frame, Kind::OperatorExpression, Some(op.spelling), span);
        let mut subject = left;
        if next == 0 {
            subject = Some(self.out.wrapped(None, span));
        } else if left.is_none() && op.metadata {
            subject = Some(self.metadata(frame.children[0], span));
        }
        if let Some(subject) = subject {
            self.out.input(id, subject, span);
            frame.cursor = next + 1;
        }
        frame.expression = Some(Expression::new(Shape::Binary(op)));
    }

    pub(super) fn expression(&mut self, frame: &mut Frame) {
        let entry = self.source.entry;
        let shape = match frame.rule.op {
            Op::Operator => {
                if frame.children.len() > 1 {
                    self.binary(frame, usize::from(frame.children.len() != 2), None);
                }
                return;
            }
            Op::Primary => {
                if frame.children.len() < 3 {
                    return;
                }
                let symbol = self.source.label(frame.children[1]);
                let Some(form) = frame.children[2..]
                    .iter()
                    .find_map(|&child| suffix(entry, symbol, self.source.label(child)))
                else {
                    return;
                };
                Shape::Suffix(form)
            }
            Op::Rewrite => {
                self.construct_expression(
                    frame,
                    Kind::OperatorExpression,
                    rewrite(entry, frame.label),
                    frame.span,
                );
                Shape::Rewrite
            }
            _ => return,
        };
        let mut inputs = Vec::new();
        for &child in &frame.children {
            if matches!(child, Child::Token(_)) {
                continue;
            }
            let mut item = child;
            match role(entry, frame.label, self.source.label(child)) {
                Some(Role::Result) => continue,
                Some(Role::Operator) => {
                    let symbol = self.source.raw(child);
                    if let Some(op) = operator(entry, frame.label, symbol) {
                        let id = frame.element.unwrap();
                        self.out
                            .scalar(id, Field::Operator, op.spelling.into(), Mode::Set);
                    } else {
                        self.issue(frame, "unknown unary operator")
                    }
                    continue;
                }
                Some(Role::Wrapper(depth)) => {
                    for _ in 0..depth {
                        let Child::Node(i) = item else { break };
                        let children = self.source.children(i);
                        let [node @ Child::Node(_)] = children.as_slice() else {
                            self.issue(frame, "invalid operand wrapper");
                            break;
                        };
                        item = *node
                    }
                }
                _ => {}
            }
            inputs.push(item);
        }
        frame.children = inputs;
        frame.expression = Some(Expression::new(shape));
    }

    pub(super) fn expression_child(&mut self, frame: &mut Frame, built: Option<Id>) {
        let child = frame.children[frame.cursor - 1];
        if matches!(child, Child::Token(_)) {
            return;
        }
        let nested = built.filter(|id| Some(*id) != frame.element);
        let expr = frame.expression.as_mut().unwrap();
        match expr.shape {
            Shape::Suffix(form) if frame.cursor == 1 => {
                let id = self.construct_expression(frame, form.kind, form.op, frame.span);
                let first = nested.map(|operand| self.out.input(id, operand, frame.span));
                frame.expression.as_mut().unwrap().first = first;
            }
            Shape::Binary(op) => {
                let id = frame.element.unwrap();
                let span = self.out[id].span;
                let lhs = frame.cursor == 1;
                if let Some(value) = nested {
                    if !lhs && op.member {
                        self.out
                            .bind(id, Field::OwnedRelationship, value, Mode::Append);
                    } else {
                        let input = if !lhs && op.wrapped {
                            self.out.wrapped(Some(value), span)
                        } else {
                            value
                        };
                        self.out.input(id, input, span);
                    }
                }
                if !lhs {
                    self.out.result(id, span);
                    if frame.cursor < frame.children.len() {
                        self.binary(frame, frame.cursor, Some(id));
                    }
                }
            }
            Shape::Rewrite | Shape::Suffix(_) => {
                let Some(value) = nested else { return };
                if matches!(
                    role(self.source.entry, frame.label, self.source.label(child)),
                    Some(Role::Tail)
                ) {
                    self.out.bind(
                        frame.element.unwrap(),
                        Field::OwnedRelationship,
                        value,
                        Mode::Append,
                    );
                } else {
                    expr.inputs.push(value);
                }
            }
        }
    }
}
