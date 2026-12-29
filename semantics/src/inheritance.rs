//! Inheritance through bound edges and provisional library generals.
//! Results depend on the current targets and are never kept across passes.
use crate::handles::{HandleMap, HandleSet};
use crate::lookup::ScopeNames;
use crate::store::Visibility;
use crate::{Error, Handle, Kind, Result, Session};
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;

// A membership and its element. A lookup also lists what is not decided yet,
// an alias without a target or an import that something may hide, with the
// membership in place of the element. Its own names wait for it, and no other
// name does (KerML 8.2.3.5.1, first note).
type Member = (Handle, Handle);

/// What a walk does with an alias that has no target, or with a membership
/// that something open may hide.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aliases {
    /// Refuse the answer.
    Settled,
    /// List it. Leave out the one whose own target is looked up.
    Open(Option<Handle>),
}

// A public query refuses a feature whose outgoing edges are not settled.
pub(crate) type Check<'a> = &'a dyn Fn(Handle) -> Result<()>;

/// What the filters of one walk have shown so far, so that a deep line of
/// types does not repeat them on every level.
#[derive(Default)]
struct Filtered {
    /// The features whose redefinitions have been followed to the end.
    walked: HandleSet,
    /// All that these features redefine, directly or not.
    behind: HandleSet,
}

// Keep the first occurrence of each membership, including aliases that
// happen to name the same element. All handles come from this store, so
// comparing their slots is sufficient. Bound scratch space by the rows
// being merged, independent of the total model size.
fn unique_memberships(rows: &mut VecDeque<Member>) {
    let Some(&(first, _)) = rows.front() else {
        return;
    };
    let word = first.slot() / 64;
    let (lo, hi) = rows.iter().fold((word, word), |(lo, hi), (m, _)| {
        let w = m.slot() / 64;
        (lo.min(w), hi.max(w))
    });
    let count = hi - lo + 1;
    // Fall back to the sparse set if the bitmap would exceed the input.
    if count * size_of::<u64>() > rows.len() * size_of::<Member>() {
        let mut seen = BTreeSet::new();
        rows.retain(|(m, _)| seen.insert(*m));
        return;
    }
    mark_memberships(rows, &mut vec![0_u64; count], lo);
}

// Validation visits every type and can share one bitmap across all merges.
#[doc(hidden)]
pub fn mark_memberships(rows: &mut VecDeque<Member>, seen: &mut [u64], lo: usize) {
    rows.retain(|(m, _)| {
        let word = &mut seen[m.slot() / 64 - lo];
        let bit = 1_u64 << (m.slot() % 64);
        let fresh = *word & bit == 0;
        *word |= bit;
        fresh
    });
}

#[derive(Clone, Copy)]
pub(crate) enum Projection<'a> {
    All,
    Features(&'a dyn Fn(Handle) -> bool),
    // Positional redefinitions cannot be installed across a cycle.
    Ends(&'a std::cell::Cell<bool>),
    // For a reference, one name or all, without the alias that makes it.
    Lookup(Option<&'a str>, Option<Handle>),
    Redefinition(&'a str),
}

impl<'a> Projection<'a> {
    fn name(self) -> Option<&'a str> {
        match self {
            Projection::Redefinition(name) => Some(name),
            Projection::Lookup(name, _) => name,
            _ => None,
        }
    }

    fn aliases(self) -> Aliases {
        match self {
            Projection::Redefinition(_) => Aliases::Open(None),
            Projection::Lookup(_, except) => Aliases::Open(except),
            _ => Aliases::Settled,
        }
    }
}

struct Frame {
    receiver: Handle,
    // One segment of the walk's edges. Keep the non-cyclic inputs at
    // the front as the remaining generals are visited.
    inputs: Range<usize>,
    remaining: Range<usize>,
}

impl Session {
    pub(crate) fn inheritance_generals(&self, receiver: Handle) -> Result<Vec<Handle>> {
        self.generals_for(receiver, None)
    }

    // Recursive visibility omits implied specializations at every level.
    pub(crate) fn generals_for(
        &self,
        receiver: Handle,
        explicit: Option<&crate::batch::Batch>,
    ) -> Result<Vec<Handle>> {
        let mut generals = Vec::new();
        self.add_generals(receiver, explicit, &mut generals)?;
        Ok(generals)
    }

    /// Append them to a list in use.
    pub(crate) fn add_generals(
        &self,
        receiver: Handle,
        explicit: Option<&crate::batch::Batch>,
        generals: &mut Vec<Handle>,
    ) -> Result<()> {
        let owner = self.store.narrow(receiver, Kind::Type)?;
        let first = generals.len();
        let mut original = None;
        let mut last = None;
        let index = self.names_in(receiver);
        let links = index.as_deref().map(|index| index.links());
        for &id in links.unwrap_or(&owner.children) {
            let edge = self.store.get(id)?;
            if edge.owned_as_related || edge.source.is_some_and(|s| s != receiver) {
                continue;
            }
            if edge.kind.is_a(Kind::Conjugation) {
                original = edge.target;
            } else if edge.kind.is_a(Kind::Specialization) && edge.source == Some(receiver) {
                if let Some(b) = explicit {
                    if b.is_implied(id)? {
                        continue;
                    }
                }
                generals.extend(edge.target);
            } else if owner.kind.is_a(Kind::Feature) && edge.kind == Kind::FeatureChaining {
                // If the last link is unbound, no earlier link can replace it.
                last = edge.target;
            }
        }
        if let Some(h) = original {
            generals.insert(first, h);
        }
        if let Some(h) = last {
            self.store.narrow(h, Kind::Feature)?;
            generals.push(h);
        }
        if explicit.is_some() {
            return Ok(());
        }
        if owner.may_redefine {
            if let Some(extra) = self.role_redefinitions.get(&receiver) {
                generals.extend(extra);
            }
        }
        if let Some(extra) = self.library_generals.get(receiver) {
            generals.extend(extra);
        }
        Ok(())
    }

    fn inheritance_frame(&self, receiver: Handle, edges: &mut Vec<Handle>) -> Result<Frame> {
        let start = edges.len();
        self.add_generals(receiver, None, edges)?;
        Ok(Frame {
            receiver,
            inputs: start..start,
            remaining: start..edges.len(),
        })
    }

    /// A role or a separate relationship lets this feature redefine others.
    pub(crate) fn may_redefine(&mut self, feature: Handle) -> Result<()> {
        let node = &mut self.store.nodes_mut()[feature.slot()];
        if !std::mem::replace(&mut node.may_redefine, true) {
            if let Some(member) = node.parent.filter(|_| node.owned_as_related) {
                ScopeNames::update(self, member)?;
            }
        }
        Ok(())
    }

    pub(crate) fn separate_edges(&self, source: Handle) -> &[Handle] {
        self.separate.get(&source).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn direct_redefinitions(
        &self,
        feature: Handle,
        mut push: impl FnMut(Handle),
    ) -> Result<()> {
        let node = self.store.narrow(feature, Kind::Feature)?;
        if !node.may_redefine {
            return Ok(());
        }
        if let Some(targets) = self.role_redefinitions.get(&feature) {
            for &target in targets {
                push(target);
            }
        }
        for &id in node.children.iter().chain(self.separate_edges(feature)) {
            let edge = self.store.get(id)?;
            if edge.kind.is_a(Kind::Redefinition) && edge.source == Some(feature) {
                if let Some(target) = edge.target {
                    self.store.narrow(target, Kind::Feature)?;
                    push(target);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn remove_redefined(
        &self,
        owner: Option<Handle>,
        inherited: &mut VecDeque<Member>,
        may_redefine: &mut bool,
    ) -> Result<()> {
        self.remove_redefined_checked(owner, inherited, may_redefine, None)
    }

    // Binding may use provisional targets. A public query checks that each
    // feature's outgoing edges are settled as the same traversal visits it.
    pub(crate) fn remove_redefined_checked(
        &self,
        owner: Option<Handle>,
        inherited: &mut VecDeque<Member>,
        may_redefine: &mut bool,
        check: Option<Check<'_>>,
    ) -> Result<()> {
        let done = &mut Filtered::default();
        self.remove_redefined_since(owner, inherited, may_redefine, check, done, true)
    }

    // A type that redefines nothing itself needs no pass of its own, since all
    // that its inherited features hide is still in the list at the last pass.
    fn remove_redefined_since(
        &self,
        owner: Option<Handle>,
        inherited: &mut VecDeque<Member>,
        may_redefine: &mut bool,
        check: Option<Check<'_>>,
        done: &mut Filtered,
        last: bool,
    ) -> Result<()> {
        // Private features of the receiver can also redefine a general's feature.
        let mut direct = BTreeSet::new();
        if let Some(owner) = owner {
            let index = check.is_none().then(|| self.names_in(owner)).flatten();
            let few = index.as_deref().map(|index| index.redefining());
            let children = &self.store.get(owner)?.children;
            for &id in few.unwrap_or(children) {
                let member = self.store.get(id)?;
                if !member.owned_as_related && member.kind.is_a(Kind::FeatureMembership) {
                    let Some(feature) = member.target else {
                        continue;
                    };
                    if let Some(check) = check {
                        check(feature)?;
                    }
                    self.direct_redefinitions(feature, |h| {
                        direct.insert(h);
                    })?;
                }
            }
        }

        *may_redefine |= !direct.is_empty();
        if inherited.is_empty() || !*may_redefine || (direct.is_empty() && !last) {
            return Ok(());
        }
        // A walked feature hides nothing more, unless its walk went past
        // something that is here now.
        let mut present = inherited.iter().map(|(_, target)| target).chain(&direct);
        if !done.behind.is_empty() && present.any(|h| done.behind.contains(h)) {
            *done = Filtered::default();
        }
        // Test the complete original input. A removed inherited feature
        // still masks all its redefined ancestors on other paths.
        let mut hidden = BTreeSet::new();
        let mut todo = Vec::new();
        let mut repeated = false;
        for &(_, target) in inherited.iter() {
            let feature = self.store.get(target)?;
            if !feature.kind.is_a(Kind::Feature) {
                continue;
            }
            if direct.contains(&target) {
                hidden.insert(target);
            }
            // Only a feature that redefines another has a path to walk.
            if feature.may_redefine && !done.walked.insert(target) {
                continue;
            }
            if let Some(check) = check {
                check(target)?;
            }
            self.direct_redefinitions(target, |next| todo.push(next))?;
            // What lies behind a feature of an earlier walk is hidden already.
            // Only a walk that meets its own start or a redefinition of the
            // owner says less about the features on it.
            let mut repeat = false;
            while let Some(h) = todo.pop() {
                if h == target {
                    repeat = true;
                    continue;
                }
                if !done.behind.insert(h) {
                    continue;
                }
                if direct.contains(&h) {
                    hidden.insert(target);
                    repeat = true;
                }
                hidden.insert(h);
                if let Some(check) = check {
                    check(h)?;
                }
                self.direct_redefinitions(h, |next| todo.push(next))?;
            }
            if repeat {
                done.behind.clear();
                repeated = true;
            }
        }
        if !hidden.is_empty() {
            inherited.retain(|(_, target)| !hidden.contains(target));
        }
        if repeated {
            *done = Filtered::default();
        }
        Ok(())
    }

    pub(crate) fn has_inheritable_imports(&self, owner: Handle) -> bool {
        self.scope_for(owner).is_some_and(|s| {
            s.imports
                .iter()
                .any(|import| import.visibility != Visibility::Private)
        })
    }

    pub(crate) fn prepend_owned(
        &self,
        owner: Handle,
        members: &mut VecDeque<Member>,
        may_redefine: &mut bool,
        selection: Projection<'_>,
    ) -> Result<()> {
        // A non-private import can compete with declarations, a private
        // import or an inherited member. Resolve the whole namespace first.
        let aliases = selection.aliases();
        if self.has_inheritable_imports(owner) {
            *may_redefine = true;
            *members = self.inheritable_members(owner, aliases)?.into();
            return Ok(());
        }
        // A general contributes public, then protected, then inherited members.
        let index = selection.name().and_then(|_| self.names_in(owner));
        let indexed = index
            .as_deref()
            .zip(selection.name())
            .map(|(index, key)| index.candidates([key], true));
        let children = indexed
            .as_deref()
            .unwrap_or(&self.store.get(owner)?.children);
        for visibility in [Visibility::Protected, Visibility::Public] {
            for &id in children.iter().rev() {
                let node = self.store.get(id)?;
                if node.owned_as_related
                    || !node.kind.is_a(Kind::Membership)
                    || node.visibility != visibility
                    || aliases == Aliases::Open(Some(id))
                {
                    continue;
                }
                // A missing member can still mask another general's feature.
                let target = match node.target {
                    Some(target) => target,
                    None if node.kind == Kind::Membership && aliases != Aliases::Settled => {
                        let names = self.member_names(node, None)?;
                        if selection.name().is_none_or(|key| names.contains(&key)) {
                            members.push_front((id, id));
                        }
                        continue;
                    }
                    None => return Err(Error::Pending),
                };
                // A redefinition can mask a selected row on another path
                // even if the redefining feature isn't selected itself.
                let all = matches!(selection, Projection::All | Projection::Lookup(None, _));
                if !all && !self.store.get(target)?.may_redefine {
                    let selected = match selection {
                        Projection::Ends(_) => {
                            node.kind.is_a(Kind::FeatureMembership)
                                && self.store.get(target)?.is_end
                        }
                        Projection::Features(accept) => {
                            node.kind.is_a(Kind::FeatureMembership) && accept(target)
                        }
                        _ => match selection.name() {
                            Some(key) => self.member_names(node, Some(target))?.contains(&key),
                            None => true,
                        },
                    };
                    if !selected {
                        continue;
                    }
                }
                // An alias can expose a feature whose redefinitions
                // were never visited as a direct feature of this type.
                *may_redefine |= !node.kind.is_a(Kind::FeatureMembership)
                    && self.store.get(target)?.kind.is_a(Kind::Feature);
                members.push_front((id, target));
            }
        }
        Ok(())
    }

    /// The inherited part only. Caller handles local declarations and imports.
    /// Skip unresolved edges until the next binding pass.
    pub(crate) fn inherited(&self, receiver: Handle) -> Result<Vec<Member>> {
        self.inherited_with(receiver, |_| Ok(()))
    }

    pub(crate) fn inherited_with(
        &self,
        receiver: Handle,
        visit: impl FnMut(Handle) -> Result<()>,
    ) -> Result<Vec<Member>> {
        self.walk_inheritance(receiver, visit, Projection::All, None)
    }

    /// The inherited part for a reference made by `subject`, which is left out
    /// if it is an alias. The caller selects the name.
    pub(crate) fn inherited_for(
        &self,
        receiver: Handle,
        name: Option<&str>,
        subject: Option<Handle>,
    ) -> Result<Vec<Member>> {
        let selection = Projection::Lookup(name, subject);
        self.walk_inheritance(receiver, |_| Ok(()), selection, None)
    }

    pub(crate) fn redefinition_candidates(
        &self,
        receiver: Handle,
        name: &str,
    ) -> Result<Vec<Member>> {
        self.walk_inheritance(receiver, |_| Ok(()), Projection::Redefinition(name), None)
    }

    /// Visit each contributing type once, even in a diamond or a cycle.
    pub(crate) fn walk_inheritance(
        &self,
        receiver: Handle,
        mut visit: impl FnMut(Handle) -> Result<()>,
        selection: Projection<'_>,
        check: Option<Check<'_>>,
    ) -> Result<Vec<Member>> {
        if !self
            .store
            .narrow(receiver, Kind::Namespace)?
            .kind
            .is_a(Kind::Type)
        {
            return Ok(Vec::new());
        }
        visit(receiver)?;
        let mut edges = Vec::new();
        let root = self.inheritance_frame(receiver, &mut edges)?;
        if edges.is_empty() {
            return Ok(Vec::new());
        }
        // Establish a postorder and count the readers of each general.
        // Only a shared general needs to keep its list for another path.
        let mut stack = vec![root];
        // Zero marks a type on the active path. When it leaves the
        // stack, its first reader is the type that led us to it.
        let mut readers = HandleMap::from_iter([(receiver, 0usize)]);
        let mut order = Vec::new();
        while let Some(frame) = stack.last_mut() {
            if let Some(i) = frame.remaining.next() {
                let general = edges[i];
                let first = match readers.entry(general) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(0);
                        true
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        if *entry.get() == 0 {
                            if let Projection::Ends(cyclic) = selection {
                                cyclic.set(true);
                            }
                            continue;
                        }
                        *entry.get_mut() += 1;
                        false
                    }
                };
                edges[frame.inputs.end] = general;
                frame.inputs.end += 1;
                if first {
                    visit(general)?;
                    stack.push(self.inheritance_frame(general, &mut edges)?);
                }
            } else {
                let frame = stack.pop().unwrap();
                readers.insert(frame.receiver, 1);
                order.push((frame.receiver, frame.inputs));
            }
        }

        let mut completed = HandleMap::<VecDeque<Member>>::default();
        // A redefinition on any earlier path makes the filtering pass necessary.
        let mut may_redefine = false;
        let mut done = Filtered::default();
        for (owner, inputs) in order {
            let mut rows = VecDeque::new();
            for general in &edges[inputs.clone()] {
                let count = readers.get_mut(general).unwrap();
                *count -= 1;
                if *count == 0 {
                    let mut owned = completed.remove(general).unwrap();
                    if rows.is_empty() {
                        rows = owned;
                    } else {
                        rows.append(&mut owned);
                    }
                } else {
                    rows.extend(completed[general].iter().copied());
                }
            }
            if inputs.len() > 1 {
                unique_memberships(&mut rows);
            }
            // Redefinition targets are looked up in the generals. Siblings
            // of the declaring feature cannot hide those candidates.
            let local = (owner != receiver || !matches!(selection, Projection::Redefinition(_)))
                .then_some(owner);
            let last = owner == receiver;
            self.remove_redefined_since(
                local,
                &mut rows,
                &mut may_redefine,
                check,
                &mut done,
                last,
            )?;
            if last {
                return Ok(rows.into());
            }
            self.prepend_owned(owner, &mut rows, &mut may_redefine, selection)?;
            completed.insert(owner, rows);
        }
        unreachable!("root is last in postorder")
    }
}
