//! Optional physical packing of bound documents. Prepared sources and
//! semantic dependencies keep their original document boundaries.
use super::{Batch, SourceRole};
use std::cmp::Reverse;
use std::collections::HashMap;

// Plain metadata begins with the library slot count, which fits in u32.
const MAGIC: &[u8; 8] = b"CLUSTER1";

pub(super) fn pack(model: &Batch, groups: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    if std::env::var_os("SYSML_TRY_CLUSTER").as_deref() != Some("1".as_ref()) {
        return groups;
    }
    let docs = model.documents();
    let first = docs.partition_point(|d| d.source.role == SourceRole::Library);
    let prefix = docs[..first]
        .iter()
        .map(|d| d.element_count())
        .sum::<usize>();
    let sizes: Vec<_> = docs[first..].iter().map(|d| d.element_count()).collect();
    if groups.len() != sizes.len() + 1 {
        return groups;
    }
    let mut end = prefix;
    let ends: Vec<_> = sizes
        .iter()
        .map(|size| {
            end += size;
            end
        })
        .collect();
    let doc = |slot| ends.partition_point(|&end| end <= slot);
    let sites = model.references();
    let start = sites.partition_point(|s| s.owner.slot() < prefix);
    let links = sites[start..].iter().filter_map(|s| {
        let target = s.target?.slot();
        (target >= prefix && target < end).then(|| (doc(s.owner.slot()), doc(target)))
    });
    combine(groups, clusters(sizes, links))
}

// Greedily merge the strongest document pairs first. Break ties in
// source order and count both directions towards the same edge.
fn clusters(mut sizes: Vec<usize>, links: impl Iterator<Item = (usize, usize)>) -> Vec<Vec<usize>> {
    let cap = sizes.iter().sum::<usize>() / 5;
    let mut weights = HashMap::new();
    for (a, b) in links {
        if a != b {
            *weights.entry((a.min(b), a.max(b))).or_insert(0usize) += 1;
        }
    }
    let mut edges: Vec<_> = weights.into_iter().collect();
    edges.sort_unstable_by_key(|&(pair, count)| (Reverse(count), pair));
    let mut parent: Vec<_> = (0..sizes.len()).collect();
    let root = |parent: &mut [usize], mut i: usize| {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    };
    for ((a, b), _) in edges {
        let a = root(&mut parent, a);
        let b = root(&mut parent, b);
        if a != b && sizes[a] + sizes[b] <= cap {
            parent[a.max(b)] = a.min(b);
            sizes[a.min(b)] = sizes[a] + sizes[b];
        }
    }
    let mut bins = vec![Vec::new(); sizes.len()];
    for i in 0..sizes.len() {
        bins[root(&mut parent, i)].push(i);
    }
    bins.retain(|bin| !bin.is_empty());
    bins
}

fn combine(mut groups: Vec<Vec<u8>>, bins: Vec<Vec<usize>>) -> Vec<Vec<u8>> {
    let common = groups.pop().unwrap();
    let mut map = MAGIC.to_vec();
    map.extend_from_slice(&(groups.len() as u64).to_le_bytes());
    let mut packed = Vec::with_capacity(bins.len() + 1);
    for bin in bins {
        let mut blob = Vec::new();
        for i in bin {
            let bytes = std::mem::take(&mut groups[i]);
            map.extend_from_slice(&(i as u64).to_le_bytes());
            map.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            if blob.is_empty() {
                blob = bytes;
            } else {
                blob.extend(bytes);
            }
        }
        packed.push(blob);
    }
    map.extend(common);
    packed.push(map);
    packed
}

fn number(bytes: &mut &[u8]) -> Option<usize> {
    let (word, rest) = bytes.split_at_checked(8)?;
    *bytes = rest;
    u64::from_le_bytes(word.try_into().ok()?).try_into().ok()
}

pub(super) fn unpack(mut groups: Vec<Vec<u8>>) -> Option<Vec<Vec<u8>>> {
    if !groups.last()?.starts_with(MAGIC) {
        return Some(groups);
    }
    let metadata = groups.pop()?;
    let mut map = metadata.strip_prefix(MAGIC)?;
    let count = number(&mut map)?;
    if count > map.len() / 16 || groups.is_empty() || groups.len() > count {
        return None;
    }
    let (mut entries, common) = map.split_at(count * 16);
    let mut docs = vec![Vec::new(); count];
    for blob in groups {
        if blob.is_empty() {
            return None;
        }
        let mut rest = blob.as_slice();
        while !rest.is_empty() {
            let dest = docs.get_mut(number(&mut entries)?)?;
            let len = number(&mut entries)?;
            if len == 0 || !dest.is_empty() {
                return None;
            }
            if len == blob.len() && rest.len() == len {
                *dest = blob;
                break;
            }
            let (bytes, tail) = rest.split_at_checked(len)?;
            *dest = bytes.to_vec();
            rest = tail;
        }
    }
    if !entries.is_empty() || common.is_empty() {
        return None;
    }
    docs.push(common.to_vec());
    Some(docs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strongest_pairs_win_under_cap() {
        let edges = [(1, 0), (2, 0), (0, 2), (4, 1), (3, 1), (4, 5), (5, 5)];
        let bins = clusters(vec![1, 1, 1, 1, 1, 5], edges.into_iter());
        assert_eq!(bins, [vec![0, 2], vec![1, 3], vec![4], vec![5]]);
        assert_eq!(
            clusters(vec![1, 1, 1, 1, 1, 5], edges.into_iter().rev()),
            bins
        );
    }

    #[test]
    fn restores_file_order_and_rejects_bad_tables() {
        let docs = vec![vec![1, 2], vec![3], vec![4, 5, 6], vec![7]];
        assert_eq!(unpack(docs.clone()).unwrap(), docs);
        let packed = combine(docs.clone(), vec![vec![0, 2], vec![1]]);
        assert_eq!(packed[0], [1, 2, 4, 5, 6]);
        assert_eq!(unpack(packed.clone()).unwrap(), docs);
        for (start, word) in [(8, u64::MAX), (16, 3), (24, 0), (24, u64::MAX), (32, 0)] {
            let mut bad = packed.clone();
            bad[2][start..start + 8].copy_from_slice(&word.to_le_bytes());
            assert!(unpack(bad).is_none());
        }
    }
}
