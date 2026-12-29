//! Diagnostics about operator argument types. Casts permit both widening
//! and narrowing. SysML interprets brackets as quantity construction.
use super::{known, Checks, Code, Error, Field, Handle, Kind, Result, Severity};
use std::collections::HashSet;

impl Checks<'_> {
    pub(super) fn operator_types(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        let (code, reference) = match b.scalar_text(h, Field::Operator) {
            Some("as") => (Code::OperatorExpressionCastConformance, None),
            Some("[") if b.documents()[self.source].source.entry == "kerml" => {
                return self.report(
                    h,
                    Code::OperatorExpressionBracketOperator,
                    Severity::Warning,
                    "If you intended to index a sequence, use '#(index)'.",
                );
            }
            Some("[") => {
                let Some(t) =
                    b.standard_target(&["MeasurementReferences", "TensorMeasurementReference"])?
                else {
                    return Ok(());
                };
                if !b.kind(t)?.is_a(Kind::Type) {
                    return Ok(());
                }
                (Code::OperatorExpressionQuantity, Some(t))
            }
            _ => return Ok(()),
        };

        let pending = "The operator's argument or result types are unresolved.";
        let Some(arguments) = known(b.arguments(h))? else {
            return self.undecided(h, code, pending);
        };
        let (mark, checked, message) = match (reference, arguments.as_slice()) {
            (Some(t), [_, unit, ..]) => (
                *unit,
                self.measurement_reference(*unit, t),
                "A quantity requires a measurement reference inside the brackets.",
            ),
            (None, [operand, ..]) => (
                h,
                self.result_types(h)
                    .and_then(|cast| self.related_types(&self.result_types(*operand)?, &cast)),
                "The operand and cast target have unrelated types.",
            ),
            _ => return Ok(()),
        };
        match known(checked)? {
            Some(true) => Ok(()),
            Some(false) => self.report(mark, code, Severity::Warning, message),
            None => self.undecided(mark, code, pending),
        }
    }

    fn result_types(&self, expression: Handle) -> Result<Vec<Handle>> {
        let b = self.batch;
        let result = b.effective_result(expression)?.ok_or(Error::Pending)?;
        self.final_types(result)?
            .filter(|types| !types.is_empty())
            .ok_or(Error::Pending)
    }

    /// Whether a type of one list and one of the other conform in either direction.
    /// Only without such a pair does an open one leave the answer open.
    pub(super) fn related_types(&self, types: &[Handle], others: &[Handle]) -> Result<bool> {
        let mut pending = false;
        for &source in types {
            for &t in others {
                for (specific, general) in [(source, t), (t, source)] {
                    if specific == general {
                        return Ok(true);
                    }
                    match known(self.batch.specializes_type(specific, general))? {
                        Some(true) => return Ok(true),
                        Some(false) => (),
                        None => pending = true,
                    }
                }
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }

    // Compound units may have a generic operator result. In that case,
    // a measurement reference supplied by an operand is sufficient.
    fn measurement_reference(&self, unit: Handle, reference: Handle) -> Result<bool> {
        let b = self.batch;
        let mut seen = HashSet::new();
        let mut todo = vec![unit];
        let mut pending = false;
        while let Some(expr) = todo.pop() {
            if !seen.insert(expr) {
                continue;
            }
            let Some(types) = known(self.result_types(expr))? else {
                pending = true;
                continue;
            };
            let mut general = false;
            for t in types {
                match known(b.specializes_type(t, reference))? {
                    Some(true) => return Ok(true),
                    Some(false) => (),
                    None => pending = true,
                }
                general |= b.specializes(reference, t)?;
            }
            if general && b.kind(expr)?.is_a(Kind::OperatorExpression) {
                match known(b.arguments(expr))? {
                    Some(args) => todo.extend(args),
                    None => pending = true,
                }
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }
}
