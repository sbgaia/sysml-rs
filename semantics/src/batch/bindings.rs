//! Binding connectors and shared snapshot contexts. Select against the
//! unexpanded graph. Install the selected relationships in containment order.
mod cache;
mod contexts;
mod defaults;
mod install;
mod lookups;
mod snapshots;
mod subjects;

use super::{
    inferred::{Deferred, Undecided},
    shared::leading,
    Batch, Field, Inferred, LinkProperty,
};
use crate::{Error, Handle, Kind, Result};
use contexts::{Context, Contexts};
use snapshots::Snapshot;

#[derive(Clone)]
struct Binding {
    source: Endpoint,
    target: Handle,
    contexts: Vec<Context>,
    initial: bool,
}

#[derive(Clone)]
enum Action {
    Binding(Binding),
    Featuring {
        variable: Handle,
        before: Option<Handle>,
    },
}

impl Action {
    fn needs_snapshot(&self, unavailable: impl Fn(Handle) -> bool) -> bool {
        let missing = |context: &Context| matches!(context, Context::Snapshot(variable) if unavailable(*variable));
        match self {
            Self::Featuring { variable, .. } => unavailable(*variable),
            Self::Binding(binding) => {
                binding.contexts.iter().any(missing)
                    || matches!(&binding.source, Endpoint::Subject { domain, .. } if missing(domain))
            }
        }
    }
}

pub(super) struct Bindings {
    anchors: Anchors,
    /// The first default value, whose uses need bindings of their own.
    default: Option<Handle>,
    snapshots: Vec<Snapshot>,
    actions: Vec<(Handle, Action)>,
}

impl Batch {
    // The trigger, behavior call and result-expression constraints quantify
    // over ownedFeature. An ordinary reference binding uses ownedMember.
    pub(super) fn binding_membership(
        &self,
        owner: Handle,
        source: Handle,
        target: Handle,
    ) -> Result<Kind> {
        let feature = match self.kind(owner)? {
            Kind::AcceptActionUsage => true,
            Kind::InvocationExpression if source == owner => true,
            _ if self
                .owned_relationships(owner, Kind::ResultExpressionMembership)
                .next()
                .is_some() =>
            {
                self.effective_result(owner)? == Some(target)
            }
            _ => false,
        };
        Ok(if feature {
            Kind::FeatureMembership
        } else {
            Kind::OwningMembership
        })
    }

    // An unsettled endpoint cannot establish that an authored binding
    // already satisfies a requirement. Keep checking the other bindings.
    fn binding_participants(&self, binding: Handle) -> Result<Vec<Handle>> {
        match self.links(binding, LinkProperty::RelatedFeature) {
            Err(Error::Pending | Error::Cycle) => Ok(Vec::new()),
            result => result,
        }
    }

    // Binding ends are interchangeable. An omitted satisfying feature
    // defaults to "that" only if the subject has no other binding.
    pub(super) fn propose_binding(
        &self,
        owner: Handle,
        source: Handle,
        target: Handle,
        rows: &mut Vec<Inferred>,
    ) -> Result<()> {
        let membership = self.binding_membership(owner, source, target)?;
        for binding in self.owned_members_of_kind(owner, membership, Kind::BindingConnector) {
            let related = self.binding_participants(binding)?;
            if related.contains(&source)
                && (related.contains(&target)
                    || self.kind(owner)? == Kind::SatisfyRequirementUsage
                        && related.iter().any(|&f| f != source))
            {
                return Ok(());
            }
        }
        rows.push(Inferred {
            owner,
            kind: Kind::BindingConnector,
            source,
            target,
        });
        Ok(())
    }

    // Keep creation order deterministic. Children precede their owner, in member order.
    // The actions of settled elements are in this order already.
    fn completion_order(&self) -> Result<Vec<usize>> {
        let mut ordinal = self.details.len();
        let mut order = vec![0; ordinal];
        // Counted from the end, an owner comes before its last child.
        let roots = self.documents.iter().map(|doc| doc.root);
        let mut work: Vec<_> = roots.filter(|h| h.slot() >= self.settled).collect();
        while let Some(h) = work.pop() {
            ordinal -= 1;
            order[h.slot()] = ordinal;
            work.extend(self.children(h)?);
        }
        Ok(order)
    }

    pub(super) fn binding_plan(
        &self,
        rows: &[Inferred],
        deferred: &mut Deferred,
        threads: usize,
    ) -> Result<Bindings> {
        let anchors = Anchors::read(self)?;
        let contexts = Contexts::new(self, rows)?;
        let lookups = self.binding_lookups(rows, &contexts, &anchors, threads)?;
        let mut actions = lookups.actions;
        let default = lookups.default;
        for h in lookups.bindings {
            deferred.binding(h);
        }
        for h in lookups.generals {
            deferred.general(h, Undecided::General);
        }
        if default.is_some() {
            self.default_bindings(&anchors, &contexts, &mut actions, deferred)?;
        }
        self.subject_bindings(&anchors, &contexts, &mut actions, deferred)?;
        let mut snapshots = self.snapshot_plans(&contexts, &mut actions, deferred)?;
        if !deferred.is_empty() {
            loop {
                // A Usage can lose its occurrence context when its owner
                // or a general has an unresolved value. Recheck each path.
                for plan in &snapshots {
                    if !deferred.contains(plan.variable)
                        && self.kind(plan.variable)?.is_a(Kind::Usage)
                        && !contexts
                            .featuring
                            .retains_occurrence(plan.owner, deferred)?
                    {
                        deferred.domain(plan.variable);
                    }
                }
                let count = snapshots.len();
                snapshots.retain(|p| !deferred.contains(p.variable));
                if snapshots.len() == count {
                    break;
                }
                // A consumer can itself own a snapshot used by other bindings.
                for (owner, action) in &actions {
                    if action.needs_snapshot(|v| deferred.contains(v)) {
                        deferred.binding(*owner);
                    }
                }
            }
            for (owner, action) in &actions {
                if matches!(action, Action::Featuring { .. }) && deferred.contains(*owner) {
                    deferred.domain(*owner);
                }
            }
            actions.retain(|(owner, _)| !deferred.contains(*owner));
        }
        if !snapshots.is_empty() {
            let order = self.completion_order()?;
            let open = actions.partition_point(|(owner, _)| owner.slot() < self.settled);
            actions[open..].sort_by_key(|(owner, _)| order[owner.slot()]);
        }
        Ok(Bindings {
            anchors,
            default,
            snapshots,
            actions,
        })
    }
}
#[derive(Clone, Copy)]
enum Endpoint {
    Existing(Handle),
    Value([Handle; 2]),
    Subject {
        outer: Handle,
        that: Handle,
        domain: contexts::Context,
    },
}

#[derive(Clone, Copy)]
struct Anchors {
    self_links: Option<Handle>,
    positions: [Option<Handle>; 2],
    participant: Option<Handle>,
    things: Option<Handle>,
    that: Option<Handle>,
    start: Option<[Handle; 2]>,
}

impl Anchors {
    fn read(b: &Batch) -> Result<Self> {
        let feature = |path: &[&str]| -> Result<Option<Handle>> {
            let Some(t) = b.standard_target(path)? else {
                return Ok(None);
            };
            Ok(b.kind(t)?.is_a(Kind::Feature).then_some(t))
        };
        let that = feature(&["Base", "things", "that"])?;
        Ok(Self {
            that,
            self_links: feature(&["Links", "selfLinks"])?,
            positions: [
                feature(&["Links", "selfLinks", "thisThing"])?,
                feature(&["Links", "selfLinks", "sameThing"])?,
            ],
            participant: feature(&["Links", "Link", "participant"])?,
            things: feature(&["Base", "things"])?,
            start: that
                .zip(feature(&["Occurrences", "Occurrence", "startShot"])?)
                .map(|(first, second)| [first, second]),
        })
    }
}

impl Bindings {
    /// The bindings of the elements before this slot.
    pub(super) fn leading(&self, slots: usize) -> Self {
        Self {
            anchors: self.anchors,
            default: self.default.filter(|h| h.slot() < slots),
            snapshots: leading(&self.snapshots, slots, |s| s.variable),
            actions: leading(&self.actions, slots, |&(owner, _)| owner),
        }
    }

    pub(super) fn has_snapshots(&self) -> bool {
        !self.snapshots.is_empty()
    }

    /// The elements that each owner needs for its bindings.
    pub(super) fn add_inputs(&self, inputs: &mut Vec<(Handle, Handle)>) {
        let handle = |context: Context| match context {
            Context::Direct(h) | Context::Snapshot(h) => h,
        };
        for s in &self.snapshots {
            inputs.extend([(s.variable, s.owner), (s.variable, s.redefined)]);
        }
        for (owner, action) in &self.actions {
            let mut add = |h| inputs.push((*owner, h));
            match action {
                Action::Featuring { variable, .. } => add(*variable),
                Action::Binding(b) => {
                    add(b.target);
                    b.contexts.iter().copied().map(handle).for_each(&mut add);
                    match b.source {
                        Endpoint::Existing(h) => add(h),
                        Endpoint::Value(pair) => pair.into_iter().for_each(add),
                        Endpoint::Subject {
                            outer,
                            that,
                            domain,
                        } => [outer, that, handle(domain)].into_iter().for_each(add),
                    }
                }
            }
        }
    }

    pub(super) fn missing_snapshot(&self, selected: &[bool]) -> bool {
        self.actions
            .iter()
            .any(|(h, a)| selected[h.slot()] && a.needs_snapshot(|v| !selected[v.slot()]))
    }
}
