//! Validate every type against one immutable graph. Reuse an ancestor's
//! inheritable memberships across descendants, and remember one group of plain variants.
use super::{Batch, Checks, Error, Field, Handle, Kind, Result};
use std::collections::{HashMap, HashSet, VecDeque};

pub(super) type Members = VecDeque<(Handle, Handle)>;

#[derive(Default)]
pub(super) struct Parents {
    ancestors: HashMap<Handle, Option<Members>>,
    cyclic: HashSet<Handle>,
    /// For the types of a cycle, whether a missing name can add to them.
    open_cycles: HashMap<Handle, bool>,
    seen: Vec<u64>,
    checked_variants: Option<(Kind, Vec<Handle>)>,
    pub(super) incomplete_names: HashSet<Handle>,
}

impl Checks<'_> {
    pub(super) fn check_members(&mut self, h: Handle, kind: Kind) -> Result<()> {
        let b = self.batch;
        let variant = self.parents.variant_generals(b, h, kind)?;
        if variant.is_some() && self.parents.checked_variants == variant {
            return Ok(());
        }
        let inherited = self.parents.inherited(b, h)?;
        let before = self.findings.len();
        self.namespace(h, inherited.as_ref())?;
        self.subjects(h, kind, inherited.as_ref())?;
        self.results(h, kind, inherited.as_ref())?;
        self.composition(h, kind, inherited.as_ref())?;
        if kind.is_a(Kind::MetadataFeature) {
            self.metadata_type(h)?;
            self.metadata_annotation(h, inherited.as_ref())?;
            self.metadata_body(h)?;
            self.metadata_base_type(h)?;
        }
        if kind.is_a(Kind::Association) || kind.is_a(Kind::Connector) {
            self.link(h, kind, inherited.is_some())?;
        }
        // A composite inherited feature can require checking the individual
        // receiver's ancestry. Never reuse an open or conflicting result.
        if variant.is_some()
            && !self.in_implied
            && !b.is_implied(h)?
            && self.findings.len() == before
            && !self.parents.cyclic.contains(&h)
            && !self.parents.incomplete_names.contains(&h)
            && inherited.as_ref().is_some_and(|rows| {
                kind == Kind::PartUsage || rows.iter().all(|&(_, t)| !b.flag(t, Field::IsComposite))
            })
        {
            self.parents.checked_variants = variant;
        }
        Ok(())
    }
}

impl Parents {
    // All plain variants of a definition inherit the same memberships if
    // they have the same generals. No local members can mask any of them.
    fn variant_generals(
        &self,
        b: &Batch,
        h: Handle,
        kind: Kind,
    ) -> Result<Option<(Kind, Vec<Handle>)>> {
        if !matches!(kind, Kind::EnumerationUsage | Kind::PartUsage)
            || !b
                .parent(h)?
                .is_some_and(|p| b.nodes()[p.slot()].kind == Kind::VariantMembership)
            || b.flag(h, Field::IsComposite)
            || !b.body_complete(h)
            || b.open_generals(h)
            || b.open_parameters(h)
            || b.has_scope(h)
            || b.owned_relationships(h, Kind::Membership).next().is_some()
            || !b.inheritance_inputs_ready(h)?
            || self.cyclic.contains(&h)
        {
            return Ok(None);
        }
        let inputs = b.inheritance_generals(h)?;
        // An import can take a different route back to each receiver.
        if inputs.iter().any(|&p| b.has_inheritable_imports(p)) {
            return Ok(None);
        }
        Ok(Some((kind, inputs)))
    }

    pub(super) fn inherited(&mut self, b: &Batch, receiver: Handle) -> Result<Option<Members>> {
        let members = self.collect(b, receiver);
        if members.is_err() {
            // The types in progress have no answer yet.
            self.ancestors.clear();
        }
        members
    }

    fn collect(&mut self, b: &Batch, receiver: Handle) -> Result<Option<Members>> {
        if !b.kind(receiver)?.is_a(Kind::Type) {
            return Ok(Some(Members::new()));
        }
        if !b.body_complete(receiver) {
            return Ok(None);
        }
        let mut work = vec![(receiver, None)];
        while let Some((h, inputs)) = work.pop() {
            let Some(inputs) = inputs else {
                if h != receiver && self.ancestors.contains_key(&h) {
                    continue;
                }
                // An in-progress entry prevents re-entry on the same path.
                self.ancestors.insert(h, None);
                let parents = b.inheritance_generals(h)?;
                work.push((h, Some(parents.clone())));
                for p in parents {
                    if !self.ancestors.contains_key(&p) {
                        work.push((p, None));
                    } else if !self.cyclic.contains(&p)
                        && work.iter().any(|(id, stage)| *id == p && stage.is_some())
                    {
                        // Mark all of them, before the first gets its rows.
                        self.cyclic.extend(cycle_through(b, p)?);
                    }
                }
                continue;
            };
            let mut rows = Members::new();
            let mut known;
            if self.cyclic.contains(&h) {
                // In a cycle the excluded receiver is part of the answer.
                // Recompute from that receiver instead of sharing partial rows.
                let inherited = b.settled_inheritance(h)?;
                known = inherited.is_some();
                rows = inherited.unwrap_or_default().into();
            } else {
                known = b.inheritance_inputs_ready(h)?;
                for parent in &inputs {
                    if let Some(Some(group)) = self.ancestors.get(parent) {
                        rows.extend(group);
                    } else {
                        known = false;
                        break;
                    }
                }
                if known {
                    if inputs.len() > 1 {
                        self.seen.resize(b.nodes().len().div_ceil(64), 0);
                        sysml_semantics::batch::queries::mark_memberships(
                            &mut rows,
                            &mut self.seen,
                            0,
                        );
                        // Every touched slot has one surviving membership.
                        for (id, _) in &rows {
                            self.seen[id.slot() / 64] = 0;
                        }
                    }
                    // A target missing further along an inherited feature's
                    // redefinitions could still mask another parent's member.
                    match b.remove_redefined_members(h, &mut rows) {
                        Ok(_) => {}
                        Err(open!()) => known = false,
                        Err(err) => return Err(err),
                    }
                }
            }
            // A missing name can still add a general or a parameter. Keep the
            // known members for conflict checks, but propagate the open
            // namespace through descendants independently of the rows.
            let open = known
                && if self.cyclic.contains(&h) {
                    match self.open_cycles.get(&h) {
                        Some(&open) => open,
                        None => {
                            // All types of a cycle have the same generals.
                            let open = open_above(b, h)?;
                            let types = cycle_through(b, h)?.into_iter();
                            self.open_cycles.extend(types.map(|h| (h, open)));
                            open
                        }
                    }
                } else {
                    b.open_generals(h)
                        || b.open_parameters(h)
                        || inputs.iter().any(|p| self.incomplete_names.contains(p))
                        || (inputs.iter().any(|p| b.has_inheritable_imports(*p))
                            && super::namespace::incomplete_imports(b, h)?)
                };
            if open {
                self.incomplete_names.insert(h);
            }
            if h == receiver {
                self.ancestors.remove(&receiver);
                return Ok(known.then_some(rows));
            }
            if known {
                match b.prepend_owned_members(h, &mut rows) {
                    Ok(()) => {}
                    Err(open!()) => continue,
                    Err(err) => return Err(err),
                }
                self.ancestors.insert(h, Some(rows));
            }
        }
        unreachable!()
    }
}

/// Whether a missing name can add to this type or to any of its generals. The
/// types of a cycle wait for each other, so each of them looks at all.
fn open_above(b: &Batch, h: Handle) -> Result<bool> {
    let mut seen = HashSet::from([h]);
    let mut todo = vec![h];
    while let Some(h) = todo.pop() {
        if b.open_generals(h) || b.open_parameters(h) || super::namespace::incomplete_imports(b, h)?
        {
            return Ok(true);
        }
        let generals = b.inheritance_generals(h)?.into_iter();
        todo.extend(generals.filter(|&p| seen.insert(p)));
    }
    Ok(false)
}

/// The types on all paths from this one back to itself.
fn cycle_through(b: &Batch, start: Handle) -> Result<HashSet<Handle>> {
    let mut before = HashMap::<_, Vec<_>>::new();
    let mut todo = vec![start];
    while let Some(h) = todo.pop() {
        for p in b.inheritance_generals(h)? {
            let users = before.entry(p).or_default();
            if users.is_empty() && p != start {
                todo.push(p);
            }
            users.push(h);
        }
    }
    let mut found = HashSet::new();
    todo.push(start);
    while let Some(h) = todo.pop() {
        let users = before.remove(&h).unwrap_or_default().into_iter();
        todo.extend(users.filter(|&h| found.insert(h)));
    }
    Ok(found)
}
