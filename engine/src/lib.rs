//! Load, explore and edit SysML and KerML models with [`batch::Batch`].
//!
//! Use [`Batch::parse`](batch::Batch::parse) for text and
//! [`Batch::load`](batch::Batch::load) for a file or directory. To supply
//! libraries alongside model files, use [`Model::loader`].
//!
//! A [`batch::LoadError`] reports a failed load. A model that loaded successfully
//! can still contain unresolved references. Here a correction keeps the handle
//! of the original part while changing its declared type.
//!
//! ```
//! use sysml_engine::batch::Batch;
//! use sysml_engine::{views::feature, Error};
//!
//! let text = "package Garage { part def Motor; part spare : Motro; }";
//! let mut model = Batch::parse("garage.sysml", text)?;
//! let spare = model.find("Garage::spare")?.ok_or(Error::Missing)?;
//! let (_, site) = model.unbound_references()?.next().ok_or(Error::Missing)?;
//! assert_eq!(site.text, "Motro");
//! model.edit_model(&[site.retarget("Motor")])?;
//! model.bind()?;
//!
//! let motor = model.find("Garage::Motor")?.ok_or(Error::Missing)?;
//! assert_eq!(feature::r#type(&model, spare)?, [motor]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`views`] groups relationship queries by declaring metaclass. Queries read
//! the current graph. Call [`Batch::complete`](batch::Batch::complete) to add
//! available implicit relationships before validation.
//! A query that still lacks required information can return [`Error::Pending`].
//! Keep [`Handle`]s within their model. Edits retire generated elements.

#![forbid(unsafe_code)]
pub mod batch;
mod evaluate;
mod interchange;
pub mod library_cache;
mod loader;
mod queries;
pub use batch::Batch as Model;
pub use loader::Loader;
pub use sysml_semantics::{
    builder, library_ids, sources, views, Error, Handle, Kind, Result, Visibility, KINDS,
};

#[cfg(doctest)]
#[doc = include_str!("../GUIDE.md")]
struct Guide;
