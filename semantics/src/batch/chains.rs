//! Subsettings whose targets require a new, owned, two-link feature chain.
use super::{
    cross::{ControlCrosses, Crossing},
    Batch, Field, Inferred,
};
use crate::{Handle, Kind, Result};
use std::collections::HashMap;

// The subsetting feature, then the two ordered links of the chain
// owned by its implied Subsetting.
type ChainedSubsetting = (Handle, [Handle; 2]);

impl Batch {
    pub(super) fn chained_subsettings(
        &self,
        shorthand: &HashMap<Handle, Handle>,
    ) -> Result<Vec<ChainedSubsetting>> {
        let decision = self.standard_target(&[
            "ControlPerformances",
            "DecisionPerformance",
            "outgoingHBLink",
        ])?;
        let merge =
            self.standard_target(&["ControlPerformances", "MergePerformance", "incomingHBLink"])?;
        let mut chains = Vec::new();
        for (i, node) in self.session.store.nodes().iter().enumerate() {
            if !node.kind.is_a(Kind::Feature) {
                continue;
            }
            let owner = self.session.store.at(i)?;
            match node.kind {
                Kind::FeatureChainExpression => {
                    let Some(source) = self.result_parameter(owner)? else {
                        continue;
                    };
                    // Without an input feature there is no chain to subset.
                    // An unfinished expression must not block other owners.
                    let tail = match self.source_target_feature(owner) {
                        Ok(Some(tail)) => tail,
                        Ok(None) | Err(crate::Error::Pending) => continue,
                        Err(error) => return Err(error),
                    };
                    if let Some(head) = self.owning_type(tail)? {
                        chains.push((source, [head, tail]));
                    }
                }
                Kind::TransitionUsage => {
                    if let Some(payload) = self.trigger_payload_chain(owner)? {
                        chains.push(payload);
                    }
                }
                kind if kind.is_a(Kind::Succession) && (decision.is_some() || merge.is_some()) => {
                    self.control_links(owner, shorthand, decision, merge, &mut chains)?;
                }
                _ => {}
            }
            for &id in &node.children {
                let v = self.session.store.get(id)?;
                if v.kind != Kind::FeatureValue {
                    continue;
                }
                if !self.specializes_value(owner)? {
                    break;
                }
                let Some(head) = v.target else { continue };
                if let Some(tail) = self.effective_result(head)? {
                    chains.push((owner, [head, tail]));
                }
            }
        }
        Ok(chains)
    }

    // A single succession can leave a decision and enter a merge.
    // The projected references also include the ends omitted by "then".
    fn control_links(
        &self,
        succession: Handle,
        shorthand: &HashMap<Handle, Handle>,
        decision: Option<Handle>,
        merge: Option<Handle>,
        chains: &mut Vec<ChainedSubsetting>,
    ) -> Result<()> {
        // An unfinished member of a general leaves the inherited ends open.
        let ends = match self.structural_ends(succession, false, shorthand) {
            Err(crate::Error::Pending) => return Ok(()),
            ends => ends?,
        };
        let [Some(source), Some(target)] = ends[..] else {
            return Ok(());
        };
        for (node, kind, role) in [
            (source, Kind::DecisionNode, decision),
            (target, Kind::MergeNode, merge),
        ] {
            let Some(link) = role else { continue };
            if self.kind(node)?.is_a(kind) && self.kind(link)?.is_a(Kind::Feature) {
                match self.has_chain_general(succession, node, link, true) {
                    Ok(false) => chains.push((succession, [node, link])),
                    Ok(true) | Err(crate::Error::Pending) => (),
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    // Valuation specialization applies even to default values.
    // Only a non-default value also requires a binding.
    pub(super) fn specializes_value(&self, feature: Handle) -> Result<bool> {
        Ok(self.scalar_text(feature, Field::Direction).is_none()
            && !self.explicit_specialization(feature)?)
    }

    pub(super) fn trigger_payload_chain(
        &self,
        transition: Handle,
    ) -> Result<Option<ChainedSubsetting>> {
        let mut params = 0;
        let mut payload = None;
        let mut trigger = None;
        for &id in self.children(transition)? {
            let item = self.session.store.get(id)?;
            if item.kind == Kind::ParameterMembership {
                params += 1;
                if params == 2 {
                    payload = item.target
                }
            } else if trigger.is_none()
                && item.kind == Kind::TransitionFeatureMembership
                && self.scalar_text(id, Field::Kind) == Some("trigger")
            {
                trigger = item.target;
            }
        }
        let (Some(source), Some(head)) = (payload, trigger) else {
            return Ok(None);
        };
        if !self.kind(head)?.is_a(Kind::AcceptActionUsage) {
            return Ok(None);
        }
        Ok(self
            .first_nested_feature(head, true)?
            .map(|tail| (source, [head, tail])))
    }

    // Chains embedded in these relationships are endpoints of their
    // owner. A referenced chain or an independently declared chain is a
    // completion subject in its own right.
    pub(super) fn embedded_chain(&self, h: Handle) -> Result<bool> {
        let Some(holder) = self.parent(h)? else {
            return Ok(false);
        };
        let edge = self.session.store.get(holder)?;
        if !matches!(
            edge.kind,
            Kind::Subsetting | Kind::CrossSubsetting | Kind::Disjoining
        ) {
            return Ok(false);
        }
        // The chain supplying a connector's general contributes inherited
        // ends. It is a feature that needs its own default specialization.
        if edge.kind == Kind::Subsetting
            && edge.target == Some(h)
            && matches!(edge.source, Some(source) if self.kind(source)? == Kind::Connector)
        {
            return Ok(false);
        }
        for &id in self.children(h)? {
            if self.kind(id)? == Kind::FeatureChaining {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn project_defaults(
        &self,
        mut defaults: crate::lists::Lists,
        crossings: &[Crossing],
        control: &ControlCrosses,
        chains: &[ChainedSubsetting],
        rows: &mut Vec<Inferred>,
    ) -> Result<()> {
        if defaults.is_empty() {
            return Ok(());
        }
        // Compare a default only with independent generalizations. A
        // generated chain contributes through its terminal feature.
        let mut other = HashMap::<Handle, Vec<Handle>>::new();
        for row in rows.iter() {
            if row.kind.is_a(Kind::Subsetting) {
                let edges = other.entry(row.source).or_default();
                edges.push(row.target);
                edges.extend(
                    self.feature_target(row.target)?
                        .filter(|&t| t != row.target),
                );
            }
        }
        let crossings = crossings
            .iter()
            .map(|c| (c.end, c.cross))
            .chain(control.generals());
        for (source, tail) in crossings.chain(chains.iter().map(|&(h, [_, tail])| (h, tail))) {
            other.entry(source).or_default().push(tail);
        }
        // A chain in a subsetting or disjoining supplies only its endpoint.
        for slot in self.settled..defaults.len() {
            if !defaults.at(slot).is_empty() && self.embedded_chain(self.session.store.at(slot)?)? {
                defaults.clear(slot);
            }
        }
        self.prune_defaults(&mut defaults, &other)?;
        for slot in 0..defaults.len() {
            let targets = defaults.at(slot);
            if targets.is_empty() {
                continue;
            }
            let h = self.session.store.at(slot)?;
            let kind = self.kind(h)?;
            for &t in targets {
                let target = self.kind(t)?;
                let relation = if kind.is_a(Kind::Feature) {
                    if target.is_a(Kind::Feature) {
                        Kind::Subsetting
                    } else {
                        Kind::FeatureTyping
                    }
                } else if kind.is_a(Kind::Classifier) && target.is_a(Kind::Classifier) {
                    Kind::Subclassification
                } else {
                    Kind::Specialization
                };
                rows.push(Inferred::direct(relation, h, t));
            }
        }
        Ok(())
    }
}
