//! The authenticated snapshot lists group digests in decode order. Only
//! the private store contains blobs. Its per-set inventories are for eviction
//! alone and can never authorize a read.
use super::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) const PREFIX: &[u8; 8] = b"GROUPS01";
const BLOB: Format = Format {
    magic: b"SYSMLGB1",
    prefix: "blob-",
    suffix: ".group",
    temp: ".blob.tmp",
};
const INDEX: Format = Format {
    magic: b"SYSMLGI1",
    prefix: "set-",
    suffix: ".index",
    temp: ".index.tmp",
};
const MAX_GROUPS: usize = 65536;
/// Each reader has at most one blob open.
const MAX_READERS: usize = 16;

fn blob_name(hash: &Hash) -> String {
    use std::fmt::Write;
    let mut name = String::with_capacity(BLOB.prefix.len() + 64 + BLOB.suffix.len());
    name.push_str(BLOB.prefix);
    for byte in hash {
        write!(name, "{byte:02x}").unwrap();
    }
    name.push_str(BLOB.suffix);
    name
}

fn hashes(payload: &[u8]) -> Option<&[Hash]> {
    let (hashes, tail) = payload.strip_prefix(PREFIX)?.as_chunks::<32>();
    (tail.is_empty() && (2..=MAX_GROUPS).contains(&hashes.len())).then_some(hashes)
}

fn inventory(dir: &File, name: String) -> io::Result<Cache> {
    Ok(Cache {
        dir: dir.try_clone()?,
        format: INDEX,
        name,
        count: 0,
        key: [0; 32],
        inputs: None,
    })
}

// Scan only names and the at most MAX_ENTRIES small inventories. Open
// orphan candidates to verify their ownership and marker before unlinking.
fn prune(dir: &File) -> io::Result<()> {
    let mut live = HashSet::new();
    for entry in entries(INDEX, dir)? {
        let index = inventory(dir, entry.name)?;
        if let Some(data) = index.read(None) {
            if let Some(list) = hashes(&data) {
                live.extend(list.iter().map(blob_name));
            }
        }
    }
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if set_id(BLOB, name).is_some()
            && !live.contains(name)
            && matches!(snapshot(BLOB, dir, name), Ok(Some(_)))
        {
            unlinkat(dir, name, AtFlags::empty())?;
        }
    }
    Ok(())
}

fn write_blob(dir: &File, name: &str, data: &[u8]) -> io::Result<()> {
    // Existing content is verified on read against the trusted manifest.
    if let Some((_, meta)) = snapshot(BLOB, dir, name)? {
        if meta.len() == (72 + data.len()) as u64 {
            return Ok(());
        }
    }
    if snapshot(BLOB, dir, BLOB.temp)?.is_some() {
        unlinkat(dir, BLOB.temp, AtFlags::empty())?;
    }
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let mut file = File::from(openat(dir, BLOB.temp, flags, Mode::from_raw_mode(0o600))?);
    let result = (|| {
        file.write_all(BLOB.magic)?;
        file.write_all(set_id(BLOB, name).unwrap().as_bytes())?;
        file.write_all(data)?;
        renameat(dir, BLOB.temp, dir, name)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = unlinkat(dir, BLOB.temp, AtFlags::empty());
    }
    result
}

// Reserve the length in the budget shared by all workers before allocating.
// The inner error is a blob without the expected digest. It stays open, so
// that its inode cannot be reused before remove_damaged compares it.
fn read_blob(dir: &File, hash: &Hash, budget: &AtomicUsize) -> Option<Result<Vec<u8>, File>> {
    let (file, meta) = snapshot(BLOB, dir, &blob_name(hash)).ok()??;
    let len = usize::try_from(meta.len()).ok()?.checked_sub(72)?;
    budget
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(len)
        })
        .ok()?;
    let mut data = Vec::new();
    data.try_reserve_exact(len).ok()?;
    (&file).take(len as u64).read_to_end(&mut data).ok()?;
    let intact = data.len() == len && Sha256::digest(&data)[..] == hash[..];
    Some(if intact { Ok(data) } else { Err(file) })
}

// A later store can repair a damaged group. Never remove a replacement
// published by a concurrent writer.
fn remove_damaged(dir: &File, name: &str, damaged: &File) {
    let (Ok(_lock), Ok(meta)) = (lock(dir), damaged.metadata()) else {
        return;
    };
    if let Ok(Some((_, current))) = snapshot(BLOB, dir, name) {
        if current.ino() == meta.ino() && current.dev() == meta.dev() {
            let _ = unlinkat(dir, name, AtFlags::empty());
        }
    }
}

impl Snapshot {
    fn group_dir(&self, create: bool) -> io::Result<File> {
        let name = if self.user.format.magic == MODEL.magic {
            "bound-groups"
        } else {
            "source-groups"
        };
        child(&self.user.dir, name, create)
    }

    pub(super) fn write_groups(&self, groups: &[Vec<u8>], dropped: &[usize]) -> io::Result<()> {
        if !(2..=MAX_GROUPS).contains(&groups.len()) || dropped.len() != self.user.count {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut budget = MAX_PAYLOAD;
        let mut payload = PREFIX.to_vec();
        for group in groups {
            budget = budget
                .checked_sub(group.len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            payload.extend_from_slice(&Sha256::digest(group));
        }

        let dir = self.group_dir(true)?;
        let _lock = lock(&dir)?;
        let id = set_id(self.user.format, &self.user.name).unwrap();
        let index = inventory(&dir, format!("{}{id}{}", INDEX.prefix, INDEX.suffix))?;
        let result = (|| {
            for (hash, group) in hashes(&payload).unwrap().iter().zip(groups) {
                write_blob(&dir, &blob_name(hash), group)?;
            }
            index.publish_locked(&payload, &[])?;
            self.store(&payload, dropped)
        })();
        prune(&dir)?;
        result
    }

    /// Zero workers selects the available parallelism.
    pub(super) fn read_groups(&self, payload: &[u8], workers: usize) -> Option<Vec<Vec<u8>>> {
        self.read_groups_within(payload, workers, MAX_PAYLOAD)
    }

    fn read_groups_within(
        &self,
        payload: &[u8],
        workers: usize,
        limit: usize,
    ) -> Option<Vec<Vec<u8>>> {
        let list = hashes(payload)?;
        let dir = self.group_dir(false).ok()?;
        let budget = AtomicUsize::new(limit);
        // Skip only groups after a failed one. All groups before the first
        // failure are then read, whatever the number of workers.
        let failed = AtomicUsize::new(usize::MAX);
        let results = sources::collect(
            list.iter().enumerate().collect(),
            sources::available(workers).min(MAX_READERS),
            || (),
            |(), (index, hash)| {
                if index > failed.load(Ordering::Relaxed) {
                    return None;
                }
                let result = read_blob(&dir, hash, &budget);
                if !matches!(result, Some(Ok(_))) {
                    failed.fetch_min(index, Ordering::Relaxed);
                }
                result
            },
        );
        let mut groups = Vec::with_capacity(list.len());
        for (hash, result) in list.iter().zip(results) {
            match result? {
                Ok(data) => groups.push(data),
                Err(damaged) => {
                    remove_damaged(&dir, &blob_name(hash), &damaged);
                    return None;
                }
            }
        }
        Some(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Workspace(PathBuf);
    impl Drop for Workspace {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    impl Workspace {
        fn new(tag: &str) -> Self {
            let path = env::temp_dir().join(format!("sysml-groups-{tag}-{}", std::process::id()));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn snapshot(&self, name: &str, content: u8) -> Snapshot {
            let source = Source {
                path: self.0.join(name),
                role: SourceRole::Model,
                entry: "sysml",
            };
            ModelCache::at(&self.0, &[source], &[vec![content]])
                .unwrap()
                .bound
        }
    }

    #[test]
    fn edit_reuses_blobs_and_corruption_fails_closed() {
        let home = Workspace::new("edit");
        let before = home.snapshot("a.sysml", 1);
        let after = home.snapshot("a.sysml", 2);
        before.write_groups(&[vec![1], vec![]], &[0]).unwrap();
        let dir = before.group_dir(false).unwrap();
        let shared = blob_name(&Sha256::digest([]).into());
        let (original, _) = snapshot(BLOB, &dir, &shared).unwrap().unwrap();
        let groups = [vec![2], vec![]];
        after.write_groups(&groups, &[1]).unwrap();
        assert!(before.read().is_none());
        let data = after.read().unwrap();
        let (payload, counts) = after.user.split(&data).unwrap();
        assert_eq!(counts, [1]);
        assert_eq!(after.read_groups(payload, 1).unwrap(), groups);
        assert!(after
            .read_groups(&payload[..payload.len() - 1], 1)
            .is_none());
        assert_eq!(entries(BLOB, &dir).unwrap().len(), 2);
        assert_eq!(
            snapshot(BLOB, &dir, &shared).unwrap().unwrap().1.ino(),
            original.metadata().unwrap().ino()
        );

        let path = home
            .0
            .join("models/bound-groups")
            .join(blob_name(&Sha256::digest([2]).into()));
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(after.read_groups(payload, 1).is_none());
        after.write_groups(&groups, &[1]).unwrap();
        assert_eq!(after.read_groups(payload, 2).unwrap(), groups);

        fs::remove_file(&path).unwrap();
        symlink(&shared, &path).unwrap();
        for workers in [1, 2] {
            assert!(after.read_groups(payload, workers).is_none());
        }
        assert!(after.write_groups(&groups, &[1]).is_err());
        assert!(path.is_symlink());
    }

    #[test]
    fn any_worker_count_keeps_the_order_and_the_total_limit() {
        let home = Workspace::new("workers");
        let set = home.snapshot("a.sysml", 1);
        // Every seventh group is empty, so some digests repeat.
        let groups: Vec<Vec<u8>> = (0..60).map(|i| vec![i as u8; i % 7 * 1000]).collect();
        set.write_groups(&groups, &[0]).unwrap();
        let data = set.read().unwrap();
        let (payload, _) = set.user.split(&data).unwrap();
        let dir = set.group_dir(false).unwrap();
        let blobs = entries(BLOB, &dir).unwrap().len();
        let total = groups.iter().map(Vec::len).sum();
        for workers in [0, 1, 2, 8, 100] {
            assert!(set.read_groups(payload, workers).unwrap() == groups);
            let exact = set.read_groups_within(payload, workers, total);
            assert!(exact.unwrap() == groups, "{workers}");
            let over = set.read_groups_within(payload, workers, total - 1);
            assert!(over.is_none(), "{workers}");
        }
        // Exceeding the limit does not remove intact groups.
        assert_eq!(entries(BLOB, &dir).unwrap().len(), blobs);
    }

    #[test]
    fn any_worker_count_removes_only_the_first_damaged_group() {
        let home = Workspace::new("damage");
        let set = home.snapshot("a.sysml", 1);
        let groups: Vec<Vec<u8>> = (0..40).map(|i| vec![i as u8; 100 * (i + 1)]).collect();
        set.write_groups(&groups, &[0]).unwrap();
        let data = set.read().unwrap();
        let (payload, _) = set.user.split(&data).unwrap();
        let [first, second] = [3, 7].map(|i| {
            let name = blob_name(&hashes(payload).unwrap()[i]);
            home.0.join("models/bound-groups").join(name)
        });
        for workers in [1, 2, 8] {
            for path in [&first, &second] {
                let mut bytes = fs::read(path).unwrap();
                *bytes.last_mut().unwrap() ^= 1;
                fs::write(path, bytes).unwrap();
            }
            assert!(set.read_groups(payload, workers).is_none());
            assert!(!first.exists() && second.exists(), "{workers}");
            // A missing group is a miss, too.
            assert!(set.read_groups(payload, workers).is_none());
            assert!(second.exists());
            set.write_groups(&groups, &[0]).unwrap();
            assert!(set.read_groups(payload, workers).is_none());
            assert!(first.exists() && !second.exists(), "{workers}");
            set.write_groups(&groups, &[0]).unwrap();
            assert!(set.read_groups(payload, workers).unwrap() == groups);
        }
    }

    #[test]
    fn cleanup_keeps_a_replacement_of_the_damaged_group() {
        let home = Workspace::new("replaced");
        let set = home.snapshot("a.sysml", 1);
        set.write_groups(&[vec![1], vec![2]], &[0]).unwrap();
        let dir = set.group_dir(false).unwrap();
        let name = blob_name(&Sha256::digest([1]).into());
        let (old, _) = snapshot(BLOB, &dir, &name).unwrap().unwrap();
        unlinkat(&dir, name.as_str(), AtFlags::empty()).unwrap();
        write_blob(&dir, &name, &[1]).unwrap();
        remove_damaged(&dir, &name, &old);
        let (current, _) = snapshot(BLOB, &dir, &name).unwrap().unwrap();
        remove_damaged(&dir, &name, &current);
        assert!(snapshot(BLOB, &dir, &name).unwrap().is_none());
    }

    #[test]
    fn inventory_eviction_preserves_shared_groups() {
        let home = Workspace::new("evict");
        for i in 0..=MAX_ENTRIES {
            let set = home.snapshot(&format!("{i}.sysml"), 1);
            set.write_groups(&[vec![i as u8], vec![]], &[0]).unwrap();
        }
        let dir = home.snapshot("a.sysml", 1).group_dir(false).unwrap();
        assert_eq!(entries(INDEX, &dir).unwrap().len(), MAX_ENTRIES);
        assert_eq!(entries(BLOB, &dir).unwrap().len(), MAX_ENTRIES + 1);
    }
}
