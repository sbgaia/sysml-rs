use super::super::featuring::Featuring;
use super::{Anchors, Batch, Binding, Endpoint, Error, Field, Handle, Inferred, Kind, Result};
use crate::handles::HandleSet;
use crate::lists::Lists;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Context {
    Direct(Handle),
    Snapshot(Handle),
}

pub(super) struct Contexts<'a> {
    batch: &'a Batch,
    inferred: Lists,
    generals: Lists,
    pub(super) featuring: Featuring<'a>,
    snapshots: Option<Handle>,
}

impl<'a> Contexts<'a> {
    pub(super) fn new(batch: &'a Batch, rows: &[Inferred]) -> Result<Self> {
        Ok(Self {
            batch,
            generals: Inferred::targets(batch, rows, Kind::Specialization),
            inferred: Inferred::targets(batch, rows, Kind::TypeFeaturing),
            featuring: Featuring::projected(batch, rows)?,
            snapshots: batch.standard_target(&["Occurrences", "Occurrence", "snapshots"])?,
        })
    }

    fn collect(&self, feature: Handle, mut add: impl FnMut(Context)) -> Result<()> {
        let mut next = Some(feature);
        let mut seen = HandleSet::default();
        while let Some(h) = next.take() {
            if !seen.insert(h) {
                return Err(Error::Pending);
            }
            for target in self.batch.featuring_targets(h) {
                add(Context::Direct(target.ok_or(Error::Pending)?));
            }
            next = self.batch.first_chaining_feature(h)?;
            let types = self.inferred.at(h.slot());
            if !types.is_empty() {
                for &t in types {
                    add(Context::Direct(t));
                }
            } else if let Some(variable) = self.featuring.domain_origin(h)?.1 {
                add(Context::Snapshot(variable));
            }
        }
        Ok(())
    }

    pub(super) fn direct(&self, feature: Handle) -> Result<Vec<Context>> {
        let mut result = Vec::new();
        self.collect(feature, |t| {
            if !result.contains(&t) {
                result.push(t);
            }
        })?;
        Ok(result)
    }

    // A chain is identified by its complete ordered sequence. Keep missing
    // positions so an incomplete chain cannot look like a shorter one.
    fn matches_path(&self, feature: Handle, path: [Handle; 2]) -> bool {
        let b = self.batch;
        b.owned_relationships(feature, Kind::FeatureChaining)
            .map(|edge| b.session.store.nodes()[edge.slot()].target)
            .eq(path.map(Some))
    }

    pub(super) fn value_binding(
        &self,
        owner: Handle,
        target: Handle,
        edge: Handle,
        path: [Handle; 2],
        anchors: &Anchors,
    ) -> Result<Option<Binding>> {
        let b = self.batch;
        // An initial binding is valid only at that.startShot.
        let start = if b.flag(edge, Field::IsInitial) {
            Some(anchors.start.ok_or(Error::Pending)?)
        } else {
            None
        };
        // A declared value uses the feature's own domain. An omitted
        // argument uses the particular invocation or constructed result.
        let contexts = if start.is_some() {
            Vec::new()
        } else if owner == target {
            self.direct(target)?
        } else {
            vec![Context::Direct(owner)]
        };
        for binding in
            b.owned_members_of_kind(owner, Kind::OwningMembership, Kind::BindingConnector)
        {
            let related = b.binding_participants(binding)?;
            if !related.contains(&target) || !related.iter().any(|&f| self.matches_path(f, path)) {
                continue;
            }
            let actual = match self.direct(binding) {
                Ok(types) => types,
                Err(Error::Pending) => continue,
                Err(e) => return Err(e),
            };
            if let Some(start) = start {
                if actual
                    .iter()
                    .any(|t| matches!(t, Context::Direct(f) if self.matches_path(*f, start)))
                {
                    return Ok(None);
                }
            } else if actual == contexts {
                return Ok(None);
            }
        }
        Ok(Some(Binding {
            source: Endpoint::Value(path),
            target,
            contexts,
            initial: start.is_some(),
        }))
    }

    fn owner(&self, variable: Handle) -> Result<Handle> {
        let m = self.batch.parent(variable)?.ok_or(Error::Missing)?;
        self.batch.parent(m)?.ok_or(Error::Missing)
    }

    fn compatible(&self, left: Context, right: Context) -> Result<bool> {
        use Context::{Direct, Snapshot};
        if left == right {
            return Ok(true);
        }
        match (left, right) {
            (Direct(h), Direct(g)) => {
                // What one of them does not lead to, the next one need not follow.
                let mut apart = HandleSet::default();
                for &t in self.generals.at(h.slot()).iter().chain([&h]) {
                    if self.batch.specializes_apart(t, g, &mut apart)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            (Direct(_), Snapshot(_)) => Ok(false),
            (Snapshot(_), Direct(g)) => self
                .batch
                .specializes(self.snapshots.ok_or(Error::Pending)?, g),
            (Snapshot(x), Snapshot(y)) => self.batch.specializes(self.owner(x)?, self.owner(y)?),
        }
    }

    pub(super) fn common(&self, source: Handle, target: Handle) -> Result<Option<Context>> {
        let targets = self.direct(target)?;
        if targets.contains(&Context::Direct(source)) {
            return Ok(Some(Context::Direct(source)));
        }
        let sources = self.direct(source)?;
        if sources.contains(&Context::Direct(target)) {
            return Ok(Some(Context::Direct(target)));
        }
        // KerML 8.3.4.5.3. A feature without a featuring type is featured in
        // every type, so the other one decides alone.
        for (free, own, types) in [(source, &sources, &targets), (target, &targets, &sources)] {
            if !own.is_empty() {
                continue;
            }
            if self.featuring.open_default(free)? {
                return Ok(None);
            }
            'candidate: for &t in types {
                for &required in types {
                    if !self.compatible(t, required)? {
                        continue 'candidate;
                    }
                }
                return Ok(Some(t));
            }
            return Ok(None);
        }
        let mut lefts = Enclosing::new(source);
        let mut rights = Enclosing::new(target);
        for i in 0.. {
            let Some(left) = lefts.get(self, i)? else {
                break;
            };
            for k in 0.. {
                let Some(right) = rights.get(self, k)? else {
                    break;
                };
                if self.compatible(right, left)? {
                    return Ok(Some(right));
                }
            }
            for &right in &rights.found {
                if self.compatible(left, right)? {
                    return Ok(Some(left));
                }
            }
        }
        Ok(None)
    }
}

/// The contexts around a feature, immediate ones first. They reach up to the
/// outermost feature, and a common one is usually close, so read on demand.
struct Enclosing {
    first: Option<Handle>,
    found: Vec<Context>,
    seen: HashSet<Context>,
    /// Found contexts whose own contexts were read.
    read: usize,
}

impl Enclosing {
    fn new(feature: Handle) -> Self {
        Self {
            first: Some(feature),
            found: Vec::new(),
            seen: HashSet::new(),
            read: 0,
        }
    }

    fn get(&mut self, contexts: &Contexts<'_>, index: usize) -> Result<Option<Context>> {
        let b = contexts.batch;
        while self.found.len() <= index {
            let context = match self.first.take() {
                Some(h) => Context::Direct(h),
                None => {
                    let Some(&context) = self.found.get(self.read) else {
                        return Ok(None);
                    };
                    self.read += 1;
                    if matches!(context, Context::Direct(h) if !b.kind(h)?.is_a(Kind::Feature)) {
                        continue;
                    }
                    context
                }
            };
            let mut add = |t| {
                if self.seen.insert(t) {
                    self.found.push(t);
                }
            };
            match context {
                Context::Snapshot(variable) => add(Context::Direct(contexts.owner(variable)?)),
                Context::Direct(mut h) => {
                    // Valuations use the context of the feature they value,
                    // even if the expression also owns parameters.
                    if let Some(m) = b.parent(h)? {
                        if b.kind(m)? == Kind::FeatureValue {
                            h = b.parent(m)?.ok_or(Error::Pending)?;
                        }
                    }
                    contexts.collect(h, add)?;
                }
            }
        }
        Ok(Some(self.found[index]))
    }
}
