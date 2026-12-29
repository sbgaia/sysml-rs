use super::Field;
use crate::Kind;
use sysml_model::{containment_alias, scalar, Mode, Scalar};
pub use sysml_model::{Assignment, BuildRecord, Id, SourceSpan, Value};

// Keep the binary64 conversion identical for source literals and JSON.
// A nonzero significand must not round all the way to zero.
#[doc(hidden)]
pub fn representable_real(text: &str) -> bool {
    text.parse::<f64>().is_ok_and(|value| {
        value.is_finite()
            && (value != 0.0
                || !text
                    .split(['e', 'E'])
                    .next()
                    .is_some_and(|s| s.bytes().any(|b| matches!(b, b'1'..=b'9'))))
    })
}

#[derive(Debug)]
pub struct Reference {
    pub owner: Id,
    pub field: Field,
    pub expected: Kind,
    pub span: SourceSpan,
    pub text: String,
}

#[derive(Debug)]
pub struct BuildIssue {
    pub rule: &'static str,
    pub span: SourceSpan,
    pub reason: &'static str,
}

/// Result of source construction, before linking, completion and validation.
/// Every ID is local to this source in creation order. Fields record the
/// builder's assignments, including containment, before derived reads.
#[derive(Debug, Default)]
pub struct Build {
    pub(super) finished: bool,
    pub nodes: Vec<BuildRecord>,
    pub references: Vec<Reference>,
    /// Reference groups rejected during construction. A chain represented
    /// by separate typed links does not count as a dropped reference.
    pub dropped_references: usize,
    /// What could not be constructed. Read these before the records.
    pub issues: Vec<BuildIssue>,
    pub root: Option<Id>,
}

impl std::ops::Index<Id> for Build {
    type Output = BuildRecord;
    fn index(&self, id: Id) -> &Self::Output {
        &self.nodes[id.0 as usize]
    }
}

impl std::ops::IndexMut<Id> for Build {
    fn index_mut(&mut self, id: Id) -> &mut Self::Output {
        &mut self.nodes[id.0 as usize]
    }
}

impl Build {
    // The cached records already include defaults and projected ends.
    pub(crate) fn from_cache(
        root: Id,
        nodes: Vec<BuildRecord>,
        references: Vec<Reference>,
        dropped_references: usize,
    ) -> Self {
        Self {
            finished: true,
            nodes,
            references,
            dropped_references,
            issues: Vec::new(),
            root: Some(root),
        }
    }

    pub(super) fn create(&mut self, kind: Kind, span: SourceSpan) -> Id {
        let id = Id(self.nodes.len() as u32);
        let mut node = BuildRecord {
            kind,
            span,
            owner: None,
            values: Vec::new(),
        };
        match kind {
            Kind::EnumerationDefinition => {
                node.set(Field::IsVariation, Value::Flag(true), Mode::Set)
            }
            Kind::FramedConcernMembership => {
                node.set(Field::Kind, Value::Text("requirement".into()), Mode::Set)
            }
            k if k.is_a(Kind::Expose) => node.set(Field::IsImportAll, Value::Flag(true), Mode::Set),
            _ => {}
        }
        self.nodes.push(node);
        id
    }

    pub(super) fn scalar(&mut self, id: Id, field: Field, text: String, mode: Mode) {
        let kind = self[id].kind;
        let failure = BuildIssue {
            rule: field.name(),
            span: self[id].span,
            reason: "unsupported scalar assignment",
        };
        let Some(ty) = scalar(kind, field) else {
            self.issues.push(failure);
            return;
        };
        // Preserve the full decimal spelling. Lexical conversion to an
        // integer of fixed width would lose precision on valid input.
        let value = match ty {
            Scalar::Flag | Scalar::Redirect(..) => {
                let flag = match (mode, text.as_str()) {
                    (Mode::Flag, _) | (Mode::Set, "true") => true,
                    (Mode::Set, "false") => false,
                    _ => {
                        self.issues.push(failure);
                        return;
                    }
                };
                if let Scalar::Redirect(target, invert) = ty {
                    self[id].set(target, Value::Flag(flag ^ invert), Mode::Set);
                    return;
                }
                Value::Flag(flag)
            }
            Scalar::TextList if mode == Mode::Append => Value::Text(text),
            _ if mode != Mode::Set => {
                self.issues.push(failure);
                return;
            }
            Scalar::Enum(literals) if literals.contains(&text.as_str()) => Value::Text(text),
            Scalar::Integer if !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit()) => {
                Value::Text(text)
            }
            Scalar::Real if representable_real(&text) => Value::Text(text),
            Scalar::Text => Value::Text(text),
            _ => {
                self.issues.push(failure);
                return;
            }
        };
        match field {
            Field::PortionKind => self[id].set(Field::IsPortion, Value::Flag(true), Mode::Set),
            Field::IsConstant if !kind.is_a(Kind::Usage) && value == Value::Flag(true) => {
                self[id].set(Field::IsVariable, Value::Flag(true), Mode::Set)
            }
            _ => {}
        }
        self[id].set(field, value, mode);
    }

    pub(super) fn bind(&mut self, owner: Id, field: Field, child: Id, mode: Mode) {
        let containment = match field {
            Field::OwnedRelationship | Field::OwnedRelatedElement => Some(field),
            _ if containment_alias(self[owner].kind, field) => Some(Field::OwnedRelatedElement),
            _ => None,
        };
        let Some(side) = containment else {
            // A feature chain may be assigned through a Specialization end
            // that a more specific metaclass stores under its own name.
            let kind = self[owner].kind;
            let route = match field {
                Field::General if kind.is_a(Kind::Specialization) => {
                    super::bindings::target_end(kind)
                }
                Field::Specific if kind.is_a(Kind::Specialization) => {
                    super::bindings::source_end(kind)
                }
                _ => None,
            };
            let field = if let Some((stored, expected)) = route {
                if !self[child].kind.is_a(expected) {
                    self.issues.push(BuildIssue {
                        rule: field.name(),
                        span: self[owner].span,
                        reason: "invalid specialization end",
                    });
                    return;
                }
                stored
            } else {
                field
            };
            self[owner].set(field, Value::Element(child), mode);
            return;
        };
        let related = side == Field::OwnedRelatedElement;
        if !self[if related { owner } else { child }]
            .kind
            .is_a(Kind::Relationship)
        {
            self.issues.push(BuildIssue {
                rule: field.name(),
                span: self[owner].span,
                reason: "invalid containment",
            });
            return;
        }
        if self[child].owner == Some(owner) {
            return;
        }
        if let Some(previous) = self[child].owner {
            self[previous].values.retain(|v| {
                v.value != Value::Element(child)
                    || !matches!(
                        v.field,
                        Field::OwnedRelatedElement | Field::OwnedRelationship
                    )
            });
        }
        if matches!(mode, Mode::Set) && side == field {
            let replaced = self[owner].elements(side).collect::<Vec<_>>();
            for id in replaced {
                self[id].owner = None;
            }
        }
        self[child].owner = Some(owner);
        self[owner].set(
            side,
            Value::Element(child),
            if side == field { mode } else { Mode::Append },
        );
    }

    pub(super) fn result(&mut self, expression: Id, span: SourceSpan) {
        if !self[expression]
            .elements(Field::OwnedRelationship)
            .any(|id| self[id].kind == Kind::ReturnParameterMembership)
        {
            let member = self.create(Kind::ReturnParameterMembership, span);
            let result = self.create(Kind::Feature, span);
            self.scalar(result, Field::Direction, "out".into(), Mode::Set);
            self.bind(expression, Field::OwnedRelationship, member, Mode::Append);
            self.bind(member, Field::OwnedRelatedElement, result, Mode::Append);
        }
    }
}

/// The digits of a decimal number without zeros around them, and the power of
/// ten to multiply them with. Two texts of one number have the same.
#[doc(hidden)]
pub fn digits(text: &str) -> Option<(String, i32)> {
    let (number, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let digits = format!("{whole}{fraction}");
    let kept = digits.trim_end_matches('0');
    let zeros = digits.len() - kept.len();
    let kept = kept.trim_start_matches(['-', '0']);
    if kept.is_empty() {
        return Some(("0".into(), 0));
    }
    let shift = i64::try_from(zeros).ok()? - i64::try_from(fraction.len()).ok()?;
    let power = exponent.parse::<i64>().ok()?.checked_add(shift)?;
    let sign = if text.starts_with('-') { "-" } else { "" };
    Some((format!("{sign}{kept}"), i32::try_from(power).ok()?))
}
