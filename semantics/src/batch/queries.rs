//! Internal, read-only queries shared with downstream model checks.

pub use super::{
    actions::AssignmentReferent,
    domains::{featuring_types, within},
    expand::{direction, direction_of, input, specializes},
    expressions::InvocationTarget,
    featuring::Featuring,
    generals::Anchor,
    metadata::reflective_metaclass,
    structure::Side,
};
use super::{Batch, Document, Field, Site, SitePath, Value};
pub use crate::inheritance::mark_memberships;
use crate::{builder::Assignment, store::Node, Handle, Kind, Result};
use std::collections::VecDeque;

pub fn classifier_default(kind: Kind) -> Option<(&'static [&'static str], Kind)> {
    let plan = crate::defaults::defaults(kind, &Default::default());
    plan.candidates
        .first()
        .map(|base| (base.path, base.expected))
}

#[doc(hidden)]
impl Document {
    pub fn contains_slot(&self, h: Handle) -> bool {
        self.slots.contains(&h.slot())
    }
}

#[doc(hidden)]
impl Site {
    pub fn path_parts(&self) -> &[String] {
        &self.path.parts
    }
    pub fn is_global(&self) -> bool {
        self.path.global
    }
}

#[doc(hidden)]
impl Batch {
    // Uniqueness defaults to true, including for implicit features.
    pub fn is_unique(&self, feature: Handle) -> bool {
        !self.details.get(feature.slot()).is_some_and(|extra| {
            let nonunique = |a: &crate::builder::Assignment| {
                a.field == Field::IsUnique && a.value == Value::Flag(false)
            };
            extra.values().iter().any(nonunique)
        })
    }

    pub fn library_changed(&self) -> Result<bool> {
        Ok(self.changed_library()?.is_some())
    }
    pub fn thread_limit(&self) -> usize {
        self.threads
    }
    pub fn passed_names(&self) -> &std::collections::HashMap<Handle, usize> {
        &self.passed
    }
    pub fn node(&self, h: Handle) -> Result<&Node> {
        self.session.store.get(h)
    }
    pub fn nodes(&self) -> &[Node] {
        self.session.store.nodes()
    }
    pub fn handle_at(&self, i: usize) -> Result<Handle> {
        self.session.store.at(i)
    }
    pub fn explicit_count(&self) -> usize {
        self.details.len()
    }
    pub fn assignments_at(&self, h: Handle) -> Option<&[Assignment]> {
        self.details.get(h.slot()).map(super::Extra::values)
    }
    pub fn has_scope(&self, h: Handle) -> bool {
        self.session.scope_for(h).is_some()
    }
    pub fn has_imports(&self, h: Handle) -> bool {
        self.session
            .scope_for(h)
            .is_some_and(|s| !s.imports.is_empty())
    }
    pub fn lookup_prefix(&self, site: &Site, len: usize) -> Result<Option<Handle>> {
        let path = SitePath {
            parts: site
                .path
                .parts
                .get(..len)
                .ok_or(crate::Error::Missing)?
                .to_vec(),
            global: site.path.global,
        };
        let prefix = Site {
            path: path.into(),
            expected: Kind::Namespace,
            ..site.clone()
        };
        Ok(self.lookup(&prefix)?.map(|(element, _)| element))
    }
    pub fn has_lexical_member(&self, h: Handle, name: &str) -> Result<bool> {
        Ok(self
            .local(h, name, crate::lookup::Search::Lexical, None)?
            .is_some())
    }
    pub fn index_names(&self) -> impl Drop + '_ {
        self.session.index_names()
    }
    pub fn local_rows(
        &self,
        scope: Handle,
        name: &str,
        public: bool,
    ) -> Result<Vec<crate::eligibility::Member<'_>>> {
        self.session.local_rows(scope, name, public, Some(self))
    }
    pub fn stored_member_names<'a>(&'a self, node: &'a Node) -> Result<[&'a str; 2]> {
        self.session.member_names(node, node.target)
    }
    pub fn inheritance_generals(&self, h: Handle) -> Result<Vec<Handle>> {
        self.session.inheritance_generals(h)
    }
    pub fn has_inheritable_imports(&self, h: Handle) -> bool {
        self.session.has_inheritable_imports(h)
    }
    pub fn direct_redefinitions(&self, h: Handle, push: impl FnMut(Handle)) -> Result<()> {
        self.session.direct_redefinitions(h, push)
    }
    pub fn remove_redefined_members(
        &self,
        h: Handle,
        rows: &mut VecDeque<(Handle, Handle)>,
    ) -> Result<()> {
        self.session.remove_redefined_checked(
            Some(h),
            rows,
            &mut true,
            Some(&|f| self.require_redefinitions(f)),
        )
    }
    pub fn prepend_owned_members(
        &self,
        h: Handle,
        rows: &mut VecDeque<(Handle, Handle)>,
    ) -> Result<()> {
        self.session
            .prepend_owned(h, rows, &mut true, crate::inheritance::Projection::All)
    }
}
