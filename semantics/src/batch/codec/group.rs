//! Group records use dense local offsets, followed in the same address
//! space by imports in first-use order. Only the import table depends on
//! the positions of other documents in this exact input.
use super::{Handle, Range, Reader, Store, Writer};
use std::collections::HashMap;

pub(super) struct Group {
    pub(super) slots: Range<usize>,
    imports: HashMap<u32, u32>,
    targets: Vec<u32>,
}

impl Group {
    pub(super) fn address(&mut self, handle: Handle) -> u32 {
        if self.slots.contains(&handle.slot()) {
            return (handle.slot() - self.slots.start) as u32;
        }
        let target = handle.slot() as u32;
        *self.imports.entry(target).or_insert_with(|| {
            // Local and imported slots are disjoint subsets of one Store.
            let index = self.slots.len() + self.targets.len();
            self.targets.push(target);
            index as u32
        })
    }
}

impl Writer {
    pub(in crate::batch) fn group(&mut self, store: &Store, slots: Range<usize>) {
        self.group = Some(Group {
            slots: slots.clone(),
            imports: HashMap::new(),
            targets: Vec::new(),
        });
        self.nodes(store, slots);
    }

    pub(in crate::batch) fn finish_group(mut self) -> Vec<u8> {
        let group = self.group.take().expect("group started");
        for &target in &group.targets {
            self.u32(target);
        }
        self.usize(group.targets.len());
        self.bytes
    }
}

impl Reader<'_> {
    // Allocate every group first. Even a reference to a later group can
    // then be resolved with a single lookup per distinct imported slot.
    pub(in crate::batch) fn link_group(
        &mut self,
        store: &mut Store,
        slots: Range<usize>,
    ) -> Option<()> {
        if slots != self.local || slots.len() != self.slots.len() {
            return None;
        }
        let (body, footer) = self
            .rest
            .split_at_checked(self.rest.len().checked_sub(8)?)?;
        let count = Reader::new(footer).usize()?;
        if count.checked_add(slots.len())? > store.nodes().len() {
            return None;
        }
        let (body, imports) =
            body.split_at_checked(body.len().checked_sub(count.checked_mul(4)?)?)?;
        self.rest = body;
        let mut imports = Reader::new(imports);
        self.slots.reserve(count);
        for _ in 0..count {
            let slot = imports.u32()? as usize;
            if slots.contains(&slot) {
                return None;
            }
            self.slots.push(store.at(slot).ok()?);
        }
        self.read_nodes(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;

    #[test]
    fn resolves_imports_once_across_forks_and_rejects_bad_addresses() {
        let mut library = Store::new().unwrap();
        let base = library.create(Kind::Package, "Base".into()).unwrap();
        let mut original = library.fork(2).unwrap();
        let first = original.create(Kind::Package, "First".into()).unwrap();
        let second = original.create(Kind::Package, "Second".into()).unwrap();
        original.nodes_mut()[1].source = Some(base);
        original.nodes_mut()[1].target = Some(second);
        original.nodes_mut()[2].target = Some(first);

        let mut a = Writer::default();
        a.group(&original, 1..2);
        a.handles(&[first, second, base, second]);
        let mut a = a.finish_group();
        let mut b = Writer::default();
        b.group(&original, 2..3);
        let b = b.finish_group();
        let count = a.len() - 8;
        assert_eq!(&a[count..], &2u64.to_le_bytes());

        let restore = |bytes: &[u8]| {
            let mut store = library.fork(2).ok()?;
            let mut r = Reader::new(bytes);
            let mut s = Reader::new(&b);
            let x = r.allocate_group(&mut store)?;
            let y = s.allocate_group(&mut store)?;
            r.link_group(&mut store, x)?;
            s.link_group(&mut store, y)?;
            let handles = r.handles()?;
            (r.done() && s.done()).then_some((store, handles))
        };
        let (copy, handles) = restore(&a).unwrap();
        let x = copy.at(1).unwrap();
        let y = copy.at(2).unwrap();
        assert_ne!(first, x);
        assert_eq!(handles, [x, y, base, y]);
        assert_eq!(copy.nodes()[1].source, Some(base));
        assert_eq!(copy.nodes()[1].target, Some(y));
        assert_eq!(copy.nodes()[2].target, Some(x));
        for n in 0..a.len() {
            assert!(restore(&a[..n]).is_none());
        }
        for offset in [1u32, 3, u32::MAX] {
            a[count - 4..count].copy_from_slice(&offset.to_le_bytes());
            assert!(restore(&a).is_none());
        }
        a[count..].fill(255);
        assert!(restore(&a).is_none());
    }
}
