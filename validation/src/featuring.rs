//! Featuring contexts use the completed graph. Compatibility depends on
//! specialization, whereas direction also depends on the first path taken.
use super::{known, Batch, Handle, Result};
use sysml_semantics::batch::queries::within;

pub(super) fn featured_within(
    b: &Batch,
    feature: Handle,
    context: Option<Handle>,
) -> Result<Option<bool>> {
    if !b.body_complete(feature) {
        return Ok(None);
    }
    known(within(b, feature, context))
}
