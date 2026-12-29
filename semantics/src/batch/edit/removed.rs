//! What an edit took out of the model, and the references that lead to it.
use super::{Batch, Handle, Kind};
use std::collections::BTreeMap;

impl Batch {
    /// Whether a source contains the element. A new element belongs to none
    /// until an edit attaches it, and a detached one until it is attached again.
    pub fn is_in_model(&self, h: Handle) -> bool {
        self.containing_document(h).is_ok_and(|d| d.is_some())
    }

    /// Each relationship of a source with an end that belongs to no source, since
    /// it was detached or never attached, and the index of its reference in
    /// [Batch::references] if the end has a spelling.
    pub fn removed_targets(&self) -> Vec<(Handle, Handle, Option<usize>)> {
        let nodes = self.session.store.nodes();
        let mut roots = self
            .explicit_elements()
            .filter(|h| nodes[h.slot()].parent.is_none());
        if roots.all(|h| self.is_in_model(h)) {
            return Vec::new();
        }
        let mut found = BTreeMap::new();
        let mut note = |edge: Handle, end: Option<Handle>, site: Option<usize>| {
            if let Some(end) = end.filter(|&h| !self.is_in_model(h) && self.is_in_model(edge)) {
                let place = found.entry((edge.slot(), end.slot()));
                place.or_insert((edge, end, site));
            }
        };
        for (i, site) in self.sites.iter().enumerate() {
            note(site.owner, site.target, Some(i));
        }
        for (&(edge, _), ends) in &self.dependency_tails {
            for &end in ends {
                note(edge, Some(end), None);
            }
        }
        for edge in self.explicit_elements() {
            let node = &nodes[edge.slot()];
            if node.kind.is_a(Kind::Relationship) {
                note(edge, node.source, None);
                note(edge, node.target, None);
            }
        }
        found.into_values().collect()
    }
}
