//! Load, explore and edit SysML and KerML models with [`batch::Batch`].
//!
//! Use [`Batch::parse`](batch::Batch::parse) for text and
//! [`Batch::load`](batch::Batch::load) for a file or directory. To supply
//! libraries alongside model files, use [`Batch::load_paths`](batch::Batch::load_paths).
//!
//! A [`batch::LoadError`] reports a failed load. A model that loaded successfully
//! can still contain unresolved references. Here a correction keeps the handle
//! of the original part while changing its declared type.
//!
//! ```
//! use sysml_semantics::batch::Batch;
//! use sysml_semantics::{views::feature, Error};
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
#[rustfmt::skip]
pub mod views;
pub mod builder;
mod defaults;
mod eligibility;
mod handles;
mod inheritance;
pub mod library_ids;
mod lists;
mod lookup;
pub mod sources;
#[doc(hidden)]
pub use eligibility::Gate;
use store::Store;
pub use store::{Handle, Visibility};
use sysml_model::store;
pub use sysml_model::{Error, Kind, Result, KINDS};

struct Import {
    edge: Handle,
    // The exact membership that a named import selects.
    resolved: Option<Handle>,
    recursive: bool,
    include_all: bool,
    source: Handle,
    visibility: Visibility,
    condition: Option<Gate>,
}
struct Scope {
    owner: Handle,
    imports: Vec<Import>,
}
/// The elements of a model and what binding derives from them for lookup.
struct Session {
    store: Store,
    scopes: Vec<Scope>,
    scope_index: handles::HandleMap<usize>,
    library_generals: lists::Lists,
    // The provisional general that each untyped feature takes from its value.
    valued: handles::HandleMap<Handle>,
    // Non-owned typings and subsettings affect feature types and masks,
    // but do not add owned specializations or inherited memberships.
    separate: handles::HandleMap<Vec<Handle>>,
    role_redefinitions: handles::HandleMap<Vec<Handle>>,
    // Filled only while a batch binds its references.
    scope_names: lookup::ScopeNames,
}

impl Session {
    fn new() -> Result<Self> {
        Ok(Self {
            store: Store::new()?,
            scopes: vec![],
            scope_index: Default::default(),
            library_generals: lists::Lists::default(),
            valued: Default::default(),
            separate: Default::default(),
            role_redefinitions: Default::default(),
            scope_names: lookup::ScopeNames::default(),
        })
    }
    fn scope_for(&self, h: Handle) -> Option<&Scope> {
        self.scope_index.get(&h).map(|&i| &self.scopes[i])
    }
    fn kind(&self, h: Handle) -> Result<Kind> {
        Ok(self.store.get(h)?.kind)
    }
    fn parent(&self, h: Handle) -> Result<Option<Handle>> {
        Ok(self.store.get(h)?.parent)
    }
}
