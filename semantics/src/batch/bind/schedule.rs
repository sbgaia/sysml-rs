//! Queue order for immutable rechecks. Resolved targets are hints only. They
//! omit intermediate lookup scopes and may change during serial replay.
use super::{Batch, Handle, Kind};

pub(super) struct Schedule {
    waves: Groups,
}

// Pack adjacency lists and waves without an allocation per declaration.
struct Groups {
    starts: Vec<usize>,
    items: Vec<usize>,
}

impl Groups {
    fn new(count: usize, pairs: impl Iterator<Item = (usize, usize)> + Clone) -> Self {
        let mut starts = vec![0; count + 1];
        for (key, _) in pairs.clone() {
            starts[key + 1] += 1;
        }
        let mut total = 0;
        for cursor in &mut starts[1..] {
            let size = *cursor;
            *cursor = total;
            total += size;
        }
        // Each cursor finishes at the start of the following list.
        let mut items = vec![0; total];
        for (key, item) in pairs {
            items[starts[key + 1]] = item;
            starts[key + 1] += 1;
        }
        Self { starts, items }
    }

    fn at(&self, key: usize) -> &[usize] {
        &self.items[self.starts[key]..self.starts[key + 1]]
    }
}

impl Schedule {
    pub(super) fn new(model: &Batch, indices: &[usize]) -> Self {
        // Intern enclosing declarations once per visited ancestor. Anonymous
        // expressions stay with the feature or classifier that declares them.
        let nodes = model.session.store.nodes();
        let mut known = vec![u32::MAX; nodes.len()];
        let mut path = Vec::new();
        let mut count = 0;
        let mut declaration = |mut h: Handle| {
            let id = loop {
                let slot = h.slot();
                if known[slot] != u32::MAX {
                    break known[slot];
                }
                path.push(slot);
                let node = &nodes[slot];
                let named_feature = node.has_name && node.kind.is_a(Kind::Feature);
                if let Some(parent) = node.parent {
                    if !named_feature
                        && !node.kind.is_a(Kind::Classifier)
                        && !node.kind.is_a(Kind::Package)
                    {
                        h = parent;
                        continue;
                    }
                }
                // A store slot fits in u32, as does its dense declaration id.
                count += 1;
                break (count - 1) as u32;
            };
            for slot in path.drain(..) {
                known[slot] = id;
            }
            id as usize
        };
        let mut owners = Vec::with_capacity(indices.len());
        let mut edges = Vec::with_capacity(indices.len());
        for &i in indices {
            let site = &model.sites[i];
            let owner = declaration(site.owner);
            owners.push(owner);
            if let Some(target) = site.target {
                let dep = declaration(target);
                if dep != owner {
                    edges.push((owner, dep));
                }
            }
        }
        drop(known);
        let (wave_count, wave) = dependency_waves(count, &edges);
        // Pack small components together in original order. Workers can stop
        // at the first mismatch per chunk, even inside a large cycle.
        let positions = owners
            .iter()
            .enumerate()
            .map(|(i, &owner)| (wave[owner], i));
        Self {
            waves: Groups::new(wave_count, positions),
        }
    }

    pub(super) fn chunks(&self, size: usize) -> Vec<&[usize]> {
        // No barrier between waves. Every worker sees the same snapshot.
        (0..self.waves.starts.len() - 1)
            .flat_map(|w| self.waves.at(w).chunks(size))
            .collect()
    }
}

fn dependency_waves(count: usize, edges: &[(usize, usize)]) -> (usize, Vec<usize>) {
    // Kosaraju's first pass follows users. Reverse finish order therefore
    // visits dependencies before consumers in the second pass.
    let users = Groups::new(count, edges.iter().map(|&(a, b)| (b, a)));
    let mut seen = vec![false; count];
    let mut finish = Vec::with_capacity(count);
    let mut stack = Vec::new();
    for root in 0..count {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        stack.push((root, users.at(root).iter()));
        while let Some((node, adjacent)) = stack.last_mut() {
            if let Some(&next) = adjacent.next() {
                if !seen[next] {
                    seen[next] = true;
                    stack.push((next, users.at(next).iter()));
                }
            } else {
                finish.push(*node);
                stack.pop();
            }
        }
    }
    drop(users);

    let dependencies = Groups::new(count, edges.iter().copied());
    let mut wave = vec![usize::MAX; count];
    let mut members = Vec::new();
    let mut waves = 0;
    for root in finish.into_iter().rev() {
        if wave[root] != usize::MAX {
            continue;
        }
        let mut level = 0;
        members.push(root);
        seen[root] = false;
        let mut next = 0;
        while next < members.len() {
            for &dep in dependencies.at(members[next]) {
                if wave[dep] != usize::MAX {
                    level = level.max(wave[dep] + 1);
                } else if seen[dep] {
                    seen[dep] = false;
                    members.push(dep);
                }
            }
            next += 1;
        }
        for node in members.drain(..) {
            wave[node] = level;
        }
        waves = waves.max(level + 1);
    }
    (waves, wave)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_cycles_and_preserve_original_positions() {
        let mut model = Batch::parse(
            "test.sysml",
            "package Test { part def T; part a:T; part b:T; part c:T; part d:T; }",
        )
        .unwrap();
        // Simulate provisional targets within one package. The first two
        // features refer to one another, the third depends on that cycle.
        let a = model.sites[0].owner;
        let b = model.sites[1].owner;
        model.sites[0].target = Some(b);
        model.sites[1].target = Some(a);
        model.sites[2].target = Some(b);
        model.sites[3].target = None;
        let schedule = Schedule::new(&model, &[2, 0, 3, 1, 2, 0]);
        assert_eq!(schedule.chunks(2), [&[1, 2][..], &[3, 5], &[0, 4]]);
    }

    #[test]
    fn users_follow_the_longest_dependency_chain() {
        let edges = [(0, 1), (0, 2), (1, 3), (3, 1), (3, 2), (2, 4)];
        assert_eq!(dependency_waves(6, &edges), (4, vec![3, 2, 1, 2, 0, 0]));
    }
}
