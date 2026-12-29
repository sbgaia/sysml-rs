//! One short list of handles for each slot, all of them in one allocation.
use crate::Handle;
use std::ops::Range;

/// A list that is set again moves to the end.
#[derive(Clone, Default)]
pub(crate) struct Lists {
    spans: Vec<(u32, u32)>,
    items: Vec<Handle>,
}

impl PartialEq for Lists {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Lists {
    pub fn new(count: usize) -> Self {
        Self {
            spans: vec![(0, 0); count],
            items: Vec::new(),
        }
    }

    /// Group items by owner slot, retaining input order within each list.
    pub fn grouped(count: usize, pairs: Vec<(Handle, Handle)>) -> Self {
        let mut lists = Self::new(count);
        let Some(&(_, first)) = pairs.first() else {
            return lists;
        };

        // Count in the spans themselves, then use each end as a write cursor.
        for &(owner, _) in &pairs {
            lists.spans[owner.slot()].1 += 1;
        }
        let mut offset = 0;
        for span in &mut lists.spans {
            let length = span.1;
            *span = (offset, offset);
            offset += length;
        }
        lists.items = vec![first; pairs.len()];
        for (owner, item) in pairs {
            let end = &mut lists.spans[owner.slot()].1;
            lists.items[*end as usize] = item;
            *end += 1;
        }
        lists
    }

    /// The number of lists, empty ones included.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    pub fn resize(&mut self, count: usize) {
        self.spans.resize(count, (0, 0));
    }

    fn iter(&self) -> impl Iterator<Item = &[Handle]> {
        let spans = self.spans.iter();
        spans.map(|&(start, end)| &self.items[start as usize..end as usize])
    }

    fn range(&self, slot: usize) -> Range<usize> {
        let (start, end) = self.spans[slot];
        start as usize..end as usize
    }

    pub fn at(&self, slot: usize) -> &[Handle] {
        &self.items[self.range(slot)]
    }

    pub fn get(&self, owner: Handle) -> Option<&[Handle]> {
        (owner.slot() < self.len()).then(|| self.at(owner.slot()))
    }

    pub fn set(&mut self, slot: usize, items: impl IntoIterator<Item = Handle>) {
        let start = self.items.len() as u32;
        self.items.extend(items);
        self.spans[slot] = (start, self.items.len() as u32);
    }

    pub fn prepend(&mut self, slot: usize, items: impl IntoIterator<Item = Handle>) {
        let old = self.range(slot);
        self.set(slot, items);
        self.items.extend_from_within(old);
        self.spans[slot].1 = self.items.len() as u32;
    }

    pub fn remove(&mut self, slot: usize, index: usize) {
        let list = self.range(slot);
        self.items[list][index..].rotate_left(1);
        self.spans[slot].1 -= 1;
    }

    /// The same lists without the space that earlier ones left behind.
    pub fn compact(mut self) -> Self {
        let count = self
            .spans
            .iter()
            .map(|&(start, end)| (end - start) as usize)
            .sum();
        let mut items = Vec::with_capacity(count);
        for span in &mut self.spans {
            let (start, end) = *span;
            if start != end {
                let offset = items.len() as u32;
                items.extend_from_slice(&self.items[start as usize..end as usize]);
                *span = (offset, items.len() as u32);
            } else {
                *span = (0, 0);
            }
        }
        self.items = items;
        self
    }

    pub fn clear(&mut self, slot: usize) {
        self.spans[slot] = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::Lists;
    use crate::{Kind, Store};

    #[test]
    fn grouping_preserves_order_duplicates_and_gaps() {
        let mut store = Store::new().unwrap();
        let [a, b, c, d, e] =
            std::array::from_fn(|_| store.create(Kind::Package, String::new()).unwrap());
        let pairs = vec![(d, b), (b, e), (d, a), (b, c), (d, b)];
        let mut lists = Lists::grouped(5, pairs);
        assert!(lists.at(0).is_empty());
        assert_eq!(lists.at(1), [e, c]);
        assert!(lists.at(2).is_empty());
        assert_eq!(lists.at(3), [b, a, b]);
        assert!(lists.at(4).is_empty());
        lists.set(1, [e, c]);
        assert!(lists.clone().compact() == lists);
        assert!(Lists::grouped(5, vec![]) == Lists::new(5));
    }
}
