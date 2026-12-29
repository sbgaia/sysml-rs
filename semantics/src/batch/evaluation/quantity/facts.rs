//! What declarations say about their quantities, read once for all formulas of
//! a validation pass. The same few units and features occur in most of them.
use super::dimension::{evidence, Quantity};
use super::formula::DEPTH;
use super::{Answer, Batch, Handle, Stop};
use std::cell::RefCell;
use std::collections::HashMap;

type Known = RefCell<HashMap<Handle, Option<Quantity>>>;

/// The borrowed batch cannot change while its facts are kept. Each of them
/// depends on its declaration alone, not on the formula that asks for it.
pub struct QuantityFacts<'a> {
    pub(super) batch: &'a Batch,
    features: Known,
    measures: Known,
}

impl<'a> QuantityFacts<'a> {
    pub fn new(batch: &'a Batch) -> Self {
        Self {
            batch,
            features: Known::default(),
            measures: Known::default(),
        }
    }

    pub(super) fn scalar_quantity(&self, feature: Handle) -> Answer<Quantity> {
        remember(&self.features, feature, || {
            self.batch
                .scalar_quantity_with(feature, |reference| self.measurement(reference))
        })
    }

    pub(super) fn unit_expression(&self, expression: Handle) -> Answer<Quantity> {
        self.batch
            .unit_expression_with(expression, DEPTH, &Default::default(), &|reference| {
                self.measurement(reference)
            })
    }

    fn measurement(&self, reference: Handle) -> Answer<Quantity> {
        remember(&self.measures, reference, || {
            self.batch.measurement(reference)
        })
    }
}

// A formula takes every open answer as missing evidence, so the reason is not
// kept. An error that ends the validation is passed on and never kept.
fn remember(
    known: &Known,
    declaration: Handle,
    read: impl FnOnce() -> Answer<Quantity>,
) -> Answer<Quantity> {
    let found = known.borrow().get(&declaration).cloned();
    let quantity = match found {
        Some(quantity) => quantity,
        None => {
            let quantity = evidence(read())?;
            known.borrow_mut().insert(declaration, quantity.clone());
            quantity
        }
    };
    quantity.ok_or(Stop::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;

    #[test]
    fn open_answers_are_kept_and_errors_are_not() {
        let batch = Batch::parse("p.sysml", "package P { attribute a; attribute b; }").unwrap();
        let find = |name: &str| batch.find(name).unwrap().unwrap();
        let (a, b) = (find("P::a"), find("P::b"));
        let known = Known::default();
        let mut reads = 0;
        for _ in 0..2 {
            let answer = remember(&known, a, || {
                reads += 1;
                Err(Error::Pending.into())
            });
            assert!(matches!(answer, Err(Stop::Unsupported)));
        }
        assert_eq!(reads, 1);

        let answer = remember(&known, b, || Err(Error::Missing.into()));
        assert!(matches!(answer, Err(Stop::Error(Error::Missing))));
        let bound = |bound| Quantity {
            bound: Some(bound),
            ..Quantity::default()
        };
        // The first answer stays. Another declaration has its own.
        for (read, kept) in [(true, true), (false, true)] {
            let answer = remember(&known, b, || Ok(bound(read))).unwrap();
            assert_eq!(answer.bound, Some(kept));
        }
        assert!(remember(&known, a, || Ok(bound(true))).is_err());
    }
}
