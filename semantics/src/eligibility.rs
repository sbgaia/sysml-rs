//! One decision for member lookup, imported visibility and typed binding.
use crate::{store::Visibility, Handle, Kind};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    No,
    Yes,
    Pending,
}

#[derive(Clone, Copy)]
pub struct Member<'a> {
    pub membership: Handle,
    pub target: Option<Handle>,
    pub kind: Option<Kind>,
    pub names: [&'a str; 2],
    pub visibility: Visibility,
    pub owned: bool,
    pub gate: Gate,
    // An unresolved alias can affect competitors under either spelling.
    pub dependency: Option<Handle>,
}

impl Member<'_> {
    // Membership::isDistinguishableFrom compares member element metaclasses.
    pub fn collides(&self, other: &Self) -> bool {
        match (self.kind, other.kind) {
            (Some(a), Some(b)) => a.comparable(b),
            _ => true,
        }
    }
}

/// Each membership once for each visibility, at its first place. Keep routes
/// distinct until the namespace has evaluated its import filters.
pub(super) fn distinct<'a>(rows: &[Member<'a>]) -> Vec<Member<'a>> {
    let mut kept = HashMap::new();
    let mut result: Vec<Member<'a>> = Vec::new();
    for a in rows.iter().copied().filter(|row| row.gate != Gate::No) {
        // A later definite route cannot promote an earlier pending one.
        // Another member of that name may occur between them.
        let next = (result.len(), a.gate == Gate::Yes);
        let route = (a.membership, a.visibility, a.owned);
        let (first, definite) = kept.entry(route).or_insert(next);
        if *first < result.len() {
            let prior = &mut result[*first];
            if a.gate == Gate::Pending && prior.gate == Gate::Pending {
                prior.dependency = prior.dependency.or(a.dependency);
                continue;
            }
            if *definite {
                continue;
            }
            *definite = true;
        }
        result.push(a);
    }
    result
}

// resolveLocal and resolveVisible take the first match. A MembershipImport
// carries that one membership, including its alternate spelling.
pub(super) fn matching<'a>(mut rows: Vec<Member<'a>>, key: &str, public: bool) -> Vec<Member<'a>> {
    rows.retain(|m| (!public || m.visibility == Visibility::Public) && m.names.contains(&key));
    if let Some(i) = rows.iter().position(|m| m.gate == Gate::Yes) {
        rows.truncate(i + 1);
        let winner = rows[i];
        if rows.iter().all(|m| m.membership == winner.membership) {
            rows[0] = winner;
            rows.truncate(1);
            return rows;
        }
    }
    // A prior unresolved route can change which membership is selected.
    let dependency = rows.iter().find_map(|m| m.dependency);
    for m in &mut rows {
        m.gate = Gate::Pending;
        m.dependency = dependency;
    }
    rows
}

// Hide the whole membership, including its alternate spelling. Keep comparing
// against hidden rows until every participant in a collision has been seen.
pub(super) fn hide_conflicts(rows: &mut Vec<Member<'_>>, start: usize) {
    let local = &rows[start..];
    if local.len() < 2 || local.iter().all(|m| m.owned) {
        return;
    }
    let mut hidden = vec![false; local.len()];
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, row) in local.iter().enumerate() {
        if row.gate != Gate::Yes || row.dependency.is_some() {
            continue;
        }
        for name in row.names.into_iter().filter(|n| !n.is_empty()) {
            let peers = by_name.entry(name).or_default();
            for &j in peers.iter() {
                let other = &local[j];
                if row.target != other.target && row.collides(other) {
                    hidden[i] |= !row.owned;
                    hidden[j] |= !other.owned;
                }
            }
            peers.push(i);
        }
    }
    let mut pos = start;
    for (i, hide) in hidden.into_iter().enumerate() {
        if !hide {
            rows[pos] = rows[start + i];
            pos += 1;
        }
    }
    rows.truncate(pos);
}
