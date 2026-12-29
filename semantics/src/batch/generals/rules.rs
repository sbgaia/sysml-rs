//! The library generals that the rules select, before those that a type
//! already reaches are left out.
use super::{BTreeMap, Batch, Handle, HashMap, Kind, Lists, Result};
use crate::defaults::{defaults, Typing, RULE_COUNT};
use crate::sources;
use std::ops::Range;

type Bases = BTreeMap<Handle, Vec<Handle>>;
type Paths = [Option<Option<Handle>>; RULE_COUNT];

/// What the rules select while references are bound. Only the types whose
/// facts can have changed are read again.
#[derive(Default)]
pub(in crate::batch) struct RuleTargets {
    /// By slot, what the rules gave last.
    targets: Lists,
    /// Empty before the first pass.
    paths: Vec<Option<Option<Handle>>>,
    /// By slot: those that need inherited types or the source of a transition.
    dependent: Vec<usize>,
    /// Typings with another target.
    typings: Vec<Handle>,
    /// The bases that semantic metadata adds, which count as typings.
    semantic: Bases,
}

/// The answers that one pass shares.
struct Pass<'a> {
    // Each rule names a fixed library path, which can be missing or ambiguous.
    paths: Paths,
    owners: HashMap<Handle, Typing>,
    dependent: Vec<usize>,
    undecided: Vec<(Handle, Handle)>,
    semantic: &'a Bases,
    // The implied typings of features, once completion has planned them.
    implied: Option<&'a HashMap<Handle, Handle>>,
}

impl<'a> Pass<'a> {
    fn new(semantic: &'a Bases, implied: Option<&'a HashMap<Handle, Handle>>) -> Self {
        Self {
            paths: [None; RULE_COUNT],
            owners: HashMap::new(),
            dependent: Vec::new(),
            undecided: Vec::new(),
            semantic,
            implied,
        }
    }
}

impl Batch {
    /// Remember that a typing has another target or source.
    pub(in crate::batch) fn typing_changed(&mut self, edge: Handle) {
        let kind = self.session.store.nodes()[edge.slot()].kind;
        if !self.rules.paths.is_empty() && kind.is_a(Kind::FeatureTyping) {
            self.rules.typings.push(edge);
        }
    }

    // The features of a type read its typings too.
    fn read_typing_of(&self, slot: usize, stale: &mut Vec<usize>) {
        let nodes = self.session.store.nodes();
        stale.push(slot);
        for member in &nodes[slot].children {
            let features = &nodes[member.slot()].children;
            stale.extend(features.iter().map(|h| h.slot()));
        }
    }

    pub(super) fn provisional_defaults(&mut self) -> Result<Lists> {
        if !self.has_library {
            return Ok(Lists::default());
        }
        let semantic = self.semantic_generals()?;
        let mut known = std::mem::take(&mut self.rules);
        let mut pass = Pass::new(&semantic, None);
        let mut same = !known.paths.is_empty();
        for (rule, old) in known.paths.iter().enumerate() {
            if let (true, Some(old)) = (same, old) {
                let path = crate::defaults::path(rule);
                same = *pass.paths[rule].insert(self.standard_target(path)?) == *old;
            }
        }
        if same {
            let mut stale = Vec::new();
            for edge in known.typings.drain(..) {
                let edge = self.session.store.get(edge)?;
                for h in edge.parent.into_iter().chain(edge.source) {
                    self.read_typing_of(h.slot(), &mut stale);
                }
            }
            if semantic != known.semantic {
                for h in semantic.keys().chain(known.semantic.keys()) {
                    self.read_typing_of(h.slot(), &mut stale);
                }
            }
            stale.extend(&known.dependent);
            stale.sort_unstable();
            stale.dedup();
            let mut found = Vec::new();
            for slot in stale {
                found.clear();
                self.rule_targets(slot, &mut pass, &mut found)?;
                if found != known.targets.at(slot) {
                    known.targets.set(slot, found.iter().copied());
                }
            }
        } else {
            known = RuleTargets::default();
            known.targets = self.settled_generals();
            self.select_defaults(&mut pass, &mut known.targets, self.threads)?;
            known.dependent = pass.dependent;
        }
        known.paths = pass.paths.to_vec();
        known.semantic = semantic;
        let targets = known.targets.clone();
        self.rules = known;
        Ok(targets)
    }

    /// The candidates of a bound graph with the implied typings of features.
    /// Reports the generals that a missing name could still add.
    pub(in crate::batch) fn default_candidates(
        &self,
        implied: &HashMap<Handle, Handle>,
        undecided: &mut Vec<(Handle, Handle)>,
        threads: usize,
    ) -> Result<Lists> {
        if !self.has_library {
            return Ok(Lists::default());
        }
        let count = self.details.len();
        let semantic = self.semantic_generals()?;
        let mut pass = Pass::new(&semantic, Some(implied));
        let kept = self.library_rows().map(|(rows, _)| rows.defaults.clone());
        let mut all = Lists::grouped(count, kept.unwrap_or_default());
        let result = self.select_defaults(&mut pass, &mut all, threads);
        undecided.extend(pass.undecided);
        result?;
        Ok(all)
    }

    // Only full passes have enough independent work to split. Each worker
    // sees the same graph and keeps its own path and owner caches.
    fn select_defaults(&self, pass: &mut Pass<'_>, all: &mut Lists, threads: usize) -> Result<()> {
        const PART: usize = 4096;
        let slots = self.settled..self.details.len();
        let fill = |pass: &mut Pass<'_>, range: Range<usize>, offset: usize, lists: &mut Lists| {
            let mut found = Vec::new();
            for slot in range {
                found.clear();
                if self.rule_targets(slot, pass, &mut found)? && pass.implied.is_none() {
                    pass.dependent.push(slot);
                }
                lists.set(slot - offset, found.iter().copied());
            }
            Ok(())
        };
        let threads = if slots.len() < 4 * PART {
            1
        } else {
            sources::available(threads)
        };
        if threads == 1 {
            return fill(pass, slots, 0, all);
        }
        let parts = slots
            .clone()
            .step_by(PART)
            .map(|start| start..(start + PART).min(slots.end))
            .collect();
        let state = || {
            let mut local = Pass::new(pass.semantic, pass.implied);
            local.paths = pass.paths;
            local
        };
        let results = sources::collect(parts, threads, state, |local, range: Range<usize>| {
            let mut lists = Lists::new(range.len());
            let start = range.start;
            let status = fill(local, range, start, &mut lists);
            (
                start,
                lists,
                std::mem::take(&mut local.dependent),
                std::mem::take(&mut local.undecided),
                local.paths,
                status,
            )
        });
        // Collect in slot order, including pending pairs up to the first
        // error. Binding must recheck every consulted path, even a missing one.
        for (start, lists, dependent, undecided, paths, status) in results {
            pass.undecided.extend(undecided);
            status?;
            pass.dependent.extend(dependent);
            for (known, path) in pass.paths.iter_mut().zip(paths) {
                if path.is_some() {
                    *known = path;
                }
            }
            for i in 0..lists.len() {
                all.set(start + i, lists.at(i).iter().copied());
            }
        }
        Ok(())
    }

    // Add what the rules select. True if another pass has to ask again.
    fn rule_targets(
        &self,
        slot: usize,
        pass: &mut Pass<'_>,
        targets: &mut Vec<Handle>,
    ) -> Result<bool> {
        let kind = self.session.store.nodes()[slot].kind;
        if !kind.is_a(Kind::Type) {
            return Ok(false);
        }
        let h = self.session.store.at(slot)?;
        targets.extend(pass.semantic.get(&h).into_iter().flatten());
        let mut facts = self.facts(h, pass.implied, pass.semantic)?;
        // A nonliteral filter can reopen binding after the graph first
        // appears bound. Use effective ends only in the completion plan,
        // once all positional redefinitions are in place.
        if let (Some(_), Some(owned)) = (pass.implied, facts.owned_ends) {
            facts.effective_binary = self.binary_after_binding(h, owned)?;
        }
        // Subobjects, portions and composite steps depend on the
        // owning feature's full type. The member's own typing
        // condition still examines only its owned typings.
        let needs_owner = (facts.composite || facts.portion || facts.timeslice || facts.snapshot)
            && facts.owner.is_some_and(|k| k.is_a(Kind::Feature));
        if needs_owner {
            if let Some(owner) = self.owning_type(h)? {
                facts.owner_typing = match pass.owners.entry(owner) {
                    std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let mut typing = facts.owner_typing;
                        for t in self.current_types(owner)? {
                            typing.add(self.kind(t)?);
                        }
                        *e.insert(typing)
                    }
                };
            }
        }
        let rules = defaults(kind, &facts);
        if pass.implied.is_some() {
            for rule in &rules.pending {
                let target = self.standard_target(rule.path)?;
                pass.undecided.extend(target.map(|t| (h, t)));
            }
        }
        for candidate in rules.candidates {
            let target = &mut pass.paths[candidate.rule as usize];
            let target = match *target {
                Some(known) => known,
                None => *target.insert(self.standard_target(candidate.path)?),
            };
            let Some(t) = target else { continue };
            if t != h && self.kind(t)?.is_a(candidate.expected) && !targets.contains(&t) {
                targets.push(t);
            }
        }
        Ok(needs_owner || kind == Kind::TransitionUsage)
    }
}
