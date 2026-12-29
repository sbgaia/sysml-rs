//! Copy the explicit model out of a live batch, where provenance is known.
//! Interchange alone cannot distinguish all generated helper records.
use super::{identity::RestoredIds, Batch, Document, Extra, Field, LibraryChange, Site, Value};
use crate::builder::SourceSpan;
use crate::{Error, Handle, Result};

impl Batch {
    /// Take an independent, editable copy of the explicit model, before or
    /// after completion. The copy is bound and unexpanded. It has its own
    /// handles in the same element order, and keeps explicit identities,
    /// edits, document boundaries, languages, library roles and creations.
    /// Lexical sites and spans are absent, so unresolved spellings are
    /// refused. The original keeps its handles and completion state.
    pub fn explicit_snapshot(&self) -> Result<Batch> {
        if self.bound && self.sites.iter().any(|site| site.target.is_none()) {
            return Err(Error::Pending);
        }
        self.snapshot(false)
    }

    /// Like [Self::explicit_snapshot], keeping the text of every lexical
    /// reference. Open references stay open and are retried by later edits.
    pub fn explicit_snapshot_with_references(&self) -> Result<Batch> {
        self.snapshot(true)
    }

    fn snapshot(&self, references: bool) -> Result<Batch> {
        self.require_bound()?;
        let mut copy = Batch::assemble(Vec::new())?;
        copy.threads = self.threads;
        let nodes = &self.session.store.nodes()[..self.details.len()];
        let mut handles = Vec::with_capacity(nodes.len());
        for node in nodes {
            handles.push(copy.session.store.create(node.kind, node.name.clone())?);
        }
        // Slots agree with the original. Generated handles have no counterpart.
        let local = |h: Handle| handles.get(h.slot()).copied().ok_or(Error::Unsupported);
        let explicit = |h: Option<Handle>| h.map(local).transpose();
        for (src, dst) in nodes.iter().zip(copy.session.store.nodes_mut()) {
            dst.visibility = src.visibility;
            dst.short = src.short.clone();
            dst.parent = explicit(src.parent)?;
            // Completion only adds children to an explicit element.
            dst.children = src.children.iter().filter_map(|&h| local(h).ok()).collect();
            dst.target = explicit(src.target)?;
            dst.source = explicit(src.source)?;
            dst.is_end = src.is_end;
            dst.owned_as_related = src.owned_as_related;
            dst.has_name = src.has_name;
            dst.may_redefine = src.may_redefine;
        }
        let all;
        let tails = if references {
            for site in &self.sites {
                copy.sites.push(Site {
                    owner: local(site.owner)?,
                    text: site.text.clone(),
                    span: SourceSpan::ABSENT,
                    target: explicit(site.target)?,
                    path: site.path.clone(),
                    ..*site
                });
            }
            &self.dependency_tails
        } else {
            // Without lexical sites, a dependency keeps all its ends here.
            all = self.multi_ends();
            &all
        };
        for (&(edge, side), targets) in tails {
            let targets = targets.iter().map(|&h| local(h)).collect::<Result<_>>()?;
            copy.dependency_tails.insert((local(edge)?, side), targets);
        }
        copy.defaults = self.defaults.copy(local)?;
        // The handles above supersede any endpoint recorded by construction.
        copy.details = self
            .details
            .iter()
            .map(|row| {
                let stated = row.values().iter();
                let stated = stated.filter(|a| matches!(a.value, Value::Text(_) | Value::Flag(_)));
                Extra::new(SourceSpan::ABSENT, stated.cloned().collect())
            })
            .collect();
        // Completion also records inferred directions on explicit flow ends.
        for h in self.generated_flags.iter().flat_map(|x| &x.flow_directions) {
            copy.details[h.slot()]
                .values_mut()
                .retain(|a| a.field != Field::Direction);
        }
        self.share_path_ids();
        let ids = self
            .explicit_elements()
            .map(|h| self.element_id(h))
            .collect::<Result<_>>()?;
        let mut restored = RestoredIds::new(ids);
        restored.next_birth = self.creation_cursor();
        copy.supplied_ids = Some(restored);
        for (file, doc) in self.documents.iter().enumerate() {
            let source = doc.source.clone();
            // Keep the original library paths, including after a rename.
            let ids = (0..self.text_ids(file)?.len())
                .map(|i| self.library_id_at(file, i))
                .collect::<Result<Vec<_>>>()?;
            let root = local(doc.root)?;
            copy.documents.push(Document::new(
                source,
                root,
                doc.slots.clone(),
                super::identity::path_ids(ids),
            ));
        }
        copy.library_change = match self.library_change {
            Some(LibraryChange::Edited(h)) => Some(LibraryChange::Edited(local(h)?)),
            change => change,
        };
        copy.bind()?;
        Ok(copy)
    }
}
