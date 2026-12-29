//! Finalize a complete source graph before cross-document linking.
//! These passes also create elements. Keep their order deterministic so
//! ownership, source positions and local identifiers remain reproducible.
mod core;
mod multiplicity;
mod parameters;
mod ports;
mod transitions;

use super::{Build, BuildIssue, Id};
use crate::Kind;

impl Build {
    /// Rebuild relationship views without adding source-language defaults.
    /// `outside` has the metaclasses of the Ids after the last record.
    #[doc(hidden)]
    pub fn project_endpoints(&mut self, outside: &[Kind]) {
        core::project_endpoints(self, outside);
    }

    /// Apply construction defaults once. An incomplete graph is retained
    /// for diagnostics and cannot be promoted by a partial pass.
    pub fn finish(&mut self) {
        if self.finished || !self.issues.is_empty() || self.root.is_none() {
            return;
        }
        transitions::complete_transitions(self);
        core::name_memberships(self);
        transitions::add_transition_sources(self);
        core::direct_parameters(self);
        core::mark_end_features(self);
        multiplicity::add_end_multiplicities(self);
        multiplicity::add_default_multiplicities(self);
        core::set_composition(self);
        core::fill_source_ends(self);
        core::set_definition_and_usage_flags(self);
        core::protect_loop_variables(self);
        ports::complete_port_conjugations(self);
        parameters::add_omitted_inputs(self);
        self.project_endpoints(&[]);
        self.require_owners();
        self.finished = self.issues.is_empty();
    }

    // Every element but the root belongs to the tree. One without an owner
    // was accepted by the parser and then attached to nothing.
    fn require_owners(&mut self) {
        let loose = (0..).zip(&self.nodes).find_map(|(i, node)| {
            (node.owner.is_none() && self.root != Some(Id(i))).then_some((node.kind, node.span))
        });
        if let Some((kind, span)) = loose {
            self.issues.push(BuildIssue {
                rule: kind.name(),
                span,
                reason: "element without an owner",
            });
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }
}
