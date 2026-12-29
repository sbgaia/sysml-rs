use crate::{
    batch::*,
    builder::{BuildRecord, Field, Id},
    sources::Source,
    Handle, Result,
};
use std::{
    io::{self, Write},
    path::PathBuf,
};

impl Batch {
    /// Write all explicit sources, including libraries, with reference spellings.
    /// This leaves completion intact. Read with [Interchange::read_with_references].
    /// Pass the returned source layout to [Interchange::restore] to retain
    /// document boundaries, library roles and edit state.
    pub fn save_json(&self, out: &mut impl Write) -> io::Result<Layout> {
        let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
        let snapshot;
        let source = if self.is_expanded() || self.is_partially_expanded() {
            snapshot = self.explicit_snapshot_with_references().map_err(invalid)?;
            &snapshot
        } else {
            self
        };
        let layout = source.layout().map_err(invalid)?;
        source.write_source_json_with_references(out)?;
        Ok(layout)
    }

    /// See [sysml_json::write_source_json_as].
    pub fn write_source_json_as(
        &self,
        out: &mut impl Write,
        open: OpenReferences,
    ) -> io::Result<Vec<(Handle, Field)>> {
        sysml_json::write_source_json_as(self, out, open)
    }
    /// See [sysml_json::write_source_json].
    pub fn write_source_json(&self, out: &mut impl Write) -> io::Result<()> {
        sysml_json::write_source_json(self, out)
    }
    /// See [sysml_json::write_source_json_with_references].
    pub fn write_source_json_with_references(
        &self,
        out: &mut impl Write,
    ) -> io::Result<Vec<(Handle, Field)>> {
        sysml_json::write_source_json_with_references(self, out)
    }
    /// See [sysml_semantics::batch::Batch::is_undecided].
    pub fn is_undecided(&self) -> bool {
        self.0.is_undecided()
    }
    /// See [sysml_json::write_expanded_json].
    pub fn write_expanded_json(&self, out: &mut impl Write) -> io::Result<()> {
        sysml_json::write_expanded_json(self, out)
    }
    /// See [sysml_json::write_expanded_json_with_references].
    pub fn write_expanded_json_with_references(
        &self,
        out: &mut impl Write,
    ) -> io::Result<Vec<(Handle, Field)>> {
        sysml_json::write_expanded_json_with_references(self, out)
    }
    /// See [sysml_json::write_expanded_json_as].
    pub fn write_expanded_json_as(
        &self,
        out: &mut impl Write,
        open: OpenReferences,
    ) -> io::Result<Vec<(Handle, Field)>> {
        sysml_json::write_expanded_json_as(self, out, open)
    }
    /// See [sysml_json::write_promoted_json_as].
    pub fn write_promoted_json_as(
        &mut self,
        out: &mut impl Write,
        open: OpenReferences,
    ) -> io::Result<Vec<(Handle, Field)>> {
        sysml_json::write_promoted_json_as(self, out, open)
    }
    /// See [sysml_json::write_model_json].
    pub fn write_model_json(
        &mut self,
        out: &mut impl Write,
        open: OpenReferences,
    ) -> io::Result<Vec<(Handle, Field)>> {
        sysml_json::write_model_json(self, out, open)
    }
    /// See [sysml_semantics::batch::Batch::model_layout].
    pub fn model_layout(&self) -> io::Result<Layout> {
        self.0.model_layout()
    }
    /// See [sysml_semantics::batch::Batch::model_edit_state].
    pub fn model_edit_state(&self) -> io::Result<EditState> {
        self.0.model_edit_state()
    }
    /// See [sysml_semantics::batch::Batch::reopened].
    pub fn reopened(&self) -> Option<&Reopened> {
        self.0.reopened()
    }
    /// See [sysml_semantics::batch::Batch::layout].
    pub fn layout(&self) -> Result<Layout> {
        self.0.layout()
    }
    /// See [sysml_semantics::batch::Batch::edit_state].
    pub fn edit_state(&self) -> EditState {
        self.0.edit_state()
    }
    /// See [sysml_semantics::batch::Batch::replaced_names].
    pub fn replaced_names(&self) -> &[(Handle, MemberName)] {
        self.0.replaced_names()
    }
    /// See [sysml_semantics::batch::Batch::json_root_index].
    pub fn json_root_index(&self, document: usize) -> Result<Option<usize>> {
        self.0.json_root_index(document)
    }
    /// See [sysml_json::standard_json].
    pub fn standard_json<R>(
        &mut self,
        contents: Contents,
        write: impl FnOnce(&Standard) -> io::Result<R>,
    ) -> io::Result<R> {
        sysml_json::standard_json(self, contents, write)
    }
    /// See [sysml_json::read_standard].
    pub fn read_standard(
        self,
        files: Vec<StandardFile>,
    ) -> std::result::Result<(Self, Reading), FileError> {
        sysml_json::read_standard(self.0, files).map(|(model, reading)| (Self(model), reading))
    }
}
impl Interchange {
    /// See [sysml_json::Interchange::inferred_layout].
    pub fn inferred_layout(
        &self,
        label: impl Into<PathBuf>,
    ) -> std::result::Result<Layout, RestoreError> {
        self.0.inferred_layout(label)
    }
    /// See [sysml_json::Interchange::records].
    pub fn records(&self) -> &[BuildRecord] {
        self.0.records()
    }
    /// See [sysml_json::Interchange::record].
    pub fn record(&self, id: Id) -> Option<&BuildRecord> {
        self.0.record(id)
    }
    /// See [sysml_json::Interchange::identity].
    pub fn identity(&self, id: Id) -> Option<&str> {
        self.0.identity(id)
    }
    /// See [sysml_json::Interchange::find].
    pub fn find(&self, identity: &str) -> Option<Id> {
        self.0.find(identity)
    }
    /// See [sysml_json::Interchange::read].
    pub fn read(bytes: &[u8]) -> std::result::Result<Self, ReadError> {
        sysml_json::Interchange::read(bytes).map(Self)
    }
    /// See [sysml_json::Interchange::read_with_references].
    pub fn read_with_references(bytes: &[u8]) -> std::result::Result<Self, ReadError> {
        sysml_json::Interchange::read_with_references(bytes).map(Self)
    }
    /// See [sysml_json::Interchange::write_source_json].
    pub fn write_source_json(&self, out: &mut impl Write) -> io::Result<()> {
        self.0.write_source_json(out)
    }
    /// See [sysml_json::Interchange::into_batch].
    pub fn into_batch(self, label: impl Into<PathBuf>) -> Result<Batch> {
        self.0.into_batch(label).map(Batch)
    }
    /// See [sysml_json::Interchange::single_source].
    pub fn single_source(
        &self,
        label: impl Into<PathBuf>,
    ) -> std::result::Result<Layout, RestoreError> {
        self.0.single_source(label)
    }
    /// See [sysml_json::Interchange::into_documents].
    pub fn into_documents<P: Into<PathBuf>>(
        self,
        documents: impl IntoIterator<Item = (P, usize)>,
        created: usize,
    ) -> Result<Batch> {
        self.0.into_documents(documents, created).map(Batch)
    }
    /// See [sysml_json::Interchange::into_sources].
    pub fn into_sources(
        self,
        sources: impl IntoIterator<Item = (Source, usize)>,
        created: usize,
    ) -> Result<Batch> {
        self.0.into_sources(sources, created).map(Batch)
    }
    /// See [sysml_json::Interchange::into_layout].
    pub fn into_layout(
        self,
        sources: impl IntoIterator<Item = (Source, usize, Option<usize>)>,
        created: usize,
    ) -> Result<Batch> {
        self.0.into_layout(sources, created).map(Batch)
    }
    /// See [sysml_json::Interchange::into_language_layout].
    pub fn into_language_layout(
        self,
        sources: impl IntoIterator<Item = (Source, usize, Option<usize>)>,
        created: usize,
    ) -> Result<Batch> {
        self.0.into_language_layout(sources, created).map(Batch)
    }
    /// See [sysml_json::Interchange::restore].
    pub fn restore(self, layout: Layout) -> std::result::Result<Batch, RestoreError> {
        self.0.restore(layout).map(Batch)
    }
}
impl Library {
    /// See [sysml_json::read_json].
    pub fn read_json(&self, bytes: &[u8]) -> std::result::Result<Interchange, ReadError> {
        sysml_json::read_json(self, bytes).map(Interchange)
    }
}
