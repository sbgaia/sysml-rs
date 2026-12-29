//! Direction relative to a type follows the first supertype path to the
//! owning type. The same walk also answers specialization queries.
use super::{Batch, Error, Field, Handle, Kind, Result};
use crate::builder::{Assignment, Value};
use std::collections::HashSet;

// The earliest unresolved branch can change a direction even when a later
// branch proves specialization. A conjugator replaces ordinary supertypes.
struct Reach {
    reversed: Option<bool>,
    pending: bool,
}

#[derive(Clone, Copy)]
enum Walk {
    Direction,
    /// Written generals only. The answer is the same before completion.
    Explicit,
    Specialization,
    Planned,
}

fn reach(
    b: &Batch,
    start: Handle,
    target: Handle,
    excluded: &[Handle],
    walk: Walk,
) -> Result<Reach> {
    if start == target {
        return Ok(Reach {
            reversed: Some(false),
            pending: false,
        });
    }
    // A membership-only request promises direction only on installed paths.
    let model_scope = b
        .generated_flags
        .as_ref()
        .is_some_and(|flags| matches!(flags.request(), super::Request::Model(..)));
    let mut pending = false;
    let mut stack = vec![(Some(start), false)];
    let mut seen: HashSet<_> = excluded.iter().copied().collect();
    // Exclusions filter successors. The receiver is always visited.
    seen.remove(&start);
    while let Some((next, reversed)) = stack.pop() {
        let Some(h) = next else {
            pending = true;
            continue;
        };
        if !seen.insert(h) {
            continue;
        }
        if h == target {
            return Ok(Reach {
                reversed: Some(reversed),
                pending,
            });
        }
        let explicit = matches!(walk, Walk::Explicit);
        pending |= !explicit && b.open_route(h, target)?;
        let at = stack.len();
        b.append_supertypes(h, explicit, reversed, &mut stack)?;
        match walk {
            Walk::Explicit => (),
            Walk::Direction if b.supertypes_ready(h)? => (),
            Walk::Direction if !model_scope || b.body_complete(h) => pending = true,
            Walk::Direction | Walk::Planned if !b.body_complete(h) => {
                let kind = b.kind(h)?;
                if kind.is_a(Kind::Feature) {
                    // Membership installation includes this feature's direct
                    // specializations and chains. Check each successor in turn,
                    // keeping uninstalled or deferred inputs pending.
                    pending |= !b.installed(h);
                } else if !kind.is_a(Kind::Classifier) {
                    pending = true;
                } else if !b.installed(h) && !stack.get(at).is_some_and(|&(_, r)| r != reversed) {
                    // Classifier defaults follow authored edges in direct plan
                    // order. Conjugation replaces both, even without a target.
                    stack.extend(
                        b.planned_classifier_generals(h)
                            .iter()
                            .map(|&t| (Some(t), reversed)),
                    );
                }
            }
            _ => pending |= !b.body_complete(h),
        }
        stack[at..].reverse();
    }
    Ok(Reach {
        reversed: None,
        pending,
    })
}

pub fn specializes(b: &Batch, context: Handle, general: Handle) -> Result<bool> {
    specialization(b, context, general, Walk::Specialization)
}

fn specialization(b: &Batch, context: Handle, general: Handle, walk: Walk) -> Result<bool> {
    let path = reach(b, context, general, &[], walk)?;
    if path.reversed.is_some() {
        Ok(true)
    } else if path.pending {
        Err(Error::Pending)
    } else {
        Ok(false)
    }
}

#[doc(hidden)]
pub fn direction(b: &Batch, h: Handle) -> Option<&str> {
    b.scalar_text(h, Field::Direction)
}

#[doc(hidden)]
pub fn input(b: &Batch, h: Handle) -> bool {
    matches!(direction(b, h), Some("in" | "inout"))
}

pub fn direction_of(b: &Batch, context: Handle, feature: Handle) -> Result<Option<&str>> {
    direction_excluding(b, context, feature, &[])
}

pub(in crate::batch) fn direction_excluding<'a>(
    b: &'a Batch,
    context: Handle,
    feature: Handle,
    excluded: &[Handle],
) -> Result<Option<&'a str>> {
    let dir = b.direction_text(feature)?;
    relative_direction(b, context, feature, dir, excluded, Walk::Direction)
}

fn relative_direction<'a>(
    b: &'a Batch,
    context: Handle,
    feature: Handle,
    dir: Option<&'a str>,
    excluded: &[Handle],
    walk: Walk,
) -> Result<Option<&'a str>> {
    let (Some(dir), Some(owner)) = (dir, b.owning_type(feature)?) else {
        return Ok(None);
    };
    // Membership planning falls back to full completion for flow ends,
    // whose nested directions are inferred.
    let path = reach(b, context, owner, excluded, walk)?;
    if path.pending {
        return Err(Error::Pending);
    }
    Ok(path.reversed.map(|reversed| match (reversed, dir) {
        (true, "in") => "out",
        (true, "out") => "in",
        _ => dir,
    }))
}

impl Batch {
    // A partial plan already contains all direct defaults of non-feature
    // classifiers. Read these without exposing uninstalled relationships.
    pub(in crate::batch) fn planned_specialization(
        &self,
        receiver: Handle,
        target: Handle,
    ) -> Result<bool> {
        let start = self.specialization_source(receiver)?;
        let walk = if self.is_partially_expanded() {
            Walk::Planned
        } else {
            Walk::Specialization
        };
        specialization(self, start, target, walk)
    }

    // Conjugation replaces all ordinary generals. Keep a missing target
    // in the walk, since its position can affect inherited direction.
    pub(in crate::batch) fn append_supertypes(
        &self,
        h: Handle,
        exclude_implied: bool,
        reversed: bool,
        into: &mut Vec<(Option<Handle>, bool)>,
    ) -> Result<()> {
        let start = into.len();
        let mut last = None;
        for &id in self.children(h)? {
            let edge = self.session.store.get(id)?;
            if edge.owned_as_related || edge.source.is_some_and(|s| s != h) {
                continue;
            }
            if edge.kind.is_a(Kind::Conjugation) {
                into.truncate(start);
                into.push((edge.target, !reversed));
                return Ok(());
            }
            if edge.kind.is_a(Kind::Specialization) && edge.source == Some(h) {
                if !exclude_implied || !self.is_implied(id)? {
                    into.push((edge.target, reversed));
                }
            } else if edge.kind == Kind::FeatureChaining {
                last = Some(edge.target);
            }
        }
        if !exclude_implied && self.completion_deferred(h) {
            self.append_withheld(h, reversed, into);
        }
        if let Some(t) = last {
            into.push((t, reversed));
        }
        Ok(())
    }

    // Typings, redefinitions, then the other generals, as when installed.
    fn append_withheld(&self, h: Handle, reversed: bool, into: &mut Vec<(Option<Handle>, bool)>) {
        let generals = self.session.library_generals.get(h).unwrap_or_default();
        let is_feature = |t: &Handle| {
            self.session.store.nodes()[t.slot()]
                .kind
                .is_a(Kind::Feature)
        };
        let (typings, others) = generals.split_at(generals.partition_point(|t| !is_feature(t)));
        let redefined = self.session.role_redefinitions.get(&h);
        for &t in typings
            .iter()
            .chain(redefined.into_iter().flatten())
            .chain(others)
        {
            into.push((Some(t), reversed));
        }
    }

    /// The direction that is written or that a flow end gives its feature.
    #[doc(hidden)]
    pub fn direction_text(&self, h: Handle) -> Result<Option<&str>> {
        if let Some(text) = direction(self, h) {
            return Ok(Some(text));
        }
        let Some(end) = self.owning_type(h)? else {
            return Ok(None);
        };
        if self.kind(end)? != Kind::FlowEnd {
            return Ok(None);
        }
        self.require_bound()?;
        let found = self.flow_direction(end)?;
        Ok(found.filter(|(f, _)| *f == h).map(|(_, text)| text))
    }

    /// Drop the directions in the records at `first` and later that a flow end
    /// gives its feature. No text can write one there (SysML 8.2.2.16, note 1),
    /// so it has to follow later edits of the redefined feature.
    pub(in crate::batch) fn drop_flow_directions(&mut self, first: usize) -> Result<()> {
        for slot in first..self.details.len() {
            let values = self.details[slot].values();
            let Some(at) = values.iter().position(|a| a.field == Field::Direction) else {
                continue;
            };
            let h = self.session.store.at(slot)?;
            let stated = self.details[slot].values_mut().remove(at);
            let derived = match self.direction_text(h) {
                Err(Error::Pending) => None,
                found => found?,
            };
            if !matches!(&stated.value, Value::Text(text) if derived == Some(text)) {
                self.details[slot].values_mut().insert(at, stated);
            }
        }
        Ok(())
    }

    // The feature nested in a flow end takes its first redefinition's
    // direction as seen from that end. Its generals must be installed first,
    // unless the written ones lead to the target.
    pub(in crate::batch) fn flow_direction(&self, end: Handle) -> Result<Option<(Handle, &str)>> {
        let Some(member) = self.related_children(end, false).find(|id| {
            self.session.store.nodes()[id.slot()]
                .kind
                .is_a(Kind::FeatureMembership)
        }) else {
            return Ok(None);
        };
        let feature = self
            .session
            .store
            .get(member)?
            .target
            .ok_or(Error::Pending)?;
        if feature.slot() >= self.details.len() || direction(self, feature).is_some() {
            return Ok(None);
        }
        let Some(edge) = self.flow_redefinition(end)? else {
            return Ok(None);
        };
        let target = self.session.store.get(edge)?.target;
        let target = target.ok_or(Error::Pending)?;
        let dir = direction(self, target);
        let along = |walk| relative_direction(self, end, target, dir, &[], walk);
        let value = match along(Walk::Explicit)? {
            None => along(Walk::Direction)?,
            found => found,
        };
        Ok(value.map(|value| (feature, value)))
    }

    pub(super) fn complete_flow_directions(&mut self) -> Result<()> {
        // Stage all changes so a failed completion leaves source fields intact.
        let mut assignments = Vec::new();
        for (i, node) in self.session.store.nodes()[..self.details.len()]
            .iter()
            .enumerate()
        {
            if node.kind == Kind::FlowEnd {
                let end = self.session.store.at(i)?;
                if self.completion_deferred(end) {
                    continue;
                }
                match self.flow_direction(end) {
                    Ok(Some((h, value))) => assignments.push((h, value.to_owned())),
                    Ok(None) | Err(Error::Pending) => (),
                    Err(e) => return Err(e),
                }
            }
        }
        let expansion = self.generated_flags.as_mut().ok_or(Error::Dirty)?;
        for (h, value) in assignments {
            self.details[h.slot()].values_mut().push(Assignment {
                field: Field::Direction,
                value: Value::Text(value),
            });
            expansion.flow_directions.push(h);
        }
        Ok(())
    }
}
