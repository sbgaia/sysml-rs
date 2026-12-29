//! Scalar quantity compatibility is separate from model-level evaluability.
use super::{formulas::DEPTH, Batch, Checks, Code, Field, Handle, Kind, Result, Severity};
use std::cell::RefCell;
use std::collections::HashSet;
use sysml_semantics::batch::evaluation::{kernel::QuantityFacts, QuantityIssue};

const LAST_UNIT: &str = ". A unit belongs only to the number or bracket right before it.";

/// Local to a worker within one immutable validation pass.
pub(super) struct Quantities<'a> {
    facts: QuantityFacts<'a>,
    /// Elements from which a complete search found no open name.
    closed: RefCell<HashSet<Handle>>,
}

impl<'a> Quantities<'a> {
    pub(super) fn new(batch: &'a Batch) -> Self {
        Self {
            facts: QuantityFacts::new(batch),
            closed: RefCell::default(),
        }
    }
}

impl Checks<'_> {
    // Whether a unit stands after the last part of a formula and could be meant
    // for all of it.
    fn last_part_has_unit(&self, expression: Handle) -> Result<bool> {
        let b = self.batch;
        let operator = |h| b.scalar_text(h, Field::Operator);
        let mut next = expression;
        while let (Some(op @ ("+" | "-" | "*" | "/")), &[left, right]) =
            (operator(next), self.operands(next)?.as_slice())
        {
            if operator(right) == Some("[") {
                return Ok(match op {
                    "/" => true,
                    "*" => !b.kind(left)?.is_a(Kind::LiteralExpression),
                    _ => self.quantities.facts.number_beside_quantity(next)? == Some(left),
                });
            }
            next = right;
        }
        Ok(false)
    }

    pub(super) fn unit_factors(&mut self, edge: Handle) -> Result<()> {
        let Some(field) = self.batch.owning_related_element(edge) else {
            return Ok(());
        };
        let Some(owner) = self.batch.owning_type(field)? else {
            return Ok(());
        };
        if self.batch.unit_dimension_mismatch(owner)? {
            self.error(
                field,
                Code::QuantityDimension,
                "The unit factors do not produce the declared quantity dimension.",
            )?;
        }
        Ok(())
    }

    pub(super) fn quantity(&mut self, expression: Handle) -> Result<()> {
        let Some(issue) = self.quantities.facts.validate_quantity(expression)? else {
            return self.number_beside_quantity(expression);
        };
        let (code, severity, message) = match issue {
            QuantityIssue::Dimension => (
                Code::QuantityDimension,
                Severity::Error,
                "The quantity dimensions disagree:",
            ),
            QuantityIssue::Kind => (
                Code::QuantityKind,
                Severity::Error,
                "The declared quantity kinds of the operands are incompatible:",
            ),
            QuantityIssue::Role => (
                Code::QuantityRole,
                Severity::Error,
                "This operation cannot use a point on a scale, such as a time instant, in this position.",
            ),
            QuantityIssue::UnknownDimension => (
                Code::QuantityDimension,
                Severity::Undecided,
                "An unresolved name leaves open the dimension of an operand, so the units cannot be compared.",
            ),
            QuantityIssue::UnknownRole => (
                Code::QuantityRole,
                Severity::Undecided,
                "An unresolved name leaves open whether an operand is a point on a scale or a difference.",
            ),
        };
        // A missing general can bring in the other kind.
        let (severity, message) = if issue == QuantityIssue::Kind && self.open_kind(expression)? {
            (
                Severity::Undecided,
                "An unresolved name leaves open the declared quantity kind of an operand.",
            )
        } else {
            (severity, message)
        };
        // A dimension or role that nothing declares leaves nothing to compare.
        if severity == Severity::Undecided && !self.rests_on_open_name(expression)? {
            return Ok(());
        }
        if severity == Severity::Error && issue != QuantityIssue::Role {
            let hint = match self.last_part_has_unit(expression)? {
                true if issue == QuantityIssue::Dimension => LAST_UNIT,
                _ => "",
            };
            let message = format!("{message} {}{hint}", self.formula(expression)?);
            return self.report(expression, code, severity, message);
        }
        self.report(expression, code, severity, message)
    }

    fn number_beside_quantity(&mut self, expression: Handle) -> Result<()> {
        let b = self.batch;
        // No other operator has such an operand. A call can name its function.
        if b.kind(expression)? == Kind::OperatorExpression
            && !matches!(
                b.scalar_text(expression, Field::Operator),
                Some("+" | "-" | "[")
            )
        {
            return Ok(());
        }
        let facts = &self.quantities.facts;
        let number = facts.number_beside_quantity(expression)?;
        let (operand, rule, state) = if let Some(number) = number {
            let rule = "A plain number and a quantity cannot be added or subtracted.";
            (number, rule, "has no unit")
        } else if let Some(quantity) = facts.quantity_with_second_unit(expression)? {
            (quantity, "Only a number takes a unit.", "has one already")
        } else {
            return Ok(());
        };
        if self.open_kind(expression)? {
            return Ok(());
        }
        let operand = self.operand(operand, DEPTH)?;
        let formula = self.formula(expression)?;
        let message = match self.last_part_has_unit(expression)? {
            true => format!("{operand} {state}: {formula}{LAST_UNIT}"),
            false => format!("{rule} {operand} {state}: {formula}"),
        };
        let code = Code::QuantityDimension;
        self.report(expression, code, Severity::Error, message)
    }

    // Whether a general is missing for a feature that the expression or a
    // value it takes refers to.
    fn open_kind(&self, expression: Handle) -> Result<bool> {
        let b = self.batch;
        let mut seen = HashSet::new();
        let mut todo = vec![expression];
        while let Some(h) = todo.pop() {
            if !seen.insert(h) || b.in_library_source(h)? {
                continue;
            }
            todo.extend(b.children(h)?);
            let Some(target) = b.node(h)?.target else {
                continue;
            };
            if b.kind(target)?.is_a(Kind::Type) && b.has_unknown_general(target)? {
                return Ok(true);
            }
            if b.kind(target)?.is_a(Kind::Feature) {
                todo.extend(b.owned_relationships(target, Kind::FeatureValue));
            }
        }
        Ok(false)
    }

    // Whether an open name lies in the expression, in what it refers to, or
    // in the generals and values of that. A value must fit its feature too.
    pub(super) fn rests_on_open_name(&self, expression: Handle) -> Result<bool> {
        let b = self.batch;
        if self.unresolved.is_empty() {
            return Ok(false);
        }
        let mut seen = HashSet::new();
        let mut todo = vec![expression];
        if let Some(edge) = b.parent(expression)? {
            if b.kind(edge)? == Kind::FeatureValue {
                todo.extend(b.parent(edge)?);
            }
        }
        let mut closed = self.quantities.closed.borrow_mut();
        while let Some(h) = todo.pop() {
            if closed.contains(&h) || !seen.insert(h) || b.in_library_source(h)? {
                continue;
            }
            if self.unresolved.contains_key(&h) || self.passed_names.contains_key(&h) {
                return Ok(true);
            }
            todo.extend(b.children(h)?);
            todo.extend(b.node(h)?.target);
        }
        // Everything that these lead to was searched as well.
        closed.extend(seen);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate, Diagnostic};
    use sysml_semantics::sources::{PreparedSource, SourceRole};

    // The least of the standard libraries that gives two units a dimension.
    const LIBRARY: [(&str, &str); 5] = [
        (
            "BaseFunctions.kerml",
            "standard library package BaseFunctions {
                function '[' { in feature x; in feature y; return feature r; }
            }",
        ),
        (
            "DataFunctions.kerml",
            "standard library package DataFunctions {
                function '+' { in feature x; in feature y; return feature r; }
                function '*' { in feature x; in feature y; return feature r; }
            }",
        ),
        (
            "Quantities.sysml",
            "standard library package Quantities {
                attribute def ScalarQuantityValue;
                attribute def QuantityPowerFactor { attribute quantity; attribute exponent; }
                attribute def QuantityDimension {
                    attribute quantityPowerFactors : QuantityPowerFactor;
                }
            }",
        ),
        (
            "MeasurementReferences.sysml",
            "standard library package MeasurementReferences {
                attribute def ScalarMeasurementReference {
                    attribute quantityDimension : Quantities::QuantityDimension;
                }
            }",
        ),
        (
            "Units.sysml",
            "library package Units {
                attribute length;
                attribute duration;
                attribute lengthFactor : Quantities::QuantityPowerFactor {
                    attribute :>> quantity = length;
                    attribute :>> exponent = 1;
                }
                attribute durationFactor : Quantities::QuantityPowerFactor {
                    attribute :>> quantity = duration;
                    attribute :>> exponent = 1;
                }
                attribute m : MeasurementReferences::ScalarMeasurementReference {
                    attribute :>> quantityDimension {
                        attribute :>> quantityPowerFactors = lengthFactor;
                    }
                }
                attribute s : MeasurementReferences::ScalarMeasurementReference {
                    attribute :>> quantityDimension {
                        attribute :>> quantityPowerFactors = durationFactor;
                    }
                }
            }",
        ),
    ];

    fn model(members: &str) -> Batch {
        let text = format!("package P {{ {members} }}");
        let library = LIBRARY.map(|(name, text)| (name, SourceRole::Library, text));
        let sources = library
            .into_iter()
            .chain([("p.sysml", SourceRole::Model, text.as_str())])
            .map(|(name, role, text)| PreparedSource::parse(name, role, text.as_bytes()).unwrap())
            .collect();
        Batch::from_prepared(sources).unwrap().expand().unwrap()
    }

    fn value(batch: &Batch, name: &str) -> Handle {
        let feature = batch.find(&format!("P::{name}")).unwrap().unwrap();
        batch.first_target(feature, Kind::FeatureValue).unwrap()
    }

    fn dimensions(batch: &Batch) -> Vec<Diagnostic> {
        let mut findings = validate(batch).unwrap();
        findings.retain(|d| d.code == Code::QuantityDimension);
        findings
    }

    #[test]
    fn kept_facts_agree_with_fresh_ones() {
        let batch = model(
            "attribute same = 1 [Units::m] + 2 [Units::m];
            attribute mixed = 1 [Units::m] + 1 [Units::s];
            attribute number = 1 [Units::m] + 1;
            attribute product = 1 [Units::m] * 1 [Units::s];
            attribute sum = product + 1 [Units::m];
            attribute twice = (1 [Units::m]) [Units::s];
            attribute open = 1 [Units::m] + 1 [Units::missing];",
        );
        let names = ["same", "mixed", "number", "product", "sum", "twice", "open"];
        let kept = QuantityFacts::new(&batch);
        // The second round reads only what the first one left.
        for name in names.iter().chain(names.iter().rev()) {
            let h = value(&batch, name);
            let fresh = || QuantityFacts::new(&batch);
            let issue = kept.validate_quantity(h);
            assert_eq!(issue, fresh().validate_quantity(h), "{name}");
            let number = kept.number_beside_quantity(h);
            assert_eq!(number, fresh().number_beside_quantity(h), "{name}");
            let second = kept.quantity_with_second_unit(h);
            assert_eq!(second, fresh().quantity_with_second_unit(h), "{name}");
            assert_eq!(issue, batch.validate_quantity(h), "{name}");
            assert_eq!(number, batch.number_beside_quantity(h), "{name}");
            assert_eq!(second, batch.quantity_with_second_unit(h), "{name}");
            let expected = (*name == "mixed").then_some(QuantityIssue::Dimension);
            if matches!(*name, "same" | "mixed" | "number") {
                assert_eq!(issue, Ok(expected), "{name}");
                assert_eq!(number.unwrap().is_some(), *name == "number", "{name}");
            }
        }
    }

    #[test]
    fn repeated_units_keep_every_finding() {
        let batch = model(
            "attribute a = 1 [Units::m] + 1 [Units::s];
            attribute b = 1 [Units::m] + 2 [Units::m];
            attribute c = 1 [Units::m] + 1;
            attribute d = 3 [Units::m] + 4 [Units::s];",
        );
        let findings = dimensions(&batch);
        let elements: Vec<_> = findings.iter().map(|d| d.element).collect();
        assert_eq!(elements, ["a", "c", "d"].map(|name| value(&batch, name)));
        assert!(findings.iter().all(|d| d.severity == Severity::Error));
        for (finding, part) in findings.iter().zip(["disagree", "no unit", "disagree"]) {
            assert!(finding.message.contains(part), "{}", finding.message);
        }
    }

    #[test]
    fn a_search_without_open_names_does_not_hide_a_later_one() {
        // Nothing declares a dimension for either feature. Only a missing name
        // makes that worth a report, however often the other one was searched.
        let batch = model(
            "attribute x : Quantities::ScalarQuantityValue;
            attribute y : Quantities::ScalarQuantityValue, Missing;
            attribute a = x + 1 [Units::m];
            attribute b = x + 2 [Units::m];
            attribute c = y + x;
            attribute d = x + 3 [Units::m];",
        );
        let findings = dimensions(&batch);
        let elements: Vec<_> = findings.iter().map(|d| d.element).collect();
        assert_eq!(elements, [value(&batch, "c")]);
        assert_eq!(findings[0].severity, Severity::Undecided);
    }
}
