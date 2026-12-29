//! An unknown name is never a value. What needs one is unresolved, and an
//! expression stands for itself only if every name in it is known.
use super::{Batch, EvaluatedValue, Evaluation};
use crate::{Error, Handle, Kind, Result};

impl Batch {
    /// The first name in this element that is unresolved. If there is none,
    /// the unresolved general or import that could supply another meaning of
    /// a name in it.
    pub fn unresolved_name(&self, element: Handle) -> Result<Option<&str>> {
        let mut passed = None;
        for (owner, name, unresolved) in self.open_references(element)? {
            if self.contains(element, owner)? {
                if unresolved {
                    return Ok(Some(name));
                }
                passed.get_or_insert(name);
            }
        }
        Ok(passed)
    }

    // The owner of each open reference in the document of the element, with
    // the name to correct and whether the reference itself lacks a target.
    fn open_references(&self, element: Handle) -> Result<Vec<(Handle, &str, bool)>> {
        let Some(document) = self.containing_document(element)? else {
            return Ok(Vec::new());
        };
        if !self.unresolved {
            return Ok(Vec::new());
        }
        let passed = &self.passed;
        let sites = &self.references()[self.reference_range(document)?];
        let mut found = Vec::new();
        for site in sites {
            if site.target.is_none() {
                found.push((site.owner, site.text.as_str(), true));
            } else if let Some(&index) = passed.get(&site.owner) {
                found.push((site.owner, self.references()[index].text.as_str(), false));
            }
        }
        Ok(found)
    }

    fn contains(&self, element: Handle, inner: Handle) -> Result<bool> {
        let mut next = Some(inner);
        while let Some(h) = next {
            if h == element {
                return Ok(true);
            }
            next = self.parent(h)?;
        }
        Ok(false)
    }

    /// Whether a name written directly in this expression or parameter was
    /// found outside a type that lacks an unresolved general.
    pub(super) fn passes_unresolved(&self, h: Handle) -> Result<bool> {
        if !self.unresolved {
            return Ok(false);
        }
        let passed = &self.passed;
        Ok(!passed.is_empty()
            && self
                .children(h)?
                .iter()
                .any(|edge| passed.contains_key(edge)))
    }

    /// Whether the name of the called function is unresolved.
    pub(super) fn lacks_function(&self, call: Handle) -> Result<bool> {
        Ok(self.unresolved
            && self.kind(call)? == Kind::InvocationExpression
            && (self.instantiated_type(call)?.is_none() || self.passes_unresolved(call)?))
    }

    /// Without a value, an expression with an open name is unresolved.
    pub(super) fn name_the_open(
        &self,
        expression: Handle,
        answer: Result<Evaluation>,
    ) -> Result<Evaluation> {
        let mut symbols = Vec::new();
        match &answer {
            Ok(Evaluation::NotEvaluable | Evaluation::Unsupported) | Err(Error::Pending) => {
                symbols.push(expression);
            }
            Ok(Evaluation::Values(values)) => {
                // A call without a value stands for itself.
                for value in values {
                    if let EvaluatedValue::Element(h) = value {
                        if self.kind(*h)?.is_a(Kind::InvocationExpression) {
                            symbols.push(*h);
                        }
                    }
                }
            }
            _ => (),
        }
        if self.unresolved {
            for symbol in symbols {
                if let Some(site) = self.open_expression(symbol)? {
                    return Ok(Evaluation::Unresolved(site));
                }
            }
        }
        answer
    }

    // The innermost expression around the first open name.
    fn open_expression(&self, expression: Handle) -> Result<Option<Handle>> {
        for (owner, ..) in self.open_references(expression)? {
            if !self.contains(expression, owner)? {
                continue;
            }
            let mut next = owner;
            while !self.kind(next)?.is_a(Kind::Expression) {
                next = self.parent(next)?.ok_or(Error::Missing)?;
            }
            return Ok(Some(next));
        }
        Ok(None)
    }
}
