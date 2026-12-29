//! A succession contributes once in each connected direction. Its written
//! brackets constrain the crossing feature, independently of the end itself.
use super::multiplicity::range_matches;
use super::setup::Census;
use super::{known, Batch, Checks, Code, Error, Field, Handle, Kind, Result};
use std::collections::HashMap;
use sysml_semantics::batch::evaluation::UnlimitedNatural;

#[derive(Clone, Default)]
pub(super) struct Incident {
    incoming: Vec<[Handle; 2]>,
    outgoing: Vec<[Handle; 2]>,
}

/// The successions at each control node, and those with an end whose name is
/// still unresolved. Such an end can turn out to be any accessible node.
#[derive(Default)]
pub(super) struct Successions {
    by_node: HashMap<Handle, Incident>,
    open: Incident,
}

impl Successions {
    pub(super) fn at(&self, b: &Batch, node: Handle) -> Result<[Incident; 2]> {
        let possible = |edges: &[[Handle; 2]], index: usize| -> Result<Vec<_>> {
            let mut kept = Vec::new();
            for &ends in edges {
                match b.can_access(ends[index], node) {
                    Ok(false) => (),
                    Ok(true) => kept.push(ends),
                    Err(open!()) if !shares_context(b, ends, index, node)? => (),
                    Err(open!()) => kept.push(ends),
                    Err(error) => return Err(error),
                }
            }
            Ok(kept)
        };
        let open = Incident {
            incoming: possible(&self.open.incoming, 1)?,
            outgoing: possible(&self.open.outgoing, 0)?,
        };
        Ok([self.by_node.get(&node).cloned().unwrap_or_default(), open])
    }
}

/// Whether the succession can have a node at this end although its domain is
/// not known. The domain is common to both participants. So the node has none
/// itself, or belongs to a type around the succession or around the other
/// participant, or to a domain that is written for one of these two. Without
/// an owning type the succession also takes the domain of the node, if the
/// other participant is featured there.
fn shares_context(b: &Batch, ends: [Handle; 2], index: usize, node: Handle) -> Result<bool> {
    let mut written = b.owned_relationships(ends[1 - index], Kind::ReferenceSubsetting);
    let other = match written.next() {
        Some(id) => b.nodes()[id.slot()].target,
        None => None,
    };
    let Some(other) = other else { return Ok(true) };
    let Some(first) = known(b.first_chaining_feature(other))? else {
        return Ok(true);
    };
    let first = first.unwrap_or(other);
    let featured = |feature, context| -> Result<bool> {
        Ok(known(b.is_featured_within(feature, context))? != Some(false))
    };
    let within = |context| featured(node, context);
    if within(None)? {
        return Ok(true);
    }
    let succession = b.structural_owner(ends[index]);
    if let Some(link) = succession {
        if b.owning_type(link)?.is_none() && b.featuring_targets(link).next().is_none() {
            let Some(domains) = known(b.featuring_types(node))? else {
                return Ok(true);
            };
            for t in domains {
                if featured(other, Some(t))? {
                    return Ok(true);
                }
            }
        }
    }
    for start in succession.into_iter().chain([first]) {
        for domain in b.featuring_targets(start) {
            if domain.is_none() || within(domain)? {
                return Ok(true);
            }
        }
    }
    for start in [ends[index], first] {
        let mut around = b.structural_owner(start);
        while let Some(t) = around {
            // A succession and its transition are no context of its ends.
            let kind = b.kind(t)?;
            let link = kind.is_a(Kind::Succession) || kind.is_a(Kind::TransitionUsage);
            if kind.is_a(Kind::Type) && !link && within(Some(t))? {
                return Ok(true);
            }
            around = b.structural_owner(t);
        }
    }
    Ok(false)
}

fn unresolved(b: &Batch, end: Handle) -> Result<bool> {
    let mut written = b.owned_relationships(end, Kind::ReferenceSubsetting);
    match written.next() {
        Some(id) => Ok(b.nodes()[id.slot()].target.is_none()),
        None => b.open_omitted_end(end),
    }
}

pub(super) fn successions(b: &Batch, census: &Census) -> Result<Successions> {
    let mut found = Successions::default();
    let unexpanded = !b.is_expanded() && !b.is_partially_expanded();
    // A flow alone can already make this query fail, so do not ask only for
    // successions.
    let implicit: HashMap<_, _> = if unexpanded && census.omits_ends {
        b.succession_references()?.into_iter().collect()
    } else {
        HashMap::new()
    };
    for &slot in &census.successions {
        let succession = b.handle_at(slot)?;
        if b.containing_document(succession)?.is_none() {
            continue;
        }
        let Some(ends) = known(b.end_prefix(succession, 2))? else {
            // Its inherited ends are not known, so any node can be one. The
            // succession stands for them.
            found.open.outgoing.push([succession; 2]);
            found.open.incoming.push([succession; 2]);
            continue;
        };
        let [source, target, ..] = ends[..] else {
            continue;
        };
        let ends = [source, target];
        for end in ends {
            let entry = match b.succession_node(end, &implicit)? {
                Some(node) if b.kind(node)?.is_a(Kind::ControlNode) => {
                    found.by_node.entry(node).or_default()
                }
                None if unresolved(b, end)? => &mut found.open,
                _ => continue,
            };
            if end == source {
                entry.outgoing.push(ends);
            } else {
                entry.incoming.push(ends);
            }
        }
    }
    Ok(found)
}

#[derive(Clone, Copy)]
enum Side {
    Source,
    Target,
}

impl Checks<'_> {
    pub(super) fn control(
        &mut self,
        node: Handle,
        kind: Kind,
        [edges, open]: [Incident; 2],
    ) -> Result<()> {
        use Code::*;
        use Side::*;
        let b = self.batch;
        if !b.flag(node, Field::IsComposite) {
            self.error(
                node,
                ControlNodeIsComposite,
                "This control node is a reference. It must be composite.",
            )?;
        }
        let action_owner = match b.parent(node)? {
            Some(m) if b.kind(m)?.is_a(Kind::FeatureMembership) => match b.parent(m)? {
                Some(owner) => {
                    let k = b.kind(owner)?;
                    k.is_a(Kind::ActionDefinition) || k.is_a(Kind::ActionUsage)
                }
                None => false,
            },
            _ => false,
        };
        if !action_owner {
            self.error(
                node,
                ControlNodeOwningType,
                "A control node requires an action definition or action usage as its owning type.",
            )?;
        }
        let incoming = [edges.incoming.as_slice(), &open.incoming];
        let outgoing = [edges.outgoing.as_slice(), &open.outgoing];
        self.ranges(node, ControlNodeIncomingSuccessions, incoming, Target, 1)?;
        self.ranges(node, ControlNodeOutgoingSuccessions, outgoing, Source, 1)?;
        match kind {
            Kind::DecisionNode => {
                self.degree(node, DecisionNodeIncomingSuccessions, incoming, "incoming")?;
                self.ranges(node, DecisionNodeOutgoingSuccessions, outgoing, Target, 0)
            }
            Kind::ForkNode => {
                self.degree(node, ForkNodeIncomingSuccessions, incoming, "incoming")?;
                self.ranges(node, ForkNodeOutgoingSuccessions, outgoing, Target, 1)
            }
            Kind::JoinNode => {
                self.degree(node, JoinNodeOutgoingSuccessions, outgoing, "outgoing")?;
                self.ranges(node, JoinNodeIncomingSuccessions, incoming, Source, 1)
            }
            Kind::MergeNode => {
                self.degree(node, MergeNodeOutgoingSuccessions, outgoing, "outgoing")?;
                self.ranges(node, MergeNodeIncomingSuccessions, incoming, Source, 0)
            }
            _ => Ok(()),
        }
    }

    fn degree(
        &mut self,
        node: Handle,
        code: Code,
        [edges, open]: [&[[Handle; 2]]; 2],
        direction: &str,
    ) -> Result<()> {
        let count = edges.len();
        if count <= 1 && count + open.len() > 1 {
            self.undecided(
                node,
                code,
                format!("An unresolved name can add an {direction} succession to this node."),
            )?;
        }
        if count > 1 {
            self.error(
                node,
                code,
                format!("This node has {count} {direction} successions. It permits at most one."),
            )?;
        }
        Ok(())
    }

    fn ranges(
        &mut self,
        node: Handle,
        code: Code,
        [edges, open]: [&[[Handle; 2]]; 2],
        side: Side,
        lower: i128,
    ) -> Result<()> {
        let (index, label) = match side {
            Side::Source => (0, "source"),
            Side::Target => (1, "target"),
        };
        let bounds = if lower == 1 { "[1]" } else { "[0..1]" };
        // Suitable bounds decide the check whatever the open name refers to.
        let mut pending = open
            .iter()
            .any(|ends| crossing(self.batch, ends[index], lower) != Ok(true));
        for ends in edges {
            match crossing(self.batch, ends[index], lower) {
                Ok(true) => {}
                Ok(false) => {
                    return self.error(
                        node,
                        code,
                        format!("A succession of this node must have multiplicity {bounds} at its {label}."),
                    );
                }
                Err(open!()) => pending = true,
                Err(error) => return Err(error),
            }
        }
        if pending {
            self.undecided(
                node,
                code,
                "The multiplicity that a succession of this node has at one end is not known.",
            )?;
        }
        Ok(())
    }
}

fn crossing(b: &Batch, end: Handle, lower: i128) -> Result<bool> {
    // When the brackets are omitted, the role determines the default bounds.
    let Some(cross) = b.crossed_feature(end)? else {
        return Ok(true);
    };
    match b.multiplicity(cross)? {
        None => Ok(true),
        Some(mult) if b.kind(mult)? == Kind::MultiplicityRange => range_matches(b, mult, lower),
        // SysML 8.4.13.4 also accepts a subset of Base::exactlyOne or zeroOrOne.
        Some(mult) => {
            let lower = lower.try_into().map_err(|_| Error::WrongKind)?;
            b.multiplicity_has_bounds(mult, lower, UnlimitedNatural::Natural(1))
        }
    }
}
