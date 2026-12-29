//! Project files can come from an untrusted checkout. A checksum stored next
//! to the payload cannot authorize decoding. Keep a second copy of the digest,
//! keyed by the exact input and build, in the user's private cache.
use super::*;
use crate::batch::ModelInput;
use rustix::fs::mkdirat;
use std::fs;
use std::sync::Mutex;

mod archive;
mod cluster;
mod groups;
mod literals;
use archive::Pending;

const MODEL: Format = Format {
    magic: b"SYSMLMD1",
    prefix: "sysml-model-",
    suffix: ".bin",
    temp: ".sysml-model.tmp",
};
const DIGEST: Format = Format {
    magic: b"SYSMLDG1",
    suffix: ".digest",
    temp: ".sysml-model-digest.tmp",
    ..MODEL
};

/// A freshly bound graph identified by its complete ordered input.
pub struct ModelCache {
    bound: Snapshot,
    library: Option<Cache>,
    /// The base of grouped snapshots, instead of the library on disk.
    live: Option<Library>,
    archive_key: Option<Hash>,
    pending: Mutex<Option<Pending>>,
}

struct Snapshot {
    user: Cache,
    project: Option<File>,
    digest_format: Format,
}

fn project(sources: &[Source]) -> Option<File> {
    let mut common = None::<PathBuf>;
    let mut visited = std::collections::HashSet::new();
    for source in sources.iter().filter(|s| s.role == SourceRole::Model) {
        let path = source.path.parent()?;
        if !visited.insert(path.as_os_str()) {
            continue;
        }
        let parent = fs::canonicalize(if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        })
        .ok()?;
        if let Some(root) = &mut common {
            while !parent.starts_with(&root) {
                if !root.pop() {
                    return None;
                }
            }
        } else {
            common = Some(parent);
        }
    }
    let common = common?;
    for root in common.ancestors() {
        let marker = |name| fs::symlink_metadata(root.join(name)).ok();
        if marker(".git").is_some_and(|m| m.is_dir() || m.is_file())
            || marker(".project.json").is_some_and(|m| m.is_file())
        {
            let dir = File::from(rustix::fs::open(root, DIR_FLAGS, Mode::empty()).ok()?);
            let meta = dir.metadata().ok()?;
            return (meta.uid() == geteuid().as_raw() && meta.mode() & 0o200 != 0).then_some(dir);
        }
    }
    None
}

// Anchor all child operations to the opened parent. Never follow a project
// symlink, chmod a pre-existing directory or overwrite an existing ignore file.
fn child(parent: &File, name: &str, create: bool) -> io::Result<File> {
    if create {
        match mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => (),
            Err(e) => return Err(e.into()),
        }
    }
    let dir = File::from(openat(parent, name, DIR_FLAGS, Mode::empty())?);
    private(&dir)
        .filter(|m| !create || m.mode() & 0o200 != 0)
        .ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(dir)
}

// Called with the project cache writer lock. Create a missing ignore file
// exclusively and accept an existing one only when it ignores everything.
fn ignore_files(dir: &File) -> io::Result<()> {
    let write = OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::WRONLY;
    match openat(dir, ".gitignore", write, Mode::from_raw_mode(0o600)) {
        Ok(fd) => return File::from(fd).write_all(b"*\n"),
        Err(rustix::io::Errno::EXIST) => (),
        Err(e) => return Err(e.into()),
    }
    let read = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::RDONLY;
    let file = File::from(openat(dir, ".gitignore", read, Mode::empty())?);
    let meta = file.metadata()?;
    if meta.is_file()
        && meta.nlink() == 1
        && meta.uid() == geteuid().as_raw()
        && meta.mode() & 0o022 == 0
    {
        let mut contents = Vec::new();
        file.take(4).read_to_end(&mut contents)?;
        if matches!(contents.as_slice(), b"*" | b"*\n" | b"*\r\n") {
            return Ok(());
        }
    }
    Err(io::ErrorKind::PermissionDenied.into())
}

impl ModelCache {
    pub fn enabled() -> bool {
        Cache::enabled()
    }

    pub fn new(sources: &[Source], bytes: &[Vec<u8>]) -> Option<Self> {
        Self::at(&location()?, sources, bytes)
    }

    /// Like [Self::new], hashing the sources in parallel. Zero workers uses
    /// the available parallelism. The keys do not depend on the count.
    pub(crate) fn new_with(sources: &[Source], bytes: &[Vec<u8>], workers: usize) -> Option<Self> {
        Self::open(&location()?, sources, bytes, workers)
    }

    fn at(path: &Path, sources: &[Source], bytes: &[Vec<u8>]) -> Option<Self> {
        Self::open(path, sources, bytes, 1)
    }

    fn open(path: &Path, sources: &[Source], bytes: &[Vec<u8>], workers: usize) -> Option<Self> {
        Self::open_digests(path, sources, || digests(bytes, workers))
    }

    /// The cache for models over a live library, as long as its snapshot is
    /// the one on disk. Only grouped snapshots are used, since a full one has
    /// a library of its own, with other handles.
    pub(crate) fn over(
        library: &Library,
        models: &[Source],
        bytes: &[Vec<u8>],
        workers: usize,
    ) -> Option<Self> {
        let files = &library.1.as_ref()?.files;
        let sources: Vec<_> = files.sources.iter().chain(models).cloned().collect();
        let mut cache = Self::open_digests(&location()?, &sources, || {
            let mut texts = files.texts.clone();
            texts.extend(digests(bytes, workers));
            texts
        })?;
        cache.stored_library()?;
        cache.live = Some(library.clone());
        Some(cache)
    }

    /// The number of leading files that a live library supplies.
    fn live_files(&self) -> usize {
        let origin = self.live.as_ref().and_then(|library| library.1.as_ref());
        origin.map_or(0, |origin| origin.dropped.len())
    }

    fn open_digests(
        path: &Path,
        sources: &[Source],
        digests: impl FnOnce() -> Vec<TextDigest>,
    ) -> Option<Self> {
        if !sources.iter().any(|s| s.role == SourceRole::Model) {
            return None;
        }
        // The library key below reuses the digests of the leading sources.
        let (texts, (name, key, archive_key)) = ModelInput::timed("model_fingerprint", || {
            let texts = digests();
            let keys = fingerprint(MODEL, env!("SYSML_MODEL_CACHE_ID"), sources, &texts)?;
            Some((texts, keys))
        })?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .ok()?;
        let root = directory(path).ok()?;
        let dir = child(&root, "models", true).ok()?;
        let prefix = sources.partition_point(|s| s.role == SourceRole::Library);
        let models = &sources[prefix..];
        let multiple = models.len() > 1 && models.iter().all(|s| s.role == SourceRole::Model);
        Some(Self {
            library: ModelInput::timed("library_fingerprint", || {
                Cache::open(path, &sources[..prefix], &texts[..prefix])
            }),
            live: None,
            archive_key: multiple.then_some(archive_key),
            pending: Mutex::default(),
            bound: Snapshot {
                digest_format: DIGEST,
                user: Cache {
                    format: MODEL,
                    dir,
                    name,
                    key,
                    count: sources.len(),
                    inputs: None,
                },
                project: project(sources),
            },
        })
    }

    /// Restore the graph for this key. The literal path also calls this with
    /// the key of an older graph, so callers time the lookup as a whole.
    pub fn load(&self, workers: usize) -> Option<(Batch, Vec<usize>)> {
        let data = ModelInput::timed_lookup(
            ["model_snapshot_read_hit", "model_snapshot_read_miss"],
            || self.bound.read(),
        )?;
        let (payload, counts) = self.bound.user.split(&data)?;
        let model = if payload.starts_with(groups::PREFIX) {
            let groups = ModelInput::timed_lookup(
                ["model_groups_read_hit", "model_groups_read_miss"],
                || cluster::unpack(self.bound.read_groups(payload, workers)?),
            )?;
            let slices: Vec<_> = groups.iter().map(Vec::as_slice).collect();
            let (library, dropped) = ModelInput::timed_lookup(
                ["model_base_hit_inclusive", "model_base_miss_inclusive"],
                || match &self.live {
                    Some(live) => Some((live.clone(), live.1.as_ref()?.dropped.to_vec())),
                    None => self.library.as_ref()?.load(workers),
                },
            )?;
            if !counts.starts_with(&dropped) {
                return None;
            }
            Batch(ModelInput::timed_lookup(
                ["model_groups_decode_hit", "model_groups_decode_miss"],
                || library.0.decode_groups(&slices, workers),
            )?)
        } else if self.live.is_some() {
            return None;
        } else {
            ModelInput::timed_lookup(
                ["model_whole_decode_hit", "model_whole_decode_miss"],
                || Batch::decode_cache(payload, workers),
            )?
        };
        Some((model, counts))
    }

    // Reuse the prefix fingerprint when the model changed.
    pub(crate) fn library_cache(&self) -> Option<Cache> {
        let cache = self.library.as_ref()?;
        Some(Cache {
            dir: cache.dir.try_clone().ok()?,
            name: cache.name.clone(),
            inputs: cache.inputs.clone(),
            ..*cache
        })
    }

    // A failed library publication must not leave the model depending on
    // a missing or outdated base. Only probe the header here. The loader
    // verifies the complete snapshot before decoding any of its contents.
    fn stored_library(&self) -> Option<()> {
        let cache = self.library.as_ref()?;
        let (mut file, _) = snapshot(LIBRARY, &cache.dir, &cache.name).ok()??;
        let mut key = [0; 32];
        file.read_exact(&mut key).ok()?;
        (key == cache.key).then_some(())
    }

    /// Publish a bound graph, then the prepared sources it was built from.
    pub fn store(&self, model: &Batch, dropped: &[usize]) -> io::Result<()> {
        ModelInput::timed("model_store_inclusive", || self.publish(model, dropped))
    }

    fn publish(&self, model: &Batch, dropped: &[usize]) -> io::Result<()> {
        let grouped = self
            .stored_library()
            .and_then(|()| {
                ModelInput::timed("model_groups_encode", || {
                    let groups = model.encode_groups()?;
                    Some(cluster::pack(model, groups))
                })
            })
            .is_some_and(|groups| {
                ModelInput::timed("model_groups_write", || {
                    self.bound.write_groups(&groups, dropped).is_ok()
                })
            });
        if !grouped {
            // A live library would never read a full snapshot.
            if self.live.is_some() {
                return Err(io::ErrorKind::Unsupported.into());
            }
            let payload = ModelInput::timed("model_whole_encode", || model.encode_cache())
                .ok_or(io::ErrorKind::InvalidData)?;
            ModelInput::timed("model_whole_write", || self.bound.store(&payload, dropped))?;
        }
        if let Some(pending) = self.pending.lock().ok().and_then(|mut slot| slot.take()) {
            ModelInput::timed("source_archive_store", || {
                pending.store(model);
            });
        }
        Ok(())
    }
}

impl Snapshot {
    fn digest(&self) -> io::Result<Cache> {
        Ok(Cache {
            format: self.digest_format,
            name: self
                .user
                .name
                .replace(self.user.format.suffix, self.digest_format.suffix),
            dir: self.user.dir.try_clone()?,
            count: 0,
            key: self.user.key,
            inputs: None,
        })
    }

    fn local(&self, create: bool) -> io::Result<Cache> {
        let root = self.project.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let dir = child(root, ".sysml-cache", create)?;
        Ok(Cache {
            format: self.user.format,
            name: self.user.name.clone(),
            dir,
            count: self.user.count,
            key: self.user.key,
            inputs: None,
        })
    }

    fn read_project(&self) -> Option<Vec<u8>> {
        let local = self.local(false).ok()?;
        let trusted: Hash = self.digest().ok()?.read(None)?.try_into().ok()?;
        local.read(Some(&trusted))
    }

    fn read(&self) -> Option<Vec<u8>> {
        self.read_project().or_else(|| self.user.read(None))
    }

    fn write_project(&self, payload: &[u8], dropped: &[usize]) -> io::Result<()> {
        let local = self.local(true)?;
        let _guard = lock(&local.dir)?;
        ignore_files(&local.dir)?;
        let digest = local.publish_locked(payload, dropped)?;
        self.digest()?.publish(&digest, &[])?;
        Ok(())
    }

    fn store(&self, payload: &[u8], dropped: &[usize]) -> io::Result<()> {
        self.write_project(payload, dropped)
            .or_else(|_| self.user.publish(payload, dropped).map(|_| ()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::prepare_buffers;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Project(PathBuf);
    impl Project {
        fn new(tag: &str) -> Self {
            let path = env::temp_dir().join(format!("sysml-model-{tag}-{}", std::process::id()));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            fs::create_dir(path.join("project")).unwrap();
            fs::write(path.join("project/.project.json"), b"{}").unwrap();
            Self(path)
        }

        fn cache(&self) -> (ModelCache, Batch) {
            let path = self.0.join("project/test.sysml");
            let source = Source {
                path: path.clone(),
                role: SourceRole::Model,
                entry: "sysml",
            };
            let text = b"package Test;";
            let records = prepare_buffers(&[(path, text)], SourceRole::Model, 1).unwrap();
            let cache = ModelCache::at(&self.0.join("user"), &[source], &[text.to_vec()]).unwrap();
            (cache, Batch::bind_prepared(records, 1).unwrap())
        }
    }
    impl Drop for Project {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn roles_separate_model_sets_and_only_model_paths_choose_the_project() {
        let project = Project::new("roles");
        let base = project.0.join("project");
        fs::create_dir(base.join("nested")).unwrap();
        fs::create_dir(base.join("nested/.git")).unwrap();
        let source = |path, role| Source {
            path,
            role,
            entry: "sysml",
        };
        let mut sources = [
            source(project.0.join("lib.sysml"), SourceRole::Library),
            source(base.join("nested/a.sysml"), SourceRole::Model),
            source(base.join("b.sysml"), SourceRole::Model),
        ];
        let bytes = digests(&[vec![], vec![], vec![]], 1);
        let key = fingerprint(MODEL, "build", &sources, &bytes).unwrap();
        let root = super::project(&sources).unwrap();
        assert_eq!(
            root.metadata().unwrap().ino(),
            base.metadata().unwrap().ino()
        );
        let nested = super::project(&sources[..2]).unwrap();
        assert_eq!(
            nested.metadata().unwrap().ino(),
            base.join("nested").metadata().unwrap().ino()
        );
        sources[0].role = SourceRole::Model;
        assert_ne!(key, fingerprint(MODEL, "build", &sources, &bytes).unwrap());
    }

    #[test]
    fn reuse_only_unchanged_sources_from_an_authenticated_archive() {
        let project = Project::new("archive");
        let files = ["a.sysml", "b.sysml"].map(|name| Source {
            path: project.0.join("project").join(name),
            role: SourceRole::Model,
            entry: "sysml",
        });
        let mut bytes = [
            b"package A { part def Axle; }".to_vec(),
            b"package B { part useAxle : A::Axle; }".to_vec(),
        ];
        let open =
            |bytes: &[Vec<u8>]| ModelCache::at(&project.0.join("user"), &files, bytes).unwrap();
        let hits = |cache: &ModelCache| cache.pending.lock().unwrap().as_ref().unwrap().reused;
        let initial = open(&bytes);
        let records = initial.prepared(&files, &bytes, 2);
        assert_eq!(hits(&initial), 0);
        let model = Batch::bind_prepared(records, 1).unwrap();
        let hints = model.resolution_hints();
        assert!(!hints.is_empty());
        initial.store(&model, &[0, 0]).unwrap();

        bytes[0] = b"package A { part def Hub; }".to_vec();
        let next = open(&bytes);
        assert!(next.load(1).is_none());
        let records = next.prepared(&files, &bytes, 2);
        assert_eq!(hits(&next), 1);
        assert_eq!(next.previous().unwrap(), hints);
        for ((file, text), record) in files.iter().zip(&bytes).zip(records) {
            assert_eq!(record.encode_cache(), parse(file, text).encode_cache());
        }

        // Recompute the public checksum after modifying an archive in the project.
        let archive = next.archive().unwrap();
        let mut payload = archive.read().unwrap();
        *payload.last_mut().unwrap() ^= 1;
        archive
            .local(false)
            .unwrap()
            .publish(&payload, &[])
            .unwrap();
        let rejected = open(&bytes);
        rejected.prepared(&files, &bytes, 1);
        assert_eq!(hits(&rejected), 0);
        assert!(rejected.previous().is_none());
    }

    #[test]
    fn grouped_model_needs_an_intact_library_and_all_its_documents() {
        let project = Project::new("base");
        let user = project.0.join("user");
        let files = ["lib.sysml", "a.sysml", "b.sysml"].map(|name| Source {
            path: project.0.join("project").join(name),
            role: if name == "lib.sysml" {
                SourceRole::Library
            } else {
                SourceRole::Model
            },
            entry: "sysml",
        });
        let bytes = [
            b"package Kit { part def Axle; }".to_vec(),
            b"package A { part useAxle : Kit::Axle; }".to_vec(),
            b"package B { alias local for A::useAxle; }".to_vec(),
        ];
        let cache = ModelCache::at(&user, &files, &bytes).unwrap();
        let base = cache.library_cache().unwrap();
        let library = Library::bind_prepared(vec![parse(&files[0], &bytes[0])], 1).unwrap();
        base.store(&library, &[0]).unwrap();
        let model = library
            .into_model(cache.prepared(&files[1..], &bytes[1..], 1), 1)
            .unwrap();
        let counts = [0, 1, 2];
        cache.store(&model, &counts).unwrap();
        let data = cache.bound.read().unwrap();
        let (payload, _) = cache.bound.user.split(&data).unwrap();
        assert_eq!(
            cluster::unpack(cache.bound.read_groups(payload, 2).unwrap())
                .unwrap()
                .len(),
            3
        );
        let (mut restored, dropped) = cache.load(2).unwrap();
        assert_eq!(dropped, counts);
        assert!(restored.report().unwrap().unresolved.is_empty());

        fs::remove_dir_all(user.join("models/bound-groups")).unwrap();
        assert!(cache.load(1).is_none());
        cache.store(&model, &counts).unwrap();
        assert!(cache.load(1).is_some());
        let path = user.join(base.name);
        let mut damaged = fs::read(&path).unwrap();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&path, damaged).unwrap();
        assert!(cache.load(1).is_none());
        fs::remove_file(path).unwrap();
        // Without a persisted base the full snapshot remains self-contained.
        cache.store(&model, &counts).unwrap();
        assert_eq!(cache.load(2).unwrap().1, counts);
    }

    #[test]
    fn archive_allows_model_edits_but_invalidates_library_edits() {
        let source = |name: &str, role| Source {
            path: name.into(),
            role,
            entry: "sysml",
        };
        let files = [
            source("lib.sysml", SourceRole::Library),
            source("model.sysml", SourceRole::Model),
        ];
        let key = |bytes: &[Vec<u8>]| {
            fingerprint(MODEL, "build", &files, &digests(bytes, 1))
                .unwrap()
                .2
        };
        let original = key(&[vec![1], vec![2]]);
        assert_eq!(original, key(&[vec![1], vec![3]]));
        assert_ne!(original, key(&[vec![3], vec![2]]));
    }

    #[test]
    fn shared_digests_give_the_standalone_library_key_for_any_worker_count() {
        let project = Project::new("digests");
        let user = project.0.join("user");
        let files = ["lib.sysml", "a.sysml", "b.sysml"].map(|name| Source {
            path: project.0.join("project").join(name),
            role: if name == "lib.sysml" {
                SourceRole::Library
            } else {
                SourceRole::Model
            },
            entry: "sysml",
        });
        let mut bytes = [vec![1], vec![2], vec![3]];
        let keys = |bytes: &[Vec<u8>], workers| {
            let cache = ModelCache::open(&user, &files, bytes, workers).unwrap();
            let library = cache.library_cache().unwrap();
            let archive = cache.archive_key.unwrap();
            ((library.name, library.key), archive, cache.bound.user.key)
        };
        let original = keys(&bytes, 1);
        for workers in [0, 2, 8] {
            assert_eq!(keys(&bytes, workers), original);
        }
        let library = Cache::at(&user, &files[..1], &bytes[..1]).unwrap();
        assert_eq!((library.name, library.key), original.0);

        bytes[1] = vec![4];
        let edited = keys(&bytes, 2);
        assert_eq!(edited.0, original.0);
        assert_eq!(edited.1, original.1);
        assert_ne!(edited.2, original.2);
        bytes[0] = vec![5];
        let edited = keys(&bytes, 2);
        assert_eq!(edited.0 .0, original.0 .0);
        assert_ne!(edited.0 .1, original.0 .1);
        assert_ne!(edited.1, original.1);
    }

    #[test]
    fn project_requires_private_digest_even_with_a_valid_public_checksum() {
        let project = Project::new("auth");
        let storage = project.0.join("project/.sysml-cache");
        DirBuilder::new().mode(0o700).create(&storage).unwrap();
        let (cache, model) = project.cache();
        cache.store(&model, &[1]).unwrap();
        assert_eq!(fs::read(storage.join(".gitignore")).unwrap(), b"*\n");
        assert_eq!(cache.load(1).unwrap().1, [1]);
        let local = cache.bound.local(false).unwrap();
        // Another checkout can supply an intact snapshot with changed counts.
        local.publish(&model.encode_cache().unwrap(), &[2]).unwrap();
        assert!(local.read(None).is_some());
        assert!(cache.load(1).is_none());
        cache.store(&model, &[1]).unwrap();
        let name = cache.bound.digest().unwrap().name;
        fs::remove_file(project.0.join("user/models").join(name)).unwrap();
        assert!(cache.load(1).is_none());
    }

    #[test]
    fn existing_ignore_rules_and_project_symlinks_are_preserved() {
        let project = Project::new("fallback");
        let storage = project.0.join("project/.sysml-cache");
        DirBuilder::new().mode(0o700).create(&storage).unwrap();
        let ignore = storage.join(".gitignore");
        fs::write(&ignore, b"*\n!*.bin\n").unwrap();
        let (cache, model) = project.cache();
        cache.store(&model, &[1]).unwrap();
        assert_eq!(cache.load(1).unwrap().1, [1]);
        assert_eq!(fs::read(&ignore).unwrap(), b"*\n!*.bin\n");
        assert_eq!(fs::read_dir(&storage).unwrap().count(), 1);
        let target = project.0.join("other");
        fs::rename(&storage, &target).unwrap();
        symlink(&target, &storage).unwrap();
        cache.store(&model, &[2]).unwrap();
        assert_eq!(cache.load(1).unwrap().1, [2]);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
        let root = project.0.join("project");
        fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(project.cache().0.bound.project.is_none());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    }
}
