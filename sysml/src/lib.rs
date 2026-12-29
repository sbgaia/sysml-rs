//! Load models with [Model] (also called [Batch]) or use the individual components directly.
#![forbid(unsafe_code)]
pub use sysml_engine::{
    batch, batch::*, builder, library_cache, library_ids, sources, views, Error, Handle, Kind,
    Loader, Model, Result, Visibility, KINDS,
};
pub use sysml_evaluation as evaluation;
pub use sysml_json as json;
pub use sysml_model as model;
pub use sysml_semantics as semantics;
pub use sysml_syntax as syntax;
pub use sysml_validation as validation;

#[cfg(doctest)]
#[doc = include_str!("../GUIDE.md")]
struct Guide;
