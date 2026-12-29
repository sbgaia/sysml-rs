//! Expressions as text for a message, with the types that a user compares.
use super::{Checks, Error, Field, Handle, Kind, Result};
use sysml_semantics::builder::Value;

// Deeper operands are shown as dots.
pub(super) const DEPTH: u8 = 6;
pub(super) const HIDDEN: &str = "...";

// An operand that has its own brackets around it.
fn bare(operand: &str) -> &str {
    let inner = operand.strip_prefix('(').and_then(|o| o.strip_suffix(')'));
    inner.unwrap_or(operand)
}

impl Checks<'_> {
    /// An expression and the feature whose value it is.
    pub(super) fn formula(&self, expression: Handle) -> Result<String> {
        let b = self.batch;
        let text = self.operand(expression, DEPTH)?;
        let Some(edge) = b.parent(expression)? else {
            return Ok(text);
        };
        let holder = b.parent(edge)?;
        Ok(match (b.kind(edge)?, holder) {
            (Kind::FeatureValue, Some(feature)) => match self.typed_name(feature) {
                Ok(Some(name)) => format!("{name} = {text}"),
                Ok(None) | Err(open!()) => text,
                Err(error) => return Err(error),
            },
            _ => text,
        })
    }

    // What cannot be decided is shown as dots too.
    pub(super) fn operand(&self, h: Handle, depth: u8) -> Result<String> {
        match self.written(h, depth) {
            Err(open!()) => Ok(HIDDEN.into()),
            text => text,
        }
    }

    // In the order in which they are written.
    pub(super) fn operands(&self, h: Handle) -> Result<Vec<Handle>> {
        let b = self.batch;
        let mut operands = Vec::new();
        for edge in b.owned_relationships(h, Kind::ParameterMembership) {
            let parameter = b.node(edge)?.target;
            let value = parameter.and_then(|p| b.owned_relationships(p, Kind::FeatureValue).next());
            if let Some(value) = value {
                operands.extend(b.node(value)?.target);
            }
        }
        Ok(operands)
    }

    fn written(&self, h: Handle, depth: u8) -> Result<String> {
        let b = self.batch;
        if depth == 0 {
            return Ok(HIDDEN.into());
        }
        let kind = b.kind(h)?;
        if kind.is_a(Kind::LiteralExpression) {
            return Ok(self.literal(h).unwrap_or(HIDDEN).into());
        }
        if let Some(feature) = b.feature_referent(h)? {
            // A path shows the feature that it ends at.
            let end = b.feature_target(feature)?.unwrap_or(feature);
            return Ok(self.typed_name(end)?.unwrap_or(HIDDEN.into()));
        }
        if !kind.is_a(Kind::InvocationExpression) {
            return Ok(HIDDEN.into());
        }
        let mut arguments = Vec::new();
        for h in self.operands(h)? {
            arguments.push(self.operand(h, depth - 1)?);
        }
        let operator = b.scalar_text(h, Field::Operator);
        Ok(match (operator, arguments.as_slice()) {
            (Some("["), [number, unit]) => format!("{number} [{}]", bare(unit)),
            (Some(op), [one]) => format!("{op}{one}"),
            (Some(op), [left, right]) if depth == DEPTH => format!("{left} {op} {right}"),
            (Some(op), [left, right]) => format!("({left} {op} {right})"),
            _ => match b.instantiated_type(h)? {
                Some(called) => {
                    let name = self.names.effective_name(called)?.unwrap_or(HIDDEN);
                    let arguments: Vec<_> = arguments.iter().map(|a| bare(a)).collect();
                    format!("{name}({})", arguments.join(", "))
                }
                None => HIDDEN.into(),
            },
        })
    }

    fn literal(&self, h: Handle) -> Option<&str> {
        let details = self.batch.assignments_at(h)?;
        details.iter().find_map(|a| match &a.value {
            Value::Text(text) if a.field == Field::Value => Some(text.as_str()),
            _ => None,
        })
    }

    // Such as "mass (MassValue)" or "mm (LengthUnit)".
    fn typed_name(&self, feature: Handle) -> Result<Option<String>> {
        let name = match self.names.effective_short_name(feature)? {
            Some(name) if self.batch.in_library_source(feature)? => Some(name),
            _ => self.names.effective_name(feature)?,
        };
        let Some(name) = name else {
            return Ok(None);
        };
        let types = self.final_types(feature)?.unwrap_or_default();
        Ok(Some(match types.first() {
            Some(&t) => match self.names.effective_name(t)? {
                Some(of) => format!("{name} ({of})"),
                None => name.into(),
            },
            None => name.into(),
        }))
    }
}
