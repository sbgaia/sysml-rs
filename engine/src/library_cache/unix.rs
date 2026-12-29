use super::*;
use crate::sources::SourceRole;
use rustix::fs::{flock, openat, renameat, unlinkat, AtFlags, FlockOperation, Mode, OFlags};
use rustix::process::geteuid;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{DirBuilder, File};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;
use std::sync::Arc;

mod clean;
mod model;
mod resident;
pub use clean::CleanCheck;
pub use model::ModelCache;
use resident::{Identity, Lookup, Resident, Timer};

#[derive(Clone, Copy)]
struct Format {
    magic: &'static [u8; 8],
    prefix: &'static str,
    suffix: &'static str,
    temp: &'static str,
}
const LIBRARY: Format = Format {
    magic: b"SYSMLRS1",
    prefix: "sysml-library-",
    suffix: ".bin",
    temp: ".sysml-library-shared.tmp",
};
const MAX_ENTRIES: usize = 8;
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

const MAX_PAYLOAD: usize = 128 * 1024 * 1024;
/// Part of the library format. Change the version in build.rs along with it.
const CHECKSUM_CHUNK: usize = 1024 * 1024;
type Hash = [u8; 32];

/// A private snapshot for one ordered set of library inputs.
pub struct Cache {
    format: Format,
    dir: File,
    name: String,
    count: usize,
    key: Hash,
    /// What a library key covers. None for the other formats.
    inputs: Option<Arc<LibraryFiles>>,
}

struct LibraryFiles {
    sources: Vec<Source>,
    texts: Vec<TextDigest>,
}

/// The exact files that a live library was bound from, and what each of them
/// dropped. A model key needs no second look at files that can have changed.
#[derive(Clone)]
pub(crate) struct Origin {
    files: Arc<LibraryFiles>,
    dropped: Arc<[usize]>,
}

impl Origin {
    pub(crate) fn dropped(&self) -> &[usize] {
        &self.dropped
    }
}

fn location() -> Option<PathBuf> {
    if let Some(value) =
        env::var_os("SYSML_RS_CACHE_DIR").or_else(|| env::var_os("SYSML_LIBRARY_CACHE"))
    {
        let path = PathBuf::from(value);
        return path.is_absolute().then_some(path);
    }
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".cache")))?;
    base.is_absolute().then(|| base.join("sysml-rs"))
}

fn private(file: &File) -> Option<std::fs::Metadata> {
    let meta = file.metadata().ok()?;
    (meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0).then_some(meta)
}

fn directory(path: &Path) -> io::Result<File> {
    let dir = File::from(rustix::fs::open(path, DIR_FLAGS, Mode::empty())?);
    private(&dir).ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(dir)
}

/// An exclusive directory lock that is held until the guard is dropped.
#[must_use]
struct DirLock(OwnedFd);

impl Drop for DirLock {
    // Closing is not enough. A child process forked by another thread shares
    // the open file description, and thus the lock, until it calls exec.
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn lock(dir: &File) -> io::Result<DirLock> {
    let fd = openat(dir, ".", DIR_FLAGS, Mode::empty())?;
    flock(&fd, FlockOperation::NonBlockingLockExclusive)?;
    Ok(DirLock(fd))
}

/// Open a private regular file with a single link, without following symlinks.
fn private_file(dir: &File, name: &str) -> io::Result<Option<(File, std::fs::Metadata)>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match openat(dir, name, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let meta = private(&file)
        .filter(|m| m.is_file() && m.nlink() == 1)
        .ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(Some((file, meta)))
}

// Only replace or remove private files carrying our marker and set ID.
// A damaged payload can still be replaced after a failed checksum.
fn snapshot(
    format: Format,
    dir: &File,
    name: &str,
) -> io::Result<Option<(File, std::fs::Metadata)>> {
    let Some((mut file, meta)) = private_file(dir, name)? else {
        return Ok(None);
    };
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    if &magic != format.magic {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if name != format.temp {
        let mut id = [0; 64];
        file.read_exact(&mut id)?;
        if Some(id.as_slice()) != set_id(format, name).map(str::as_bytes) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(Some((file, meta)))
}

fn set_id(format: Format, name: &str) -> Option<&str> {
    let id = name
        .strip_prefix(format.prefix)?
        .strip_suffix(format.suffix)?;
    (id.len() == 64
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')))
    .then_some(id)
}

struct Entry {
    name: String,
    size: u64,
    modified: std::time::SystemTime,
}

fn entries(format: Format, dir: &File) -> io::Result<Vec<Entry>> {
    entries_with(format, dir, |name| {
        Ok(snapshot(format, dir, name)?.map(|(_, meta)| meta))
    })
}

/// List the files with a name of this format that `recognize` accepts as ours.
fn entries_with(
    format: Format,
    dir: &File,
    recognize: impl Fn(&str) -> io::Result<Option<std::fs::Metadata>>,
) -> io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if set_id(format, name).is_none() {
            continue;
        }
        if let Ok(Some(meta)) = recognize(name) {
            found.push(Entry {
                name: name.into(),
                size: meta.len(),
                modified: meta.modified()?,
            });
        }
    }
    Ok(found)
}

fn inspect(directory_path: Option<PathBuf>, clear: bool) -> io::Result<Status> {
    let mut status = Status {
        directory: directory_path,
        ..Status::default()
    };
    let Some(path) = &status.directory else {
        return Ok(status);
    };
    let dir = match directory(path) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(status),
        Err(e) => return Err(e),
    };
    let _lock = clear.then(|| lock(&dir)).transpose()?;
    for entry in entries(LIBRARY, &dir)? {
        if clear {
            unlinkat(&dir, entry.name.as_str(), AtFlags::empty())?;
        }
        status.entries += 1;
        status.bytes += entry.size;
    }
    Ok(status)
}

/// Count recognized private snapshots without creating a cache directory.
pub fn status() -> io::Result<Status> {
    inspect(location(), false)
}

/// Remove all recognized library snapshots and return the number removed.
/// Clean-check markers are removed as well, but not counted.
pub fn clear() -> io::Result<usize> {
    resident::clear();
    clear_at(location())
}

// The markers go first. If another process is writing one, this fails before
// any library snapshot is removed.
fn clear_at(root: Option<PathBuf>) -> io::Result<usize> {
    if let Some(root) = &root {
        clean::clear(root)?;
    }
    Ok(inspect(root, true)?.entries)
}

/// The length and SHA-256 of one source text.
type TextDigest = (u64, Hash);

// Hash each text once, in input order. All keys of a load share the result.
fn digests(bytes: &[Vec<u8>], workers: usize) -> Vec<TextDigest> {
    sources::collect(
        bytes.iter().collect(),
        workers,
        || (),
        |(), text| (text.len() as u64, Sha256::digest(text).into()),
    )
}

fn fingerprint(
    format: Format,
    build: &str,
    sources: &[Source],
    texts: &[TextDigest],
) -> Option<(String, Hash, Hash)> {
    if sources.is_empty() || sources.len() != texts.len() {
        return None;
    }
    let mut paths = Sha256::new();
    for source in sources {
        if format.magic == LIBRARY.magic {
            if source.role != SourceRole::Library {
                return None;
            }
        } else {
            paths.update([match source.role {
                SourceRole::Library => 0,
                SourceRole::Model => 1,
            }]);
        }
        for field in [
            source.path.as_os_str().as_encoded_bytes(),
            source.entry.as_bytes(),
        ] {
            paths.update((field.len() as u64).to_le_bytes());
            paths.update(field);
        }
    }
    let id = paths.finalize();
    // Keys used to cover the texts themselves. File names do not depend on
    // this marker, so that older snapshots are replaced and not orphaned.
    let mut hash = Sha256::new()
        .chain_update(format.magic)
        .chain_update(b"source-digests-v2\0")
        .chain_update(build)
        .chain_update(sysml_syntax::CACHE_VARIANT)
        .chain_update(id);
    // The prepared-source archive can survive model text edits, but all
    // paths, roles, grammars and leading library inputs must still agree.
    let prefix = sources.partition_point(|s| s.role == SourceRole::Library);
    let add = |hash: &mut Sha256, (len, digest): &TextDigest| {
        hash.update(len.to_le_bytes());
        hash.update(digest);
    };
    for text in &texts[..prefix] {
        add(&mut hash, text);
    }
    let archive = hash
        .clone()
        .chain_update(b"prepared-sources-v1")
        .finalize()
        .into();
    for text in &texts[prefix..] {
        add(&mut hash, text);
    }
    Some((
        format!("{}{id:x}{}", format.prefix, format.suffix),
        hash.finalize().into(),
        archive,
    ))
}

impl Cache {
    /// Whether a cache location is configured. The directory is checked on open.
    pub fn enabled() -> bool {
        location().is_some()
    }

    /// Use the exact same source bytes for this key and for binding.
    pub fn new(sources: &[Source], bytes: &[Vec<u8>]) -> Option<Self> {
        Self::at(&location()?, sources, bytes)
    }

    /// Like [Self::new], hashing the sources in parallel. Zero workers uses
    /// the available parallelism. The key does not depend on the count.
    pub(crate) fn new_with(sources: &[Source], bytes: &[Vec<u8>], workers: usize) -> Option<Self> {
        Self::open(&location()?, sources, &digests(bytes, workers))
    }

    fn at(path: &Path, sources: &[Source], bytes: &[Vec<u8>]) -> Option<Self> {
        Self::open(path, sources, &digests(bytes, 1))
    }

    fn open(path: &Path, sources: &[Source], texts: &[TextDigest]) -> Option<Self> {
        let (name, key, _) = fingerprint(LIBRARY, env!("SYSML_LIBRARY_CACHE_ID"), sources, texts)?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .ok()?;
        Some(Self {
            format: LIBRARY,
            dir: directory(path).ok()?,
            name,
            count: sources.len(),
            key,
            inputs: Some(Arc::new(LibraryFiles {
                sources: sources.to_vec(),
                texts: texts.to_vec(),
            })),
        })
    }

    /// Tell a library which files it has, so that its models can be cached.
    /// It must be bound from every source of this key.
    pub fn identify(&self, library: Library, dropped: &[usize]) -> Library {
        let files = self.inputs.clone().filter(|_| dropped.len() == self.count);
        let origin = files.map(|files| Origin {
            files,
            dropped: dropped.into(),
        });
        Library(library.0, origin)
    }

    /// A failed integrity check or an incompatible snapshot is a cache miss.
    /// Repeated loads in one process verify the snapshot again but can share
    /// the library decoded from it. SYSML_TRY_NO_RESIDENT=1 turns that off.
    pub fn load(&self, workers: usize) -> Option<(Library, Vec<usize>)> {
        let (library, dropped) = self.load_with(workers, resident::shared())?;
        Some((self.identify(library, &dropped), dropped))
    }

    fn load_with(
        &self,
        workers: usize,
        resident: Option<&Resident>,
    ) -> Option<(Library, Vec<usize>)> {
        let timer = Timer::start();
        let read = self.read_verified(None, workers);
        timer.finish("library_read");
        let Some((data, content)) = read else {
            if let Some(resident) = resident {
                resident.clear();
            }
            return None;
        };
        let (payload, dropped) = self.split(&data)?;

        let resident = resident.and_then(|r| Some((r, self.identity(content)?)));
        let mut keep = None;
        if let Some((resident, id)) = resident {
            let timer = Timer::start();
            match resident.find(id, workers) {
                Lookup::Hit(library) => {
                    timer.finish("library_resident_hit");
                    return Some((library, dropped));
                }
                Lookup::Repeated => keep = Some((resident, id)),
                Lookup::First => {}
            }
        }
        let timer = Timer::start();
        let library = Library::decode_cache(payload, workers);
        timer.finish("library_decode");
        let library = match keep {
            Some((resident, id)) => resident.keep(id, workers, library?),
            None => library?,
        };
        Some((library, dropped))
    }

    fn identity(&self, content: Hash) -> Option<Identity> {
        let dir = self.dir.metadata().ok()?;
        Some(Identity {
            directory: (dir.dev(), dir.ino()),
            input: self.key,
            content,
        })
    }

    fn read(&self, trusted: Option<&Hash>) -> Option<Vec<u8>> {
        self.read_verified(trusted, 1).map(|(data, _)| data)
    }

    // The data with the checksum that it was found to have.
    fn read_verified(&self, trusted: Option<&Hash>, workers: usize) -> Option<(Vec<u8>, Hash)> {
        let (mut file, meta) = snapshot(self.format, &self.dir, &self.name).ok()??;
        let len = usize::try_from(meta.len())
            .ok()?
            .checked_sub(self.format.magic.len() + 64 + 32 + 32)?;
        if len > MAX_PAYLOAD {
            return None;
        }
        let mut key = [0; 32];
        file.read_exact(&mut key).ok()?;
        if key != self.key {
            return None;
        }
        let mut checksum = [0; 32];
        file.read_exact(&mut checksum).ok()?;
        if trusted.is_some_and(|digest| digest != &checksum) {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(len).ok()?;
        file.take(len as u64).read_to_end(&mut data).ok()?;
        if data.len() != len {
            return None;
        }
        let (counts, payload) = data.split_at_checked(self.count.checked_mul(8)?)?;
        if self.checksum(counts, payload, workers) != checksum {
            return None;
        }
        Some((data, checksum))
    }

    fn split<'a>(&self, data: &'a [u8]) -> Option<(&'a [u8], Vec<usize>)> {
        let split = self.count.checked_mul(8)?;
        let (counts, payload) = data.split_at_checked(split)?;
        let dropped = counts
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| usize::try_from(u64::from_le_bytes(*b)).ok())
            .collect::<Option<Vec<_>>>()?;
        Some((payload, dropped))
    }

    // Large library payloads use a hash of their chunk hashes, which does not
    // depend on the worker count. Everything else is hashed in one piece.
    fn checksum(&self, counts: &[u8], payload: &[u8], workers: usize) -> Hash {
        if self.format.magic == LIBRARY.magic && payload.len() > CHECKSUM_CHUNK {
            let hashes: Vec<Hash> = sources::collect(
                payload.chunks(CHECKSUM_CHUNK).collect(),
                workers,
                || (),
                |(), chunk| Sha256::digest(chunk).into(),
            );
            return Sha256::new()
                .chain_update(b"library-chunks-v1")
                .chain_update(self.key)
                .chain_update((payload.len() as u64).to_le_bytes())
                .chain_update(counts)
                .chain_update(hashes.as_flattened())
                .finalize()
                .into();
        }
        Sha256::new()
            .chain_update(self.key)
            .chain_update(counts)
            .chain_update(payload)
            .finalize()
            .into()
    }

    /// Publish a successfully bound library and one dropped count per source.
    pub fn store(&self, library: &Library, dropped: &[usize]) -> io::Result<()> {
        self.store_with(library, dropped, resident::shared())
    }

    fn store_with(
        &self,
        library: &Library,
        dropped: &[usize],
        resident: Option<&Resident>,
    ) -> io::Result<()> {
        let timer = Timer::start();
        let payload = library.encode_cache();
        timer.finish("library_encode");
        let payload = payload.ok_or(io::ErrorKind::InvalidData)?;
        let timer = Timer::start();
        let published = self.publish(&payload, dropped);
        timer.finish("library_write");
        let content = published?;
        // Leave the library itself to the caller, who can still consume it.
        if let (Some(resident), Some(id)) = (resident, self.identity(content)) {
            resident.published(id);
        }
        Ok(())
    }

    fn publish(&self, payload: &[u8], dropped: &[usize]) -> io::Result<Hash> {
        let _guard = lock(&self.dir)?;
        self.publish_locked(payload, dropped)
    }

    fn publish_locked(&self, payload: &[u8], dropped: &[usize]) -> io::Result<Hash> {
        if dropped.len() != self.count {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if payload.len() > MAX_PAYLOAD || dropped.len() > (MAX_PAYLOAD - payload.len()) / 8 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let counts: Vec<u8> = dropped
            .iter()
            .flat_map(|&n| (n as u64).to_le_bytes())
            .collect();
        // Publishing has no worker limit from the caller, so use one thread.
        let checksum = self.checksum(&counts, payload, 1);
        let format = self.format;
        let dir = &self.dir;
        let cleanup = || unlinkat(dir, format.temp, AtFlags::empty());
        snapshot(format, dir, &self.name)?;
        if snapshot(format, dir, format.temp)?.is_some() {
            cleanup()?;
        }
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let mut file = File::from(openat(dir, format.temp, flags, Mode::from_raw_mode(0o600))?);
        let result = (|| {
            file.write_all(format.magic)?;
            file.write_all(set_id(format, &self.name).unwrap().as_bytes())?;
            file.write_all(&self.key)?;
            file.write_all(&checksum)?;
            file.write_all(&counts)?;
            file.write_all(payload)?;
            let mut older = entries(format, dir)?;
            older.retain(|entry| entry.name != self.name);
            older.sort_by_key(|e| e.modified);
            for entry in older
                .iter()
                .take(older.len().saturating_sub(MAX_ENTRIES - 1))
            {
                unlinkat(dir, entry.name.as_str(), AtFlags::empty())?;
            }
            renameat(dir, format.temp, dir, self.name.as_str())?;
            Ok(checksum)
        })();
        if result.is_err() {
            let _ = cleanup();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::prepare_buffers;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn source(path: &str) -> Source {
        Source {
            path: path.into(),
            role: SourceRole::Library,
            entry: "sysml",
        }
    }

    #[test]
    fn identity_observes_build_grammar_order_and_field_boundaries() {
        let sources = [source("a.sysml"), source("b.sysml")];
        let bytes = digests(&[b"a".to_vec(), b"bc".to_vec()], 1);
        let (name, key, _) = fingerprint(LIBRARY, "build", &sources, &bytes).unwrap();
        let other = fingerprint(LIBRARY, "other", &sources, &bytes).unwrap();
        assert_eq!(name, other.0);
        assert_ne!(key, other.1);
        for texts in [["ab", "c"], ["bc", "a"]] {
            let texts = digests(&texts.map(|t| t.as_bytes().to_vec()), 1);
            let moved = fingerprint(LIBRARY, "build", &sources, &texts).unwrap();
            assert_eq!(name, moved.0);
            assert_ne!(key, moved.1);
        }
        let mut changed = sources.clone();
        changed[0].entry = "kerml";
        assert_ne!(
            name,
            fingerprint(LIBRARY, "build", &changed, &bytes).unwrap().0
        );
        changed[0] = source("./a.sysml");
        assert_ne!(
            name,
            fingerprint(LIBRARY, "build", &changed, &bytes).unwrap().0
        );
        let mut reversed = sources.clone();
        reversed.reverse();
        assert_ne!(
            name,
            fingerprint(LIBRARY, "build", &reversed, &bytes).unwrap().0
        );
        assert!(fingerprint(LIBRARY, "build", &sources, &bytes[..1]).is_none());
    }

    #[test]
    fn digests_keep_the_input_order_for_any_worker_count() {
        let bytes: Vec<Vec<u8>> = (0..20).map(|i| vec![i; 5000 * (20 - i as usize)]).collect();
        let expected: Vec<TextDigest> = bytes
            .iter()
            .map(|text| (text.len() as u64, Sha256::digest(text).into()))
            .collect();
        for workers in [0, 1, 2, 8] {
            assert_eq!(digests(&bytes, workers), expected);
        }
        assert!(digests(&[], 2).is_empty());
    }

    struct Workspace(PathBuf);
    impl Workspace {
        fn new(tag: &str) -> Self {
            let path = env::temp_dir().join(format!("sysml-cache-{tag}-{}", std::process::id()));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn store(&self, name: &str, text: &str) -> Cache {
            let cache = Cache::at(&self.0, &[source(name)], &[text.as_bytes().to_vec()]).unwrap();
            let records =
                prepare_buffers(&[(name, text.as_bytes())], SourceRole::Library, 1).unwrap();
            let library = Library::bind_prepared(records, 1).unwrap();
            assert!(cache.store(&library, &[]).is_err());
            cache.store(&library, &[17]).unwrap();
            cache
        }
        fn inspect(&self, clear: bool) -> Status {
            inspect(Some(self.0.clone()), clear).unwrap()
        }
    }
    impl Drop for Workspace {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn dropping_a_lock_releases_it_despite_a_duplicate_descriptor() {
        let workspace = Workspace::new("lock");
        let dir = directory(&workspace.0).unwrap();
        let guard = lock(&dir).unwrap();
        // Shares the open file description like a forked child does.
        let inherited = guard.0.try_clone().unwrap();
        let blocked =
            || matches!(lock(&dir), Err(error) if error.kind() == io::ErrorKind::WouldBlock);
        assert!(blocked());
        drop(guard);
        let next = lock(&dir).unwrap();
        // Closing the old duplicate must not release the new lock.
        drop(inherited);
        assert!(blocked());
        drop(next);
        assert!(lock(&dir).is_ok());
    }

    #[test]
    fn multiple_sets_replace_by_path_and_evict_oldest() {
        let dir = Workspace::new("sets");
        let a = dir.store("a.sysml", "package A;");
        let b = dir.store("b.sysml", "package B;");
        assert_eq!(a.load(2).unwrap().1, [17]);
        let updated = dir.store("a.sysml", "package C;");
        assert!(a.load(1).is_none());
        assert!(updated.load(1).is_some());
        assert!(b.load(1).is_some());
        assert_eq!(dir.inspect(false).entries, 2);
        File::open(dir.0.join(&b.name))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        for index in 0..MAX_ENTRIES - 1 {
            dir.store(&format!("{index}.sysml"), "package D;");
        }
        assert!(b.load(1).is_none());
        assert_eq!(dir.inspect(false).entries, MAX_ENTRIES);
        assert_eq!(dir.inspect(true).entries, MAX_ENTRIES);
        assert_eq!(dir.inspect(false).entries, 0);
    }

    #[test]
    fn clearing_keeps_libraries_while_a_marker_is_written() {
        let dir = Workspace::new("clear-conflict");
        dir.store("a.sysml", "package A;");
        let checks = dir.0.join("checks");
        DirBuilder::new().mode(0o700).create(&checks).unwrap();
        let writer = lock(&directory(&checks).unwrap()).unwrap();
        let error = clear_at(Some(dir.0.clone())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(dir.inspect(false).entries, 1);
        drop(writer);
        assert_eq!(clear_at(Some(dir.0.clone())).unwrap(), 1);
        assert_eq!(dir.inspect(false).entries, 0);
    }

    // Handles are only valid for libraries that share their elements.
    fn same(a: &Library, b: &Library) -> bool {
        let model = a.load_prepared(Vec::new()).unwrap();
        b.stored_identity(model.element_at(0).unwrap()).is_ok()
    }

    #[test]
    fn repeated_loads_share_a_library_only_for_the_same_verified_snapshot() {
        let dir = Workspace::new("resident");
        let cache = dir.store("a.sysml", "package A;");
        let file = dir.0.join(&cache.name);
        // Other tests use the entry of the process.
        let resident = Resident::new();
        let load = |cache: &Cache, workers| {
            let (library, dropped) = cache.load_with(workers, Some(&resident))?;
            assert_eq!(dropped, [17]);
            Some(library)
        };
        let first = load(&cache, 1).unwrap();
        let kept = load(&cache, 1).unwrap();
        assert!(!same(&first, &kept));
        assert!(same(&kept, &load(&cache, 1).unwrap()));

        // Another worker count, no resident entry or another location.
        let other = load(&cache, 2).unwrap();
        assert!(!same(&kept, &other));
        assert!(same(&other, &load(&cache, 2).unwrap()));
        assert!(!same(&other, &cache.load_with(2, None).unwrap().0));
        let elsewhere = Workspace::new("resident-elsewhere");
        let copy = elsewhere.store("a.sysml", "package A;");
        assert!(copy.key == cache.key);
        assert!(!same(&other, &load(&copy, 2).unwrap()));

        // A publication is the first use of a library.
        cache.store_with(&first, &[17], Some(&resident)).unwrap();
        let kept = load(&cache, 1).unwrap();
        assert!(!same(&first, &kept));
        assert!(same(&kept, &load(&cache, 1).unwrap()));

        // Damaged and removed snapshots miss and release the library.
        let intact = fs::read(&file).unwrap();
        let mut damaged = intact.clone();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&file, &damaged).unwrap();
        assert!(load(&cache, 1).is_none());
        fs::write(&file, &intact).unwrap();
        assert!(!same(&kept, &load(&cache, 1).unwrap()));
        let kept = load(&cache, 1).unwrap();
        assert!(same(&kept, &load(&cache, 1).unwrap()));
        assert_eq!(dir.inspect(true).entries, 1);
        assert!(load(&cache, 1).is_none());
        cache.store_with(&first, &[17], Some(&resident)).unwrap();
        resident.clear();
        assert!(!same(&kept, &load(&cache, 1).unwrap()));
    }

    #[test]
    fn models_of_a_resident_library_do_not_share_their_own_elements() {
        let dir = Workspace::new("resident-models");
        let cache = dir.store("a.sysml", "package A { part def Wheel; }");
        let resident = Resident::new();
        let bind = |text: &str| {
            let records = prepare_buffers(&[("m.sysml", text)], SourceRole::Model, 1).unwrap();
            let (library, _) = cache.load_with(1, Some(&resident)).unwrap();
            library.into_model(records, 1).unwrap()
        };
        let text = "package M { part x : A::Wheel; }";
        let decoded = bind(text);
        let mut kept = bind(text);
        let x = kept.require("M::x").unwrap();
        kept.rename(x, "y").unwrap();
        let hit = bind(text);
        assert_eq!(hit.encode_cache(), decoded.encode_cache());
        let wheel = kept.require("A::Wheel").unwrap();
        assert_eq!(hit.require("A::Wheel").unwrap(), wheel);
        assert!(hit.kind(x).is_err());
        assert!(kept.kind(hit.require("M::x").unwrap()).is_err());
        assert!(hit.require("M::y").is_err());
    }

    fn plain_checksum(cache: &Cache, data: &[u8]) -> Hash {
        Sha256::new()
            .chain_update(cache.key)
            .chain_update(data)
            .finalize()
            .into()
    }

    #[test]
    fn only_large_library_payloads_are_hashed_in_chunks() {
        let dir = Workspace::new("chunks");
        let mut cache = Cache::at(&dir.0, &[source("a.sysml")], &[vec![1]]).unwrap();
        let payload: Vec<u8> = (0..2 * CHECKSUM_CHUNK + 3)
            .map(|i| (i % 251) as u8)
            .collect();
        let small = &payload[..CHECKSUM_CHUNK];
        assert_eq!(cache.checksum(&[], small, 2), plain_checksum(&cache, small));

        let expected = cache.checksum(&[7], &payload, 1);
        for workers in [0, 2, 8] {
            assert_eq!(cache.checksum(&[7], &payload, workers), expected);
        }
        assert_ne!(cache.checksum(&[8], &payload, 2), expected);
        let mut swapped = payload.clone();
        let (first, rest) = swapped.split_at_mut(CHECKSUM_CHUNK);
        first.swap_with_slice(&mut rest[..CHECKSUM_CHUNK]);
        assert_ne!(cache.checksum(&[7], &swapped, 2), expected);

        cache.format.magic = b"SYSMLMD1";
        assert_eq!(
            cache.checksum(&[], &payload, 2),
            plain_checksum(&cache, &payload)
        );
    }

    #[test]
    fn large_library_snapshots_reject_damage_in_any_chunk_and_old_checksums() {
        const CHECKSUM: usize = 8 + 64 + 32;
        const DATA: usize = CHECKSUM + 32;
        let dir = Workspace::new("large");
        let cache = Cache::at(&dir.0, &[source("a.sysml")], &[vec![1]]).unwrap();
        let file = dir.0.join(&cache.name);
        let payload = vec![5; 2 * CHECKSUM_CHUNK + 3];
        let checksum = cache.publish(&payload, &[17]).unwrap();
        let intact = fs::read(&file).unwrap();
        for workers in [1, 3] {
            let (data, content) = cache.read_verified(None, workers).unwrap();
            assert!(data == intact[DATA..]);
            assert_eq!(content, checksum);
        }

        // The counts, then each of the three chunks.
        let start = DATA + 8;
        for at in [
            DATA,
            start,
            start + CHECKSUM_CHUNK,
            start + 2 * CHECKSUM_CHUNK + 2,
        ] {
            let mut damaged = intact.clone();
            damaged[at] ^= 1;
            fs::write(&file, damaged).unwrap();
            assert!(cache.read_verified(None, 3).is_none(), "byte {at}");
        }
        fs::write(&file, &intact[..intact.len() - 1]).unwrap();
        assert!(cache.read_verified(None, 3).is_none());

        let mut old = intact.clone();
        old[CHECKSUM..DATA].copy_from_slice(&plain_checksum(&cache, &intact[DATA..]));
        fs::write(&file, old).unwrap();
        assert!(cache.read_verified(None, 3).is_none());
        // A rejected snapshot can be replaced.
        cache.publish(&payload, &[17]).unwrap();
        assert!(cache.read_verified(None, 3).is_some());
    }

    #[test]
    fn integrity_and_clearing_reject_unsafe_or_unrecognized_files() {
        let dir = Workspace::new("trust");
        let cache = dir.store("a.sysml", "package A;");
        let file = dir.0.join(&cache.name);
        let mut bytes = fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&file, &bytes).unwrap();
        assert!(cache.load(1).is_none());
        assert_eq!(dir.inspect(false).bytes, bytes.len() as u64);
        dir.store("a.sysml", "package A;");
        assert!(cache.load(1).is_some());
        let link = dir.0.join("extra");
        fs::hard_link(&file, &link).unwrap();
        assert!(cache.load(1).is_none());
        assert_eq!(dir.inspect(true).entries, 0);
        fs::remove_file(&file).unwrap();
        symlink(&link, &file).unwrap();
        assert!(cache.load(1).is_none());
        assert_eq!(dir.inspect(true).entries, 0);
        assert!(file.is_symlink());
        fs::rename(&link, &file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(cache.load(1).is_none());
        assert_eq!(dir.inspect(true).entries, 0);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&file, b"unrelated private data").unwrap();
        assert_eq!(dir.inspect(true).entries, 0);
        assert_eq!(fs::read(&file).unwrap(), b"unrelated private data");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(directory(&dir.0).is_err());
    }
}
