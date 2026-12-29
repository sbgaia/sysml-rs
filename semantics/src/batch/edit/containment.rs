//! Keep the two ordered containment roles and derived relationship ends
//! synchronized. Every refusal precedes mutation, including expansion retirement.
use super::super::{reference_route, structure::Side, Site};
use super::{Batch, Error, Field, Handle, Kind, ListEdit, Result};
use std::collections::HashSet;

impl Batch {
    /// Move or detach a relationship. A successful no-op still starts an edit.
    pub fn edit_owned_relationship(
        &mut self,
        owner: Handle,
        edge: Option<Handle>,
        add: bool,
    ) -> Result<()> {
        let edit = if add {
            ListEdit::Add(edge)
        } else {
            ListEdit::Remove(edge)
        };
        self.edit_containment(owner, Field::OwnedRelationship, edit)
    }

    /// Edit ownedRelationship or ownedRelatedElement. A replacement moves
    /// existing children from their prior parents and retains the given order.
    /// It can hold generated children of this owner, which are left out: the
    /// next expansion derives them again.
    pub fn edit_containment(
        &mut self,
        owner: Handle,
        field: Field,
        edit: ListEdit<'_>,
    ) -> Result<()> {
        self.check_explicit(owner)?;
        let related = match field {
            Field::OwnedRelationship => false,
            Field::OwnedRelatedElement if self.kind(owner)?.is_a(Kind::Relationship) => true,
            _ => return Err(Error::WrongKind),
        };
        let written: Vec<Handle>;
        let edit = match edit {
            ListEdit::Replace(items) => {
                let derived = |&h: &Handle| {
                    self.is_generated(h) == Ok(true)
                        && self.parent(h) == Ok(Some(owner))
                        && self.session.store.nodes()[h.slot()].owned_as_related == related
                };
                written = items.iter().copied().filter(|h| !derived(h)).collect();
                ListEdit::Replace(&written)
            }
            edit => edit,
        };
        let mut library = self.edits_library(owner)?;
        let mut unique = HashSet::new();
        for &child in edit.items() {
            self.check_explicit(child)?;
            let node = self.session.store.get(child)?;
            if !related && !node.kind.is_a(Kind::Relationship) {
                return Err(Error::WrongKind);
            }
            if matches!(edit, ListEdit::Remove(_)) {
                continue;
            }
            self.session.store.check_cycle(owner, child)?;
            library = library || self.edits_library(child)?;
            if matches!(edit, ListEdit::Replace(_)) && !unique.insert(child) {
                return Err(Error::Duplicate);
            }
            // Source roots remain anchors for traversal and provenance.
            if node.parent.is_none() && self.containing_document(child)?.is_some() {
                return Err(Error::Unsupported);
            }
        }
        self.start_model_edit()?;
        self.library_dirty |= library;
        match edit {
            ListEdit::Add(Some(child)) => {
                self.move_child(child, Some(owner), related);
            }
            ListEdit::Remove(Some(child)) => {
                let node = &self.session.store.nodes()[child.slot()];
                if node.parent == Some(owner) && node.owned_as_related == related {
                    self.move_child(child, None, related);
                }
            }
            ListEdit::Replace(list) => {
                let existing: Vec<_> = self.related_children(owner, related).collect();
                for child in existing {
                    if !unique.contains(&child) {
                        self.move_child(child, None, related);
                    }
                }
                for &child in list {
                    self.move_child(child, Some(owner), related);
                }
                // A reordered list can change the first member of a relationship.
                let store = &mut self.session.store;
                let mut children = std::mem::take(&mut store.nodes_mut()[owner.slot()].children);
                children.retain(|h| store.nodes()[h.slot()].owned_as_related != related);
                if related {
                    children.extend_from_slice(list);
                } else {
                    children.splice(0..0, list.iter().copied());
                }
                store.nodes_mut()[owner.slot()].children = children;
                self.note_library_edit(owner);
                if related {
                    self.sync_member(owner);
                    self.sync_suppliers(owner, None);
                } else {
                    // The implicit multiplicity goes back behind the list.
                    self.touch(owner);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn move_child(&mut self, child: Handle, parent: Option<Handle>, related: bool) {
        let item = &self.session.store.nodes()[child.slot()];
        if item.parent == parent && item.owned_as_related == related {
            return;
        }
        self.note_move(child, parent);
        self.reparent_child(child, parent, related);
        if parent.is_some() && !related {
            self.fill_end(child);
        }
    }

    // The end that a text leaves out is the owner. Keep one that was given,
    // and one whose spelling is still open.
    fn fill_end(&mut self, edge: Handle) {
        let Some(owner) = self.owning_related_element(edge) else {
            return;
        };
        let nodes = self.session.store.nodes();
        let (kind, holder) = (nodes[edge.slot()].kind, nodes[owner.slot()].kind);
        let side = match kind {
            Kind::Annotation if holder.is_a(Kind::AnnotatingElement) => return,
            // A dependency has a list of clients, which stays as it is.
            Kind::Dependency => return,
            Kind::Annotation => Field::Target,
            _ => Field::Source,
        };
        let Some((field, expected)) = crate::builder::stored_end(kind, side) else {
            return;
        };
        let spelled =
            |(_, s): (_, &Site)| reference_route(kind, s.field).is_some_and(|r| r.write == field);
        if !holder.is_a(expected) || self.sites_of(edge).any(spelled) {
            return;
        }
        let item = &mut self.session.store.nodes_mut()[edge.slot()];
        let end = if side == Field::Source {
            &mut item.source
        } else {
            &mut item.target
        };
        end.get_or_insert(owner);
    }

    // Unlike a user's move, this keeps the provenance of implicit members.
    pub(super) fn reparent_child(&mut self, child: Handle, parent: Option<Handle>, related: bool) {
        let item = &self.session.store.nodes()[child.slot()];
        let kind = item.kind;
        let old_holder = item.parent.filter(|_| item.owned_as_related);
        self.forget_naming_edge(child);
        self.session.store.reparent(child, parent);
        self.session.store.nodes_mut()[child.slot()].owned_as_related = related && parent.is_some();
        if let Some(holder) = old_holder {
            self.sync_member(holder);
            self.sync_suppliers(holder, Some(child));
        }
        if let Some(holder) = parent.filter(|_| related) {
            self.sync_member(holder);
            self.sync_suppliers(holder, None);
        }
        if kind.is_a(Kind::Relationship) {
            self.sync_source(child);
        }
    }

    // KerML 7.2.3.1: what a dependency owns acts as a supplier.
    fn sync_suppliers(&mut self, holder: Handle, gone: Option<Handle>) {
        if self.session.store.nodes()[holder.slot()].kind != Kind::Dependency {
            return;
        }
        let key = (holder, Side::Target);
        let owned: Vec<_> = self.related_children(holder, true).collect();
        let mut tail = self.dependency_tails.remove(&key).unwrap_or_default();
        tail.retain(|h| Some(*h) != gone && !owned.contains(h));
        tail.extend(owned);
        if !tail.is_empty() {
            self.dependency_tails.insert(key, tail);
        }
    }

    pub(in crate::batch) fn expected_conjugate_name(&self, port: Handle) -> Option<String> {
        let owner = self.owner_through(port, Kind::OwningMembership, Kind::PortDefinition)?;
        let original = &self.session.store.nodes()[owner.slot()];
        crate::builder::conjugate_name(
            original.kind,
            original.has_name.then_some(original.name.as_str()),
        )
    }

    pub(in crate::batch) fn sync_conjugate_name(&mut self, membership: Handle) {
        let nodes = self.session.store.nodes();
        let item = &nodes[membership.slot()];
        if !item.kind.is_a(Kind::OwningMembership) {
            return;
        }
        let Some(port) = item
            .target
            .filter(|id| nodes[id.slot()].kind == Kind::ConjugatedPortDefinition)
        else {
            return;
        };
        let name = self.expected_conjugate_name(port);
        let item = &mut self.session.store.nodes_mut()[membership.slot()];
        item.has_name = name.is_some();
        item.name = name.unwrap_or_default();
    }

    fn sync_source(&mut self, edge: Handle) {
        let parent = self.owning_related_element(edge);
        let nodes = self.session.store.nodes_mut();
        let kind = nodes[edge.slot()].kind;
        if let Some(expected) = crate::builder::source_owner(kind) {
            nodes[edge.slot()].source = parent.filter(|p| nodes[p.slot()].kind.is_a(expected));
        } else if kind == Kind::Annotation {
            let annotator = |id: &Handle| nodes[id.slot()].kind.is_a(Kind::AnnotatingElement);
            nodes[edge.slot()].source = nodes[edge.slot()]
                .children
                .iter()
                .copied()
                .find(|id| nodes[id.slot()].owned_as_related && annotator(id))
                .or_else(|| parent.filter(annotator));
        }
        self.sync_conjugate_name(edge);
    }

    // A name or short name replaces both inherited spellings.
    pub(super) fn sync_member(&mut self, edge: Handle) {
        let kind = self.session.store.nodes()[edge.slot()].kind;
        if kind == Kind::Annotation {
            self.sync_source(edge);
        }
        let Some(expected) = crate::builder::target_member(kind) else {
            return;
        };
        let nodes = self.session.store.nodes();
        let target = self
            .related_children(edge, true)
            .next()
            .filter(|id| nodes[id.slot()].kind.is_a(expected));
        let member = target.map(|h| &nodes[h.slot()]);
        let name = member.map(|m| m.name.clone()).unwrap_or_default();
        let short = member.and_then(|m| m.short.clone());
        let has_name = member.is_some_and(|m| m.has_name);
        let holder = &mut self.session.store.nodes_mut()[edge.slot()];
        holder.target = target;
        holder.has_name = has_name;
        holder.name = name;
        holder.short = short;
        self.sync_conjugate_name(edge);
    }
}
