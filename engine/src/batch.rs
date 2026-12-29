//! Assemble, query and edit a model, including its loaded libraries.
mod cached;
use crate::{
    builder::Build,
    sources::{PreparedSource, SourceRecord, SourceRole},
    Error, Handle, Result,
};
#[doc(hidden)]
pub use cached::{LibraryInput, ModelInput};
use std::path::{Path, PathBuf};
pub use sysml_json::{
    Contents, Derived, FileError, OpenReferences, PositionalReference, ReadError, Reading,
    Standard, StandardFile,
};
use sysml_semantics::batch as core;
pub use sysml_semantics::batch::*;
pub use sysml_validation as validation;
use validation::Diagnostic;

/// One editable model with its sources and semantic queries.
#[repr(transparent)]
pub struct Batch(pub(crate) core::Batch);

impl std::ops::Deref for Batch {
    type Target = core::Batch;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A bound library shared by independent models.
#[derive(Clone)]
pub struct Library(
    pub(crate) core::Library,
    /// The exact files it was bound from, if it came through the cache.
    pub(crate) Option<crate::library_cache::Origin>,
);

impl std::fmt::Debug for Library {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_tuple("Library").field(&self.0).finish()
    }
}

impl std::ops::Deref for Library {
    type Target = core::Library;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A JSON graph ready to restore as a model.
#[repr(transparent)]
#[derive(Debug, Default)]
pub struct Interchange(pub(crate) sysml_json::Interchange);

impl std::ops::Deref for Interchange {
    type Target = sysml_json::Interchange;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for Batch {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl AsRef<core::Batch> for Batch {
    fn as_ref(&self) -> &core::Batch {
        &self.0
    }
}

impl AsMut<core::Batch> for Batch {
    fn as_mut(&mut self) -> &mut core::Batch {
        &mut self.0
    }
}

/// Results for model documents only. Library sources supply context.
#[derive(Debug)]
pub struct Report {
    pub findings: Vec<Diagnostic>,
    /// Unbound reference spellings in source order. Names can occur more than once.
    pub unresolved: Vec<String>,
}

impl Report {
    /// Whether a model reference is unresolved or a validation error was found.
    /// Warnings and undecided checks remain available in `findings`.
    pub fn contains_errors(&self) -> bool {
        !self.unresolved.is_empty()
            || self
                .findings
                .iter()
                .any(|d| d.severity == validation::Severity::Error)
    }
}

impl Batch {
    /// Look up a qualified name, returning [Error::Missing] if absent.
    pub fn require(&self, path: &str) -> Result<Handle> {
        self.find(path)?.ok_or(Error::Missing)
    }

    /// Set a declared name, keep references to the element and refresh lookups.
    /// As with [Self::edit_model], a subsequent refresh failure leaves the edit applied.
    pub fn rename(&mut self, element: Handle, name: &str) -> Result<()> {
        self.edit_model(&[Edit::DeclaredName(element, Some(name))])?;
        self.refresh()
    }

    /// Complete and validate the model sources and list their unbound names.
    pub fn report(&mut self) -> Result<Report> {
        let findings = self.validate_model_sources()?;
        let mut unresolved = Vec::new();
        for (_, site) in self.unbound_references()? {
            if self
                .containing_document(site.owner)?
                .is_some_and(|i| self.documents()[i].source.role == SourceRole::Model)
            {
                unresolved.push(site.text.clone());
            }
        }
        Ok(Report {
            findings,
            unresolved,
        })
    }

    /// See [core::Batch::assemble].
    pub fn assemble(records: Vec<SourceRecord<Build>>) -> Result<Self> {
        core::Batch::assemble(records).map(Self)
    }
    /// See [core::Batch::assemble_prepared].
    pub fn assemble_prepared(records: impl IntoIterator<Item = PreparedSource>) -> Result<Self> {
        core::Batch::assemble_prepared(records).map(Self)
    }
    /// See [core::Batch::expand].
    pub fn expand(self) -> Result<Self> {
        self.0.expand().map(Self)
    }
    /// Load a file or directory, reusing an exact private snapshot when available.
    pub fn load(path: impl Into<PathBuf>) -> std::result::Result<Self, LoadError> {
        Self::load_paths(&[path.into()], &[], 0)
    }
    /// See [core::Batch::load_paths].
    pub fn load_paths<P: AsRef<Path>>(
        models: &[P],
        libraries: &[P],
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        let libraries = crate::sources::discover_paths(libraries).map_err(LoadError::Input)?;
        let models = crate::sources::discover_paths(models).map_err(LoadError::Input)?;
        Self::load_files(&models, &libraries, workers)
    }
    /// See [core::Batch::load_files].
    pub fn load_files(
        models: &[PathBuf],
        libraries: &[PathBuf],
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        if models.is_empty() || !crate::library_cache::ModelCache::enabled() {
            return core::Batch::load_files(models, libraries, workers).map(Self);
        }
        Self::cached_files(models, libraries, workers)
            .map_err(LoadError::Input)?
            .bind(workers)
    }
    /// See [core::Batch::parse].
    pub fn parse(
        label: impl Into<PathBuf>,
        text: impl AsRef<[u8]>,
    ) -> std::result::Result<Self, LoadError> {
        core::Batch::parse(label, text).map(Self)
    }
    /// See [core::Batch::from_prepared].
    pub fn from_prepared(records: Vec<PreparedSource>) -> std::result::Result<Self, LoadError> {
        core::Batch::from_prepared(records).map(Self)
    }
    /// See [core::Batch::bind_prepared].
    pub fn bind_prepared(
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        core::Batch::bind_prepared(records, workers).map(Self)
    }
    /// See [core::Batch::explicit_snapshot].
    pub fn explicit_snapshot(&self) -> Result<Batch> {
        self.0.explicit_snapshot().map(Batch)
    }
    /// See [core::Batch::explicit_snapshot_with_references].
    pub fn explicit_snapshot_with_references(&self) -> Result<Batch> {
        self.0.explicit_snapshot_with_references().map(Batch)
    }
    /// See [validation::validate].
    pub fn validate(&self) -> Result<Vec<Diagnostic>> {
        validation::validate(self)
    }
    /// See [validation::validate_documents].
    pub fn validate_documents(&self, selected: impl Fn(usize) -> bool) -> Result<Vec<Diagnostic>> {
        validation::validate_documents(self, selected)
    }
    /// See [validation::validate_model_sources].
    pub fn validate_model_sources(&mut self) -> Result<Vec<Diagnostic>> {
        validation::validate_model_sources(self)
    }
    /// See [validation::causes].
    pub fn causes(&self, findings: &[Diagnostic]) -> Result<Vec<Option<usize>>> {
        validation::causes(self, findings)
    }
    /// See [validation::redefining_type].
    pub fn redefining_type(&self, reference: usize) -> Result<Option<Handle>> {
        validation::redefining_type(self, reference)
    }
}
impl Library {
    /// A library without a known origin. Its models bypass the model cache.
    pub(crate) fn plain(library: core::Library) -> Self {
        Self(library, None)
    }

    /// See [core::Library::decode_cache].
    pub fn decode_cache(bytes: &[u8], workers: usize) -> Option<Self> {
        core::Library::decode_cache(bytes, workers).map(Self::plain)
    }

    /// See [core::Library::load].
    pub fn load<P: AsRef<Path>>(
        paths: &[P],
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        core::Library::load(paths, workers).map(Self::plain)
    }
    /// See [core::Library::from_prepared].
    pub fn from_prepared(records: Vec<PreparedSource>) -> std::result::Result<Self, LoadError> {
        core::Library::from_prepared(records).map(Self::plain)
    }
    /// See [core::Library::bind_prepared].
    pub fn bind_prepared(
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        core::Library::bind_prepared(records, workers).map(Self::plain)
    }
    /// See [core::Library::load_model]. A library from [Self::prepare] or
    /// [Self::load_cached] can reuse and publish private model snapshots.
    pub fn load_model<P: AsRef<Path>>(
        &self,
        paths: &[P],
        workers: usize,
    ) -> std::result::Result<Batch, LoadError> {
        let files = crate::sources::discover_paths(paths).map_err(LoadError::Input)?;
        let input = self
            .cached_model(&files, workers)
            .map_err(LoadError::Input)?;
        match input {
            ModelInput::Cached(batch, _) => Ok(*batch),
            ModelInput::Parsed { models, cache, .. } => {
                let counts = Self::dropped_counts(&models);
                let snapshot = cache.as_deref().map(|c| (c, counts.as_slice()));
                self.bind_model(models, workers, snapshot)
            }
        }
    }
    /// See [core::Library::load_prepared].
    pub fn load_prepared(
        &self,
        records: Vec<PreparedSource>,
    ) -> std::result::Result<Batch, LoadError> {
        self.0.load_prepared(records).map(Batch)
    }
    /// See [core::Library::into_model].
    pub fn into_model(
        self,
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Batch, LoadError> {
        self.0.into_model(records, workers).map(Batch)
    }
    /// See [core::Library::load_prepared_with_threads].
    pub fn load_prepared_with_threads(
        &self,
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Batch, LoadError> {
        self.0
            .load_prepared_with_threads(records, workers)
            .map(Batch)
    }
}
