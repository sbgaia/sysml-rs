use crate::sources::{Source, SourceRole};
use crate::{Batch, Error, Interchange, Kind, Layout, RestoreError, Result};
use std::path::PathBuf;
use sysml_semantics::batch::interchange::Mounted;
pub(super) use sysml_semantics::batch::interchange::{mount, Fault};
impl Interchange {
    /// Promote an unexpanded model to a bound batch, with a caller-provided
    /// origin label. No file is opened. Use the original Interchange for
    /// general graphs, arbitrary string identities or incomplete endpoints.
    /// This path supports a single Namespace root, detached elements,
    /// UUID identities, complete stored endpoints and no library packages.
    /// Supplied views, including association and connector end lists,
    /// must agree with the bound model.
    /// References are actual edges without lexical reference sites, unless
    /// [Self::read_with_references] supplied their text. Such a site may be
    /// open, and binding the model retries it.
    pub fn into_batch(self, label: impl Into<PathBuf>) -> Result<Batch> {
        // A single label cannot distinguish a library mount from an
        // ordinary model containing a library declaration.
        if self
            .records()
            .iter()
            .any(|n| n.kind == Kind::LibraryPackage)
        {
            return Err(Error::Unsupported);
        }
        let layout = self.single_source(label).map_err(|e| e.error)?;
        self.restore(layout).map_err(|e| e.error)
    }

    /// The layout of a complete source export that came from one model file.
    /// Its library packages belong to that ordinary model.
    pub fn single_source(
        &self,
        label: impl Into<PathBuf>,
    ) -> std::result::Result<Layout, RestoreError> {
        let count = self.records().len();
        if count == 0 {
            return Err(RestoreError {
                error: Error::Missing,
                element_id: None,
                reason: "the export has no records",
            });
        }
        let source = Source {
            path: label.into(),
            role: SourceRole::Model,
            entry: "json",
        };
        Ok(Layout {
            sources: vec![(source, count, None)],
            ..Layout::default()
        })
    }

    /// Restore a source export, retaining document boundaries and later
    /// creations. JSON has no file names or offsets. Supply the original
    /// labels and element counts in Batch::documents order, followed by
    /// the number of records appended using Batch::create. Each source
    /// must contain exactly one root Namespace. Containment can cross
    /// source boundaries and does not determine the original locations.
    /// For an empty batch or a graph made entirely by [Batch::create], pass an
    /// empty document list and the total record count as created.
    /// Library packages in these documents belong to ordinary models.
    /// Use [Self::into_sources] to restore trusted library mounts.
    pub fn into_documents<P: Into<PathBuf>>(
        self,
        documents: impl IntoIterator<Item = (P, usize)>,
        created: usize,
    ) -> Result<Batch> {
        let sources = documents.into_iter().map(|(label, count)| {
            (
                Source {
                    path: label.into(),
                    role: SourceRole::Model,
                    entry: "json",
                },
                count,
            )
        });
        self.into_sources(sources, created)
    }

    /// Restore a trusted source layout with explicit library roles and
    /// grammar names. A library must retain its original containment range
    /// and standard path identities. Ordinary models use JSON as their entry.
    /// Path identity checks cannot authenticate a document.
    pub fn into_sources(
        self,
        sources: impl IntoIterator<Item = (Source, usize)>,
        created: usize,
    ) -> Result<Batch> {
        let layout = sources
            .into_iter()
            .map(|(source, count)| (source, count, None));
        self.into_layout(layout, created)
    }

    /// Restore a source layout with an optional root offset for each model.
    /// Use [Batch::json_root_index] when an authored Namespace was detached.
    /// A library always requires a unique root.
    pub fn into_layout(
        self,
        sources: impl IntoIterator<Item = (Source, usize, Option<usize>)>,
        created: usize,
    ) -> Result<Batch> {
        self.into_language_layout(
            sources.into_iter().map(|(mut source, count, root)| {
                if source.role == SourceRole::Model {
                    source.entry = "json";
                }
                (source, count, root)
            }),
            created,
        )
    }

    /// Like [Self::into_layout], with explicit grammar provenance for models.
    /// Use "json" for unknown grammar. Never infer it from a label.
    pub fn into_language_layout(
        self,
        sources: impl IntoIterator<Item = (Source, usize, Option<usize>)>,
        created: usize,
    ) -> Result<Batch> {
        self.restore(Layout {
            sources: sources.into_iter().collect(),
            created,
            ..Layout::default()
        })
        .map_err(|e| e.error)
    }

    /// Turn an export into a live batch with the layout saved beside it, or
    /// name the first record that prevents it. No partial model escapes.
    ///
    /// A completed export is restored to its completed state. Editing it
    /// retires the generated records as in the original batch. The explicit
    /// records decide the model, and completion runs again on them. If the
    /// file has other generated records, [Batch::reopened] lists them.
    pub fn restore(self, layout: Layout) -> std::result::Result<Batch, RestoreError> {
        if layout.completed {
            return self.reopen(layout);
        }
        let Self {
            model,
            ids,
            related,
            places,
            outside,
            ..
        } = self;
        mount(
            model,
            &ids,
            &related,
            &places,
            outside.as_ref().map(|o| (&o.library, o.handles())),
            layout,
        )
        .and_then(Mounted::checked)
        .map_err(|fault| fault.named(|i| ids.get(i).map(|id| id.to_string())))
    }
}
