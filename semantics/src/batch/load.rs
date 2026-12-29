//! Strict loading. The lower-level sources API retains all failed records.
use super::Batch;
use crate::builder::{BuildIssue, SourceSpan};
use crate::sources::{discover_paths, prepare_files, PreparedSource, SourceError, SourceRole};
use crate::{Error, Handle, Kind};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// A failure to select inputs, read or parse a source, construct it, or
/// assemble and bind the model. Unresolved names remain in Batch::references.
#[derive(Debug)]
pub enum LoadError {
    Input(io::Error),
    /// Read errors and rejections without parser diagnostics, such as a size limit.
    Source(PathBuf, SourceError),
    /// A rejected text. The strict byte offset and bounded recovery details
    /// refer to the same source bytes, even if the file has since changed.
    Parse(PathBuf, Box<sysml_syntax::ParseFailure>),
    Construction(PathBuf, BuildIssue),
    Engine(Error),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(error) => error.fmt(f),
            Self::Source(path, SourceError::Unreadable(error)) => {
                write!(f, "{}: {error}", path.display())
            }
            Self::Source(path, SourceError::Rejected(error)) => {
                write!(f, "{}: {} at byte {}", path.display(), error.0, error.1)
            }
            Self::Parse(path, failure) => {
                write!(f, "{}: ", path.display())?;
                match failure.diagnostics.first() {
                    Some(first) => first.fmt(f),
                    None => write!(f, "{} at byte {}", failure.error.0, failure.error.1),
                }
            }
            Self::Construction(path, issue) => {
                write!(f, "{}: {} ({})", path.display(), issue.reason, issue.rule)?;
                if issue.span != SourceSpan::ABSENT {
                    write!(f, " at byte {}", issue.span.start)?;
                }
                Ok(())
            }
            Self::Engine(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(e) | Self::Source(_, SourceError::Unreadable(e)) => Some(e),
            Self::Engine(e) => Some(e),
            _ => None,
        }
    }
}

impl Batch {
    /// Load and bind one model file or all SysML and KerML files in a directory.
    /// Directory discovery is recursive and preserves sorted path order.
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, LoadError> {
        Self::load_paths(&[path.into()], &[], 0)
    }

    /// Load a mixture of files and directory trees, libraries first.
    /// Each directory expands in place, sorted by path. Repeated inputs
    /// retain separate documents. Zero workers selects available parallelism.
    pub fn load_paths<P: AsRef<Path>>(
        models: &[P],
        libraries: &[P],
        workers: usize,
    ) -> Result<Self, LoadError> {
        let libraries = discover_paths(libraries).map_err(LoadError::Input)?;
        let models = discover_paths(models).map_err(LoadError::Input)?;
        Self::load_files(&models, &libraries, workers)
    }

    /// Build the named libraries first, followed by the named model files.
    /// Each slice retains caller order. Zero workers selects available parallelism.
    pub fn load_files(
        models: &[PathBuf],
        libraries: &[PathBuf],
        workers: usize,
    ) -> Result<Self, LoadError> {
        let records = prepare_files(libraries, models, workers).map_err(LoadError::Input)?;
        Self::bind_prepared(records, workers)
    }

    /// Parse and bind in-memory text or bytes. The label supplies the language
    /// suffix. The model owns all data it needs after the input goes away.
    ///
    /// ```
    /// use sysml_semantics::batch::{Batch, Edit};
    /// use sysml_semantics::Kind;
    ///
    /// let mut model = Batch::parse("bike.sysml", "package Shop { part def Bike; part bike : Bike; }")?;
    /// let (bike, _) = model.resolve_global("Shop::Bike")?.unwrap();
    /// assert_eq!(model.of_kind(Kind::PartDefinition).next(), Some(bike));
    /// let root = model.documents()[0].root;
    /// assert_eq!(model.of_kind_in(root, Kind::PartDefinition)?.next(), Some(bike));
    /// model.edit_model(&[Edit::Name(bike, "Bicycle")])?;
    /// model.bind()?;
    /// assert_eq!(model.references()[0].target, Some(bike));
    /// assert_eq!(model.declared_name(bike)?, Some("Bicycle"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn parse(label: impl Into<PathBuf>, text: impl AsRef<[u8]>) -> Result<Self, LoadError> {
        let record = PreparedSource::parse(label, SourceRole::Model, text.as_ref())
            .map_err(LoadError::Input)?;
        Self::from_prepared(vec![record])
    }

    /// Bind a mixture of prepared file and in-memory sources in input order.
    /// Return the first source error with its path before binding any model.
    pub fn from_prepared(records: Vec<PreparedSource>) -> Result<Self, LoadError> {
        Self::bind_prepared(records, 0)
    }

    /// Like [Self::from_prepared] with this limit of [Self::set_threads].
    pub fn bind_prepared(records: Vec<PreparedSource>, workers: usize) -> Result<Self, LoadError> {
        Self::bind_incremental(records, workers, &[])
    }

    /// Bind fresh records, checking earlier direct type candidates against current scopes.
    #[doc(hidden)]
    pub fn bind_incremental(
        records: Vec<PreparedSource>,
        workers: usize,
        hints: &[u8],
    ) -> Result<Self, LoadError> {
        let records = check_sources(records)?;
        let mut model = Self::assemble(Vec::new()).map_err(LoadError::Engine)?;
        let (nodes, sites) = super::shared::prepared_size(&records);
        model.session.store.reserve(nodes);
        model.details.reserve(nodes);
        model.sites.reserve(sites);
        model.set_threads(workers);
        model
            .mount_and_bind(records, hints)
            .map_err(LoadError::Engine)?;
        Ok(model)
    }

    /// Elements of the given metaclass or any specialization, in creation order.
    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = Handle> + '_ {
        let store = &self.session.store;
        store
            .nodes()
            .iter()
            .enumerate()
            .filter(move |(_, node)| node.kind.is_a(kind))
            .map(|(slot, _)| store.at(slot).expect("current model slot"))
    }

    /// Matching elements of the current containment tree in preorder.
    /// Include the root if it matches. To search one source, pass its
    /// [super::Document::root]. Detached trees can also be searched.
    pub fn of_kind_in(
        &self,
        root: Handle,
        kind: Kind,
    ) -> crate::Result<impl Iterator<Item = Handle> + '_> {
        let store = &self.session.store;
        store.get(root)?;
        let mut pending = vec![root];
        Ok(std::iter::from_fn(move || loop {
            let element = pending.pop()?;
            let node = &store.nodes()[element.slot()];
            pending.extend(node.children.iter().rev().copied());
            if node.kind.is_a(kind) {
                return Some(element);
            }
        }))
    }
}

/// The sources, or the first error of one with its path.
pub(super) fn check_sources(
    records: Vec<PreparedSource>,
) -> Result<Vec<PreparedSource>, LoadError> {
    records.into_iter().map(check_source).collect()
}

fn check_source(input: PreparedSource) -> Result<PreparedSource, LoadError> {
    match input.record.outcome {
        Err(error) => {
            let path = input.record.source.path;
            match input.failure {
                Some(failure) => Err(LoadError::Parse(path, failure)),
                None => Err(LoadError::Source(path, error)),
            }
        }
        Ok(mut build) if !build.issues.is_empty() => Err(LoadError::Construction(
            input.record.source.path,
            build.issues.swap_remove(0),
        )),
        Ok(_) => Ok(input),
    }
}
