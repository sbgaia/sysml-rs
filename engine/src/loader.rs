use crate::{
    batch::{Batch, Library, LoadError},
    library_cache::Cache,
    sources::{discover_paths, prepare_files, PreparedSource, SourceRole},
};
use std::path::{Path, PathBuf};

/// Input options for [Batch::loader]. Libraries precede the model sources.
/// Use [Library] instead to share one bound library across multiple models.
#[derive(Default, Debug, Clone)]
pub struct Loader {
    libraries: Vec<PathBuf>,
    workers: usize,
}

impl Batch {
    /// Configure model loading. By default no libraries are loaded and
    /// the engine uses the available parallelism.
    pub fn loader() -> Loader {
        Loader::default()
    }
}

impl Loader {
    /// Add a library file or directory. Reuse matching private snapshots when available.
    /// Repeat for additional libraries.
    #[must_use]
    pub fn library(mut self, path: impl Into<PathBuf>) -> Self {
        self.libraries.push(path.into());
        self
    }

    /// Limit parallel work. Zero uses the available parallelism.
    #[must_use]
    pub fn workers(mut self, workers: usize) -> Self {
        self.workers = workers;
        self
    }

    /// Load one model file or directory.
    pub fn load(&self, path: impl AsRef<Path>) -> Result<Batch, LoadError> {
        self.load_paths(&[path])
    }

    /// Load model files or directories in the given order.
    pub fn load_paths(&self, paths: &[impl AsRef<Path>]) -> Result<Batch, LoadError> {
        let libraries = discover_paths(&self.libraries).map_err(LoadError::Input)?;
        let models = discover_paths(paths).map_err(LoadError::Input)?;
        Batch::load_files(&models, &libraries, self.workers)
    }

    /// Bind in-memory model text against the configured libraries.
    /// The label supplies the language suffix.
    pub fn parse(
        &self,
        label: impl Into<PathBuf>,
        text: impl AsRef<[u8]>,
    ) -> Result<Batch, LoadError> {
        let libraries = discover_paths(&self.libraries).map_err(LoadError::Input)?;
        if !libraries.is_empty() && Cache::enabled() {
            let inputs =
                Library::cached_files(&libraries, self.workers).map_err(LoadError::Input)?;
            let model = model_source(label, text)?;
            let (library, _) = inputs.bind(self.workers, false)?;
            return library.into_model(vec![model], self.workers);
        }
        let mut records = prepare_files(&libraries, &[], self.workers).map_err(LoadError::Input)?;
        records.push(model_source(label, text)?);
        Batch::bind_prepared(records, self.workers)
    }
}

impl Library {
    /// Parse in-memory text over this library. The label supplies the language suffix.
    pub fn parse_model(
        &self,
        label: impl Into<PathBuf>,
        text: impl AsRef<[u8]>,
    ) -> Result<Batch, LoadError> {
        self.load_prepared(vec![model_source(label, text)?])
    }
}

fn model_source(
    label: impl Into<PathBuf>,
    text: impl AsRef<[u8]>,
) -> Result<PreparedSource, LoadError> {
    PreparedSource::parse(label, SourceRole::Model, text.as_ref()).map_err(LoadError::Input)
}
