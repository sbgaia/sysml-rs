use super::super::inferred::TriggerReceiver;
use super::{
    Action, Anchors, Batch, Binding, Bindings, Context, Endpoint, Error, Handle, Kind, Result,
};
use std::collections::HashMap;

struct Installed {
    anchors: Anchors,
    snapshots: HashMap<Handle, Handle>,
}

impl Installed {
    fn target(&self, context: Context) -> Result<Handle> {
        match context {
            Context::Direct(h) => Ok(h),
            Context::Snapshot(variable) => {
                self.snapshots.get(&variable).copied().ok_or(Error::Missing)
            }
        }
    }

    fn feature_by(&self, b: &mut Batch, feature: Handle, context: Context) -> Result<()> {
        let target = self.target(context)?;
        let edge = b.add_edge(feature, Kind::TypeFeaturing, target, true)?;
        // Only the variable's own TypeFeaturing owns its snapshots. Values,
        // bindings and multiplicities share this target in any edit order.
        if matches!(context, Context::Snapshot(variable) if variable == feature) {
            b.attach_related(edge, target)?;
        }
        Ok(())
    }

    fn add_binding(&self, b: &mut Batch, owner: Handle, binding: &Binding) -> Result<()> {
        // KerML 8.3.4.8.3 and 8.3.4.8.8 require ownership for defaults.
        // The binding is featured by the call or constructed result, but
        // is not itself an input or a redefinition of a public feature.
        let membership = match binding.source {
            Endpoint::Existing(source) => b.binding_membership(owner, source, binding.target)?,
            Endpoint::Value(_) | Endpoint::Subject { .. } => Kind::OwningMembership,
        };
        let connector = b.owned_generated(owner, membership, Kind::BindingConnector)?;
        let endpoints = [binding.source, Endpoint::Existing(binding.target)];
        for (endpoint, position) in endpoints.into_iter().zip(self.anchors.positions) {
            let end = b.owned_generated(connector, Kind::FeatureMembership, Kind::Feature)?;
            b.session.store.nodes_mut()[end.slot()].is_end = true;
            self.add_reference(b, owner, end, endpoint)?;
            if let Some(general) = position {
                let member = b.parent(end)?.ok_or(Error::Missing)?;
                b.session.store.nodes_mut()[member.slot()].name = b.name(general)?.to_owned();
                b.add_edge(end, Kind::Redefinition, general, true)?;
            } else if let Some(participant) = self.anchors.participant {
                b.add_edge(end, Kind::Subsetting, participant, true)?;
            }
            b.add_edge(end, Kind::TypeFeaturing, connector, true)?;
        }
        if let Some(general) = self.anchors.self_links {
            b.add_edge(connector, Kind::Subsetting, general, true)?;
        }
        if binding.initial {
            let path = self.anchors.start.ok_or(Error::Missing)?;
            b.add_chain(connector, Kind::TypeFeaturing, path, true)?;
        } else {
            for &context in &binding.contexts {
                self.feature_by(b, connector, context)?;
            }
        }
        Ok(())
    }

    fn add_reference(
        &self,
        b: &mut Batch,
        owner: Handle,
        end: Handle,
        endpoint: Endpoint,
    ) -> Result<()> {
        let chain = match endpoint {
            Endpoint::Existing(target) => {
                b.add_edge(end, Kind::ReferenceSubsetting, target, false)?;
                return Ok(());
            }
            Endpoint::Value(path) => b.add_chain(end, Kind::ReferenceSubsetting, path, false)?,
            Endpoint::Subject {
                outer,
                that,
                domain,
            } => {
                let chain = b.owned_generated(end, Kind::ReferenceSubsetting, Kind::Feature)?;
                let holder = b.owned_generated(chain, Kind::FeatureChaining, Kind::Feature)?;
                b.add_edge(holder, Kind::Redefinition, that, true)?;
                b.add_edge(holder, Kind::FeatureTyping, self.target(domain)?, true)?;
                b.add_edge(holder, Kind::TypeFeaturing, owner, true)?;
                b.add_edge(chain, Kind::FeatureChaining, outer, false)?;
                chain
            }
        };
        if let Some(things) = self.anchors.things {
            b.add_edge(chain, Kind::Subsetting, things, true)?;
        }
        Ok(())
    }
}

impl Batch {
    fn owned_generated(&mut self, owner: Handle, edge: Kind, child: Kind) -> Result<Handle> {
        let relation = self.add_generated(owner, edge, false)?;
        let member = self.allocate_generated(child, child == Kind::BindingConnector)?;
        self.attach_related(relation, member)?;
        let node = &mut self.session.store.nodes_mut()[relation.slot()];
        node.source = Some(owner);
        node.target = Some(member);
        Ok(member)
    }

    pub(in crate::batch) fn install_bindings(
        &mut self,
        plans: &Bindings,
        triggers: &[TriggerReceiver],
        mut snapshots: HashMap<Handle, Handle>,
        mut selected: impl FnMut(Handle, usize) -> bool,
    ) -> Result<HashMap<Handle, Handle>> {
        snapshots.reserve(plans.snapshots.len());
        for plan in &plans.snapshots {
            if !selected(plan.variable, self.session.store.nodes().len()) {
                continue;
            }
            let feature = self.allocate_generated(Kind::Feature, false)?;
            self.session.store.nodes_mut()[feature.slot()]
                .name
                .clone_from(&plan.name);
            self.session.store.nodes_mut()[feature.slot()].has_name = true;
            self.add_edge(feature, Kind::Redefinition, plan.redefined, false)?;
            self.add_edge(feature, Kind::TypeFeaturing, plan.owner, false)?;
            snapshots.insert(plan.variable, feature);
        }
        let installed = Installed {
            anchors: plans.anchors,
            snapshots,
        };
        for &(owner, ref action) in &plans.actions {
            if !selected(owner, self.session.store.nodes().len()) {
                continue;
            }
            match action {
                Action::Binding(binding) => installed.add_binding(self, owner, binding)?,
                Action::Featuring { variable, before } => {
                    installed.feature_by(self, owner, Context::Snapshot(*variable))?;
                    if let Some(target) = before {
                        let nodes = self.session.store.nodes();
                        let at = nodes[owner.slot()].children.iter().position(|id| {
                            let edge = &nodes[id.slot()];
                            id.slot() >= self.details.len()
                                && edge.kind == Kind::TypeFeaturing
                                && edge.target == Some(*target)
                        });
                        if let Some(at) = at {
                            self.session.store.nodes_mut()[owner.slot()].children[at..]
                                .rotate_right(1);
                        }
                    }
                }
            }
        }
        for t in triggers {
            if !selected(t.owner, self.session.store.nodes().len()) {
                continue;
            }
            let slot = self.owned_generated(t.call, Kind::ParameterMembership, Kind::Feature)?;
            let nodes = self.session.store.nodes();
            let position = nodes[t.call.slot()]
                .children
                .iter()
                .position(|id| nodes[id.slot()].kind == Kind::ReturnParameterMembership)
                .ok_or(Error::Missing)?;
            self.session.store.nodes_mut()[t.call.slot()].children[position..].rotate_right(1);
            self.add_edge(slot, Kind::Redefinition, t.role, true)?;
            self.add_edge(slot, Kind::TypeFeaturing, t.call, true)?;
            installed.add_binding(
                self,
                t.owner,
                &Binding {
                    source: Endpoint::Existing(t.receiver),
                    target: slot,
                    contexts: vec![Context::Direct(t.owner)],
                    initial: false,
                },
            )?;
        }
        Ok(installed.snapshots)
    }
}
