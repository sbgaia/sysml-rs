//! Track library changes and model-only layouts.
use super::references::pending;
use super::{invalid_text, Batch, EditState, Layout};
use crate::batch::LibraryChange;
use crate::library_ids::append_name;
use crate::sources::SourceRole;
use crate::{Error, Handle, Kind, Result};
use std::io;

impl Batch {
    #[doc(hidden)]
    pub fn require_same_library(&self) -> io::Result<()> {
        if !self.is_bound() {
            return Err(super::invalid("batch has not been bound"));
        }
        let failed = |error: Error| invalid_text(format!("the model cannot be written, {error}"));
        let (change, h) = match self.changed_library().map_err(failed)? {
            None => return Ok(()),
            Some(LibraryChange::Reopened) => {
                return Err(super::invalid(
                    "the library of the model was read from JSON, which does not tell whether \
                     it was edited. Save the model with its library, or load the model alone, \
                     from its text or its own JSON, over the library files or a prepared library \
                     (libraries=)",
                ))
            }
            Some(LibraryChange::Edited(h)) => ("edits", h),
            Some(LibraryChange::Extended(h)) => ("adds a general or a domain to", h),
        };
        let id = self.element_id(h).map_err(failed)?;
        let name = match self.name(h).map_err(failed)? {
            "" => String::new(),
            name => format!(" {name:?}"),
        };
        Err(invalid_text(format!(
            "the model {change} element {id}{name} of its library, \
             so it can only be saved with its library"
        )))
    }

    /// The layout to save beside the JSON from a model-only export,
    /// refused for the same models.
    pub fn model_layout(&self) -> io::Result<Layout> {
        let edits = self.model_edit_state()?;
        let layout = self.layout();
        let mut layout = layout.map_err(|e| invalid_text(format!("there is no layout, {e}")))?;
        layout.sources.retain(|(s, ..)| s.role == SourceRole::Model);
        layout.edits = edits;
        Ok(layout)
    }

    /// Like [Self::edit_state], by position among the records that
    /// a model-only export writes.
    pub fn model_edit_state(&self) -> io::Result<EditState> {
        self.require_same_library()?;
        let mut next = 0;
        let place = |library: bool| {
            let at = (!library).then_some(next);
            next += usize::from(!library);
            at
        };
        let places: Vec<_> = self.library_slots().into_iter().map(place).collect();
        let EditState {
            implicit_multiplicities,
            empty_ends,
        } = self.edit_state();
        let rows = implicit_multiplicities.into_iter();
        let ends = empty_ends.into_iter();
        Ok(EditState {
            implicit_multiplicities: rows
                .filter_map(|[usage, edge, item]| {
                    Some([places[usage]?, places[edge]?, places[item]?])
                })
                .collect(),
            empty_ends: ends
                .filter_map(|(slot, field)| Some((places[slot]?, field)))
                .collect(),
        })
    }

    /// By slot, whether the element came with a library source, or completion
    /// added it to one that did.
    #[doc(hidden)]
    pub fn library_slots(&self) -> Vec<bool> {
        let nodes = self.session.store.nodes();
        let explicit = self.details.len();
        let mut found = vec![false; nodes.len()];
        for document in &self.documents {
            if document.source.role == SourceRole::Library {
                found[document.slots.clone()].fill(true);
            }
        }
        for slot in explicit..nodes.len() {
            let mut at = Some(slot);
            while let Some(slot) = at.filter(|&slot| slot >= explicit) {
                at = nodes[slot].parent.map(Handle::slot);
            }
            found[slot] = at.is_some_and(|slot| found[slot]);
        }
        found
    }

    /// What tells an element without a qualified name from another one that a
    /// changed library has at its position, and thus with its identity. The
    /// text leads from the nearest qualified name to the element. A step
    /// without a name has its metaclass, and one of several alike a number.
    /// None for an element with a qualified name, and for one that completion
    /// added, since no library has that. An alias also has its element.
    #[doc(hidden)]
    pub fn description(&self, h: Handle) -> Result<Option<String>> {
        let Some(mut text) = self.location_text(h)? else {
            return Ok(None);
        };
        let node = self.session.store.get(h)?;
        let element = node.target.filter(|_| node.kind == Kind::Membership);
        // The location of an alias already has the qualified name of its element.
        if let Some(element) = element.map(|h| self.location_text(h)).transpose()? {
            text.extend(element.map(|element| format!(" for {element}")));
        }
        Ok(Some(text))
    }

    fn location_text(&self, mut h: Handle) -> Result<Option<String>> {
        if h.slot() >= self.details.len() {
            return Ok(None);
        }
        let names = self.names()?;
        let nodes = self.session.store.nodes();
        // An owning membership has the path of its element.
        let element = |h: Handle| {
            let node = &nodes[h.slot()];
            let owned = node
                .target
                .filter(|_| node.kind.is_a(Kind::OwningMembership));
            owned.unwrap_or(h)
        };
        // The name of a member, or the metaclass.
        let named = |h: Handle| -> Result<std::result::Result<&str, Kind>> {
            let node = &nodes[h.slot()];
            let pair = match node.kind.is_a(Kind::Membership) {
                true => names.member(h),
                false => names.effective(h),
            };
            let kind = nodes[element(h).slot()].kind;
            let (long, short) = pending(pair)?.unwrap_or_default();
            let name = long.or(short).filter(|name| !name.is_empty());
            Ok(name.ok_or(kind))
        };
        let qualified = |h| Ok(pending(names.qualified_name(element(h)))?.flatten());
        let mut steps = Vec::new();
        let mut text = loop {
            if let Some(name) = qualified(h)? {
                break name;
            }
            let member = self.owning_relationship(h);
            h = member
                .filter(|m| nodes[m.slot()].kind.is_a(Kind::OwningMembership))
                .unwrap_or(h);
            let node = &nodes[h.slot()];
            let Some(parent) = node.parent else {
                break String::new();
            };
            let own = named(h)?;
            let mut step = String::new();
            match own {
                Ok(name) => append_name(&mut step, name),
                Err(kind) => step = format!("<{}>", kind.name()),
            }
            let (mut count, mut number) = (0, 0);
            for other in self.related_children(parent, node.owned_as_related) {
                if other.slot() < self.details.len() && named(other)? == own {
                    count += 1;
                    if other == h {
                        number = count;
                    }
                }
            }
            if count > 1 {
                step += &format!(" {number}/{count}");
            }
            if node.kind == Kind::Membership {
                if let Some(target) = node.target.map(qualified).transpose()?.flatten() {
                    step += &format!(" for {target}");
                }
            }
            steps.push(step);
            h = parent;
        };
        for step in steps.iter().rev() {
            if !text.is_empty() {
                text += "::";
            }
            text += step;
        }
        Ok((!steps.is_empty()).then_some(text))
    }

    /// Why the library is not known to be the same in every model of it.
    pub(in crate::batch) fn changed_library(&self) -> Result<Option<LibraryChange>> {
        if self.library_change.is_some() {
            return Ok(self.library_change);
        }
        // Names in the library can mean something else then. A type is
        // conjugated only by a relationship of its own.
        let semantic = self.semantic_metadata()?;
        for h in self.explicit_elements().skip(self.settled) {
            if self.came_with_library(h) {
                continue;
            }
            let node = self.session.store.get(h)?;
            let extended =
                if node.kind.is_a(Kind::Specialization) || node.kind == Kind::TypeFeaturing {
                    node.source
                } else if let Some(semantic) =
                    semantic.filter(|_| node.kind.is_a(Kind::MetadataFeature))
                {
                    match self.metadata_base(h, semantic) {
                        Ok(pair) => pair.map(|(source, _)| source),
                        Err(Error::Cycle | Error::Pending | Error::Missing) => None,
                        Err(error) => return Err(error),
                    }
                } else {
                    None
                };
            if let Some(h) = extended.filter(|&h| self.came_with_library(h)) {
                return Ok(Some(LibraryChange::Extended(h)));
            }
        }
        Ok(None)
    }
}
