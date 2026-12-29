//! A classifier needs its library general, and a feature needs a type.
//! Conjugation can only receive the defaults through the original type.
use super::{known, Batch, Checks, Code, Error, Handle, Kind, Result};
use sysml_semantics::batch::queries::classifier_default;
use sysml_semantics::batch::queries::{specializes, Anchor};

pub(super) fn classifier_anchor(batch: &Batch, path: &[&str], expected: Kind) -> Result<Anchor> {
    Ok(match batch.standard_anchor(path)? {
        Anchor::Found(target) if !batch.kind(target)?.is_a(expected) => Anchor::Missing,
        anchor => anchor,
    })
}

impl Checks<'_> {
    fn has_default(&self, h: Handle, anchor: Anchor, conjugated: bool) -> Result<bool> {
        match anchor {
            Anchor::Missing => Ok(false),
            Anchor::Ambiguous => Err(Error::Pending),
            Anchor::Found(_) if !conjugated => Ok(true),
            Anchor::Found(target) => specializes(self.batch, h, target),
        }
    }

    pub(super) fn type_default(&mut self, h: Handle, kind: Kind, conjugated: bool) -> Result<()> {
        if kind.is_a(Kind::Classifier) {
            // The first unconditional default is the most specific one. An
            // individual or binary declaration may have additional defaults.
            let Some((path, expected)) = classifier_default(kind) else {
                return Ok(());
            };
            let anchor = classifier_anchor(self.batch, path, expected)?;
            let code = Code::ClassifierDefaultSupertype;
            return match known(self.has_default(h, anchor, conjugated))? {
                Some(true) => Ok(()),
                Some(false) => self.error(
                    h,
                    code,
                    format!("This classifier must specialize {}.", path.join("::")),
                ),
                None => self.undecided(h, code, "The required supertype is unresolved."),
            };
        }
        // Every implicit typing specializes Base::Anything. Without it
        // the explicit typing closure can still prove a type is present.
        if !kind.is_a(Kind::Feature) || (!conjugated && matches!(self.anything, Anchor::Found(_))) {
            return Ok(());
        }
        // A generated connector and its supports belong to completion.
        // Missing types on its authored participants are checked directly.
        if self.in_implied || self.batch.is_implied(h)? {
            return Ok(());
        }
        let typed = match self.batch.complete_types(h) {
            Ok(types) if types.is_empty() && !conjugated && self.cross_withheld(h)? => {
                Err(Error::Pending)
            }
            Ok(types) if types.is_empty() => self.has_default(h, self.anything, conjugated),
            Ok(_) => Ok(true),
            Err(open!()) if !self.batch.current_types(h)?.is_empty() => Ok(true),
            Err(e) => Err(e),
        };
        self.require(h, Code::FeatureHasType, typed, "The feature lacks a type.")
    }
}
