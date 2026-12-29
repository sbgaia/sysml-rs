use crate::{Error, Kind, Result};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(1);
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Handle(NonZeroU64);
impl Handle {
    pub fn raw(self) -> u64 {
        self.0.get()
    }
    /// Position within a store. Validate foreign handles with [`Store::get`] first.
    pub fn slot(self) -> usize {
        self.raw() as u32 as usize
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    Public,
    Protected,
    Private,
}

#[derive(Clone)]
pub struct Node {
    pub visibility: Visibility,
    pub kind: Kind,
    pub name: String,
    pub short: Option<String>,
    pub parent: Option<Handle>,
    pub children: Vec<Handle>,
    pub target: Option<Handle>,
    pub source: Option<Handle>,
    pub is_end: bool,
    pub owned_as_related: bool,
    pub has_name: bool,
    // Conservative across moves, withdrawn roles and retired generated edges.
    // Only a negative answer is decisive.
    pub may_redefine: bool,
}
/// Low-level storage for one model. Clients building a graph in stages
/// maintain the parent, children and relationship ends during each stage.
/// The engine keeps a live batch's store private.
pub struct Store {
    owner: u32,
    suffix_start: usize,
    suffix_owner: u32,
    // Owners retained across retirements and forks.
    // The original prefix and current generated suffix need no per-slot data.
    persistent_owners: Vec<u32>,
    nodes: Vec<Node>,
}
impl Store {
    /// Records in slot order. Use get to check a handle before using its slot.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Edit existing records without changing the allocation of handles.
    pub fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.nodes
    }

    pub fn reserve(&mut self, additional: usize) {
        self.nodes.reserve(additional);
    }

    /// Like [`Self::reserve`] for a count from an untrusted record.
    #[doc(hidden)]
    pub fn try_reserve(&mut self, additional: usize) -> Result<()> {
        self.nodes.try_reserve(additional).map_err(|_| Error::Limit)
    }

    fn next_owner() -> Result<u32> {
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |i| i.checked_add(1))
            .map_err(|_| Error::Limit)
    }

    pub fn new() -> Result<Self> {
        let owner = Self::next_owner()?;
        Ok(Self {
            owner,
            suffix_start: usize::MAX,
            suffix_owner: owner,
            persistent_owners: Vec::new(),
            nodes: Vec::new(),
        })
    }
    /// Copy the live handles. New nodes get an owner unique to this fork.
    pub fn fork(&self, more: usize) -> Result<Self> {
        let count = self.nodes.len().checked_add(more).ok_or(Error::Limit)?;
        if count.saturating_sub(1) > u32::MAX as usize {
            return Err(Error::Limit);
        }
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(count).map_err(|_| Error::Limit)?;
        nodes.extend_from_slice(&self.nodes);

        // Only slots beyond the original prefix need individual owners.
        // For a fresh library this range is empty.
        let suffix_start = self.suffix_start.min(nodes.len());
        let persistent_owners = (suffix_start..nodes.len())
            .map(|slot| self.owner_at(slot))
            .collect();
        Ok(Self {
            owner: self.owner,
            suffix_start,
            suffix_owner: Self::next_owner()?,
            persistent_owners,
            nodes,
        })
    }
    fn owner_at(&self, slot: usize) -> u32 {
        if slot < self.suffix_start {
            self.owner
        } else {
            self.persistent_owners
                .get(slot - self.suffix_start)
                .copied()
                .unwrap_or(self.suffix_owner)
        }
    }
    fn handle(&self, slot: usize) -> Handle {
        // Owners start at one and never wrap. Reserve zero for absent
        // endpoints so Option<Handle> is a single word.
        let raw = (u64::from(self.owner_at(slot)) << 32) | slot as u64;
        Handle(NonZeroU64::new(raw).expect("a handle always has a nonzero owner"))
    }
    /// Completion only appends nodes. Retire that entire suffix together,
    /// so a regenerated slot can never be reached via an old handle.
    pub fn retire_generated(&mut self, start: usize) -> Result<()> {
        if self.nodes.len() > start {
            let next = Self::next_owner()?;
            // Moving this boundary forward would give reused slots their
            // original owner again, resurrecting stale generated handles.
            self.suffix_start = self.suffix_start.min(start);
            self.persistent_owners
                .resize(start - self.suffix_start, self.suffix_owner);
            self.suffix_owner = next;
            self.discard_suffix(start);
        }
        Ok(())
    }
    /// Roll back an unpublished append. For published handles use
    /// [`Self::retire_generated`] so they cannot refer to reused slots.
    pub fn discard_suffix(&mut self, start: usize) {
        // A fork can roll back into its copied prefix. Replacements belong
        // to the fork, even when the discarded slots had inherited owners.
        if self.suffix_start != usize::MAX {
            self.suffix_start = self.suffix_start.min(start);
            self.persistent_owners.truncate(start - self.suffix_start);
        }
        self.nodes.truncate(start);
        for node in &mut self.nodes {
            node.children.retain(|h| h.slot() < start);
        }
    }
    pub fn create(&mut self, kind: Kind, name: String) -> Result<Handle> {
        self.push(Node {
            visibility: Visibility::Public,
            kind,
            name,
            short: None,
            children: vec![],
            parent: None,
            target: None,
            source: None,
            is_end: false,
            owned_as_related: false,
            has_name: false,
            may_redefine: false,
        })
    }
    /// Append a complete record. The caller keeps its containment consistent
    /// with the other records, as for edits through [`Self::nodes_mut`].
    pub fn push(&mut self, node: Node) -> Result<Handle> {
        if node.kind.is_abstract() {
            return Err(Error::WrongKind);
        }
        let slot = self.nodes.len();
        u32::try_from(slot).map_err(|_| Error::Limit)?;
        self.nodes.push(node);
        Ok(self.handle(slot))
    }
    /// The handles that the next records will get, so that a record can link
    /// to a later one. [`Self::get`] refuses each until its record exists.
    pub fn upcoming(&self, count: usize) -> Result<Vec<Handle>> {
        let start = self.nodes.len();
        let end = start.checked_add(count).ok_or(Error::Limit)?;
        if end.saturating_sub(1) > u32::MAX as usize {
            return Err(Error::Limit);
        }
        let mut handles = Vec::new();
        handles.try_reserve_exact(count).map_err(|_| Error::Limit)?;
        handles.extend((start..end).map(|slot| self.handle(slot)));
        Ok(handles)
    }
    pub fn at(&self, slot: usize) -> Result<Handle> {
        if slot >= self.nodes.len() {
            return Err(Error::Missing);
        }
        Ok(self.handle(slot))
    }
    pub fn get(&self, h: Handle) -> Result<&Node> {
        if h.raw() >> 32 != u64::from(self.owner_at(h.slot())) {
            return Err(Error::Foreign);
        }
        self.nodes.get(h.slot()).ok_or(Error::Foreign)
    }
    pub fn narrow(&self, h: Handle, k: Kind) -> Result<&Node> {
        let n = self.get(h)?;
        if !n.kind.is_a(k) {
            return Err(Error::WrongKind);
        }
        Ok(n)
    }
    pub fn attach(&mut self, parent: Handle, child: Handle) -> Result<()> {
        let p = self.get(parent)?;
        let c = self.get(child)?;
        if !p.kind.is_a(Kind::Relationship) && !c.kind.is_a(Kind::Relationship) {
            return Err(Error::WrongKind);
        }
        if p.children.contains(&child) {
            return Err(Error::Duplicate);
        }
        // Only an element with children can have the parent below it.
        if parent == child || !c.children.is_empty() {
            self.check_cycle(parent, child)?;
        }
        let prior = c.parent;
        self.reparent(child, Some(parent));
        // Direct construction attaches the member itself. Batch model
        // edits distinguish both containment roles and project their
        // targets in sync_member instead.
        for holder in prior.into_iter().chain([parent]) {
            let item = &mut self.nodes[holder.slot()];
            if item.kind.is_a(Kind::OwningMembership) {
                item.target = item.children.first().copied();
            }
        }
        Ok(())
    }

    pub fn check_cycle(&self, parent: Handle, child: Handle) -> Result<()> {
        let mut cursor = Some(parent);
        while let Some(h) = cursor {
            if h == child {
                return Err(Error::Cycle);
            }
            cursor = self.get(h)?.parent;
        }
        Ok(())
    }

    /// Only after checking the handles and cycle, before changing either list.
    pub fn reparent(&mut self, child: Handle, parent: Option<Handle>) {
        if let Some(old) = self.nodes[child.slot()].parent {
            self.nodes[old.slot()].children.retain(|&x| x != child);
        }
        if let Some(owner) = parent {
            self.push_child(owner, child);
        }
        self.nodes[child.slot()].parent = parent;
    }

    /// Called with checked handles when mounting a document or attaching an
    /// element. A move can leave the old parent marked, which only costs a scan.
    pub fn push_child(&mut self, parent: Handle, child: Handle) {
        let kind = self.nodes[child.slot()].kind;
        let owner = &mut self.nodes[parent.slot()];
        owner.may_redefine |= kind.is_a(Kind::Redefinition);
        owner.children.push(child);
    }
}

impl Visibility {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "private" => Ok(Self::Private),
            "protected" => Ok(Self::Protected),
            "public" => Ok(Self::Public),
            _ => Err(Error::Unsupported),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upcoming_handles_match_the_records_that_follow() {
        let mut library = Store::new().unwrap();
        library.create(Kind::Package, "Base".into()).unwrap();
        let mut retired = library.fork(1).unwrap();
        retired.create(Kind::Package, "Old".into()).unwrap();
        retired.retire_generated(1).unwrap();
        let fork = library.fork(2).unwrap();
        for mut store in [Store::new().unwrap(), library, fork, retired] {
            let handles = store.upcoming(2).unwrap();
            for &h in &handles {
                assert!(store.get(h).is_err());
                assert_eq!(store.create(Kind::Package, String::new()), Ok(h));
                assert!(store.get(h).is_ok());
            }
            let mut node = store.get(handles[0]).unwrap().clone();
            node.kind = Kind::Relationship;
            assert_eq!(store.push(node), Err(Error::WrongKind));
        }
    }
}
