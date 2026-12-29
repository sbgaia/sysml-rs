//! Hydrate a set of documents together so references can cross files.
use super::{references, restore, Batch, Fault};
use crate::batch::{identity::path_ids, Document, LibraryChange};
use crate::builder::{Build, Id};
use crate::sources::{Source, SourceRole};
use crate::{Error, Handle, Result};
use uuid::Uuid;

impl Batch {
    #[doc(hidden)]
    pub fn append_documents(
        mut self,
        build: Build,
        ids: Vec<Uuid>,
        new_ids: impl Iterator<Item = Uuid>,
        outside: &[Handle],
        ends: Vec<Option<Id>>,
        sources: impl Iterator<Item = (Source, usize)>,
    ) -> Result<(Self, Vec<Handle>)> {
        let text = self
            .documents
            .iter()
            .any(|d| d.source.role == SourceRole::Model);
        let first = self.details.len();
        if ids.len() != first || ends.len() != build.references.len() {
            return Err(Error::Missing);
        }
        let total = first.checked_add(build.nodes.len()).ok_or(Error::Limit)?;
        self.open_for_more(text, ids)?;
        let supplied = self.supplied_ids.as_mut().expect("set for more elements");
        supplied.values.extend(new_ids);
        if supplied.values.len() != total {
            return Err(Error::Missing);
        }
        let site = self.sites.len();
        let handles = self.mount_records(build, outside)?;
        let target = |id: Id| match (id.0 as usize).checked_sub(handles.len()) {
            Some(i) => outside.get(i).copied().ok_or(Error::Foreign),
            None => Ok(handles[id.0 as usize]),
        };
        for (site, end) in self.sites[site..].iter_mut().zip(ends) {
            site.target = end.map(target).transpose()?;
        }
        let mut start = 0usize;
        for (source, count) in sources {
            if source.role == SourceRole::Library {
                self.library_change.get_or_insert(LibraryChange::Reopened);
            }
            let end = start.checked_add(count).ok_or(Error::Limit)?;
            let records = handles.get(start..end).ok_or(Error::Missing)?;
            let root = *records.first().ok_or(Error::Missing)?;
            let slots = first + start..first + end;
            // The order of each file starts at its root.
            self.documents
                .push(Document::new(source, root, slots, path_ids([])));
            start = end;
        }
        if start != handles.len() {
            return Err(Error::Missing);
        }
        for &h in &handles {
            self.sync_conjugate_name(h);
        }
        self.refresh_member_names()?;
        self.recognise_implicit_multiplicities(first);
        self.note_omitted_multiplicities();
        self.bind()?;
        self.drop_derived_flags(first)?;
        self.drop_flow_directions(first)?;

        Ok((self, handles))
    }
}

pub fn prepare_records(build: &mut Build, related: &[bool]) -> std::result::Result<(), Fault> {
    let kinds: Vec<_> = build.nodes.iter().map(|n| n.kind).collect();
    let open = references::open_ends(&kinds, &build.references);
    restore::prepare_records(&mut build.nodes, &kinds, related, &open).map(drop)
}
