//! Remember that one exact input was checked without any finding. A marker has
//! no other content, and lives only in the user's private cache, never in a
//! project. It depends on no bound snapshot and none depends on it.
//!
//! The file repeats the complete key, so any damage is a mismatch. An
//! interrupted write can leave a truncated file, which is still ours to replace.
use super::*;
use rustix::fs::mkdirat;
use std::fs::Metadata;

const MARKER: Format = Format {
    magic: b"SYSMLCK1",
    prefix: "sysml-check-",
    suffix: ".ok",
    temp: ".sysml-check.tmp",
};
const FOLDER: &str = "checks";
const MAX_MARKERS: usize = 64;
const SIZE: u64 = 8 + 64 + 32;

/// The identity of one check of models with libraries.
pub struct CleanCheck {
    root: PathBuf,
    name: String,
    key: Hash,
}

// A separate folder, so that its writer lock never blocks a library snapshot.
fn folder(root: &Path, create: bool) -> io::Result<File> {
    if create {
        DirBuilder::new().recursive(true).mode(0o700).create(root)?;
    }
    let root = directory(root)?;
    if create {
        match mkdirat(&root, FOLDER, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => (),
            Err(e) => return Err(e.into()),
        }
    }
    let dir = File::from(openat(&root, FOLDER, DIR_FLAGS, Mode::empty())?);
    private(&dir).ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(dir)
}

// Whether a file is ours to replace or remove. Unlike a snapshot, it can end
// within the header, but what is there must agree. That includes empty files.
fn owned(dir: &File, name: &str) -> io::Result<Option<Metadata>> {
    let Some((file, meta)) = private_file(dir, name)? else {
        return Ok(None);
    };
    let mut header = MARKER.magic.to_vec();
    if name != MARKER.temp {
        let id = set_id(MARKER, name).ok_or(io::ErrorKind::InvalidInput)?;
        header.extend(id.as_bytes());
    }
    let mut start = Vec::new();
    file.take(header.len() as u64).read_to_end(&mut start)?;
    if !header.starts_with(&start) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(meta))
}

fn markers(dir: &File) -> io::Result<Vec<Entry>> {
    entries_with(MARKER, dir, |name| owned(dir, name))
}

/// Remove all recognized markers and any interrupted write of one. A missing
/// or unsafe folder has none, since no check would use it either.
pub(super) fn clear(root: &Path) -> io::Result<()> {
    let Ok(dir) = folder(root, false) else {
        return Ok(());
    };
    let _guard = lock(&dir)?;
    for entry in markers(&dir)? {
        unlinkat(&dir, entry.name.as_str(), AtFlags::empty())?;
    }
    if matches!(owned(&dir, MARKER.temp), Ok(Some(_))) {
        unlinkat(&dir, MARKER.temp, AtFlags::empty())?;
    }
    Ok(())
}

impl CleanCheck {
    /// Use the exact same source bytes for this key and for the check. The
    /// options are those of the caller that can influence its findings.
    pub fn new(sources: &[Source], bytes: &[Vec<u8>], options: &[u8]) -> Option<Self> {
        let build = env!("SYSML_CHECK_CACHE_ID");
        Self::at(location()?, build, sources, bytes, options)
    }

    fn at(
        root: PathBuf,
        build: &str,
        sources: &[Source],
        bytes: &[Vec<u8>],
        options: &[u8],
    ) -> Option<Self> {
        if sources.first()?.role != SourceRole::Library || sources.last()?.role != SourceRole::Model
        {
            return None;
        }
        let (name, key, _) = fingerprint(MARKER, build, sources, &digests(bytes, 1))?;
        let key = Sha256::new()
            .chain_update(key)
            .chain_update(options)
            .finalize()
            .into();
        Some(Self { root, name, key })
    }

    /// Whether this exact check is known to have no findings. Unsafe, damaged
    /// and unreadable storage counts as unknown.
    pub fn found(&self) -> bool {
        self.read().is_some_and(|key| key == self.key)
    }

    fn read(&self) -> Option<Hash> {
        let dir = folder(&self.root, false).ok()?;
        let (mut file, meta) = snapshot(MARKER, &dir, &self.name).ok()??;
        if meta.len() != SIZE {
            return None;
        }
        let mut key = [0; 32];
        file.read_exact(&mut key).ok()?;
        Some(key)
    }

    /// Call this only after a complete check without findings of any severity.
    pub fn store(&self) -> io::Result<()> {
        let dir = folder(&self.root, true)?;
        let _guard = lock(&dir)?;
        let cleanup = || unlinkat(&dir, MARKER.temp, AtFlags::empty());
        // Fails for a file that is not ours to replace.
        owned(&dir, &self.name)?;
        if owned(&dir, MARKER.temp)?.is_some() {
            cleanup()?;
        }
        let id = set_id(MARKER, &self.name).ok_or(io::ErrorKind::InvalidInput)?;
        let data = [MARKER.magic.as_slice(), id.as_bytes(), &self.key].concat();
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let mode = Mode::from_raw_mode(0o600);
        let mut file = File::from(openat(&dir, MARKER.temp, flags, mode)?);
        let result: io::Result<()> = (|| {
            file.write_all(&data)?;
            // The modification time only selects what to evict.
            let mut older = markers(&dir)?;
            older.retain(|entry| entry.name != self.name);
            older.sort_by_key(|entry| entry.modified);
            let excess = older.len().saturating_sub(MAX_MARKERS - 1);
            for entry in &older[..excess] {
                unlinkat(&dir, entry.name.as_str(), AtFlags::empty())?;
            }
            renameat(&dir, MARKER.temp, &dir, self.name.as_str())?;
            Ok(())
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
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Workspace(PathBuf);
    impl Workspace {
        fn new(tag: &str) -> Self {
            let path = env::temp_dir().join(format!("sysml-clean-{tag}-{}", std::process::id()));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn check(&self, build: &str, sources: &[Source], texts: &[&str], flags: &[u8]) -> bool {
            self.open(build, sources, texts, flags).found()
        }

        fn open(
            &self,
            build: &str,
            sources: &[Source],
            texts: &[&str],
            flags: &[u8],
        ) -> CleanCheck {
            let bytes: Vec<_> = texts.iter().map(|text| text.as_bytes().to_vec()).collect();
            CleanCheck::at(self.0.join("user"), build, sources, &bytes, flags).unwrap()
        }
    }
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn source(path: &str, role: SourceRole) -> Source {
        Source {
            path: path.into(),
            role,
            entry: "sysml",
        }
    }

    fn sources() -> [Source; 3] {
        [
            source("lib.sysml", SourceRole::Library),
            source("a.sysml", SourceRole::Model),
            source("b.sysml", SourceRole::Model),
        ]
    }

    #[test]
    fn only_the_identical_check_is_known() {
        let dir = Workspace::new("identity");
        let files = sources();
        let texts = ["l", "a", "bc"];
        let clean = dir.open("build", &files, &texts, &[0, 0]);
        assert!(!clean.found());
        assert!(!dir.0.join("user").exists());
        clean.store().unwrap();
        assert!(dir.check("build", &files, &texts, &[0, 0]));

        assert!(!dir.check("other", &files, &texts, &[0, 0]));
        assert!(!dir.check("build", &files, &texts, &[0, 1]));
        for changed in [["L", "a", "bc"], ["l", "a", "bd"], ["l", "ab", "c"]] {
            assert!(!dir.check("build", &files, &changed, &[0, 0]));
        }
        assert!(!dir.check("build", &files[..2], &texts[..2], &[0, 0]));
        let mut other = files.clone();
        other.swap(1, 2);
        assert!(!dir.check("build", &other, &["l", "bc", "a"], &[0, 0]));
        other = files.clone();
        other[1].role = SourceRole::Library;
        assert!(!dir.check("build", &other, &texts, &[0, 0]));
        other = files.clone();
        other[1].entry = "kerml";
        assert!(!dir.check("build", &other, &texts, &[0, 0]));
        other[1] = source("./a.sysml", SourceRole::Model);
        assert!(!dir.check("build", &other, &texts, &[0, 0]));
        assert!(clean.found());

        // Neither role alone is eligible.
        let bytes = [vec![], vec![]];
        for part in [&files[..1], &files[1..]] {
            let bytes = &bytes[..part.len()];
            assert!(CleanCheck::at(dir.0.clone(), "build", part, bytes, &[]).is_none());
        }
    }

    #[test]
    fn damaged_or_unsafe_markers_are_unknown() {
        let dir = Workspace::new("damage");
        let clean = dir.open("build", &sources(), &["l", "a", "b"], &[]);
        clean.store().unwrap();
        let root = dir.0.join("user");
        let folder = root.join(FOLDER);
        let file = folder.join(&clean.name);
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));
        let intact = fs::read(&file).unwrap();
        assert_eq!(intact.len() as u64, SIZE);
        for i in 0..intact.len() {
            let mut damaged = intact.clone();
            damaged[i] ^= 1;
            fs::write(&file, damaged).unwrap();
            assert!(!clean.found(), "byte {i}");
        }
        let longer = [intact.as_slice(), b"x"].concat();
        for data in [&b""[..], &intact[..intact.len() - 1], longer.as_slice()] {
            fs::write(&file, data).unwrap();
            assert!(!clean.found());
        }
        fs::write(&file, b"unrelated private data").unwrap();
        assert!(clean.store().is_err());
        assert_eq!(fs::read(&file).unwrap(), b"unrelated private data");

        fs::write(&file, &intact).unwrap();
        assert!(clean.found());
        for path in [&file, &folder, &root] {
            let private = fs::metadata(path).unwrap().permissions();
            fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
            assert!(!clean.found());
            fs::set_permissions(path, private).unwrap();
            assert!(clean.found());
        }
        let other = dir.0.join("other");
        fs::hard_link(&file, &other).unwrap();
        assert!(!clean.found());
        fs::remove_file(&file).unwrap();
        symlink(&other, &file).unwrap();
        assert!(!clean.found());
        fs::rename(&other, &file).unwrap();
        assert!(clean.found());
        fs::rename(&folder, &other).unwrap();
        symlink(&other, &folder).unwrap();
        assert!(!clean.found());
        assert!(clean.store().is_err());
    }

    #[test]
    fn interrupted_writes_are_replaced_but_unrecognized_files_are_not() {
        let dir = Workspace::new("interrupted");
        let clean = dir.open("build", &sources(), &["l", "a", "b"], &[]);
        clean.store().unwrap();
        let checks = dir.0.join("user").join(FOLDER);
        let file = checks.join(&clean.name);
        let temp = checks.join(MARKER.temp);
        let intact = fs::read(&file).unwrap();
        for len in 0..intact.len() {
            // The copy keeps the private mode.
            fs::copy(&file, &temp).unwrap();
            fs::write(&temp, &intact[..len]).unwrap();
            fs::write(&file, &intact[..len]).unwrap();
            assert!(!clean.found(), "{len} bytes");
            clean.store().unwrap();
            assert!(clean.found(), "{len} bytes");
            assert!(!temp.exists());
        }

        // Short, but not the start of a marker.
        for path in [&file, &temp] {
            if path == &temp {
                fs::copy(&file, &temp).unwrap();
            }
            for data in [&b"keep"[..], b"SYSMLCKx"] {
                fs::write(path, data).unwrap();
                assert!(clean.store().is_err());
                assert_eq!(fs::read(path).unwrap(), data);
            }
            fs::write(path, &intact).unwrap();
        }
        fs::remove_file(&temp).unwrap();

        // Truncated, but shared with others.
        fs::write(&file, &intact[..20]).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
        assert!(clean.store().is_err());
        fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
        let link = dir.0.join("link");
        fs::hard_link(&file, &link).unwrap();
        assert!(clean.store().is_err());
        assert_eq!(fs::read(&file).unwrap(), &intact[..20]);
        fs::remove_file(&link).unwrap();
        clean.store().unwrap();
        assert!(clean.found());
    }

    #[test]
    fn clearing_removes_only_recognized_markers() {
        let dir = Workspace::new("clear");
        let root = dir.0.join("user");
        clear(&root).unwrap();
        assert!(!root.exists());

        let mut files = sources();
        let clean = dir.open("build", &files, &["l", "a", "b"], &[]);
        clean.store().unwrap();
        files[1].path = "other.sysml".into();
        let short = dir.open("build", &files, &["l", "a", "b"], &[]);
        short.store().unwrap();
        let checks = root.join(FOLDER);
        fs::write(checks.join(&short.name), b"SYSML").unwrap();
        fs::copy(checks.join(&clean.name), checks.join(MARKER.temp)).unwrap();

        // Neither a plausible name nor intact content is enough.
        let name = |digit: &str| format!("{}{}{}", MARKER.prefix, digit.repeat(64), MARKER.suffix);
        let unrelated = checks.join(name("0"));
        fs::copy(checks.join(&clean.name), &unrelated).unwrap();
        let notes = checks.join("notes.txt");
        fs::write(&notes, b"keep").unwrap();
        let link = checks.join(name("1"));
        symlink(&notes, &link).unwrap();

        clear(&root).unwrap();
        assert!(!clean.found());
        let mut left: Vec<_> = fs::read_dir(&checks)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        left.sort();
        let mut kept = [unrelated, notes, link];
        kept.sort();
        assert_eq!(left, kept);

        clean.store().unwrap();
        assert!(clean.found());
        fs::set_permissions(&checks, Permissions::from_mode(0o755)).unwrap();
        clear(&root).unwrap();
        assert!(checks.join(&clean.name).exists());
    }

    #[test]
    fn markers_are_bounded_and_separate_from_library_snapshots() {
        let dir = Workspace::new("bound");
        let mut last = None;
        for i in 0..MAX_MARKERS + 2 {
            let mut files = sources();
            files[1].path = format!("{i}.sysml").into();
            let clean = dir.open("build", &files, &["l", "a", "b"], &[]);
            clean.store().unwrap();
            assert!(clean.found());
            last = Some(clean);
        }
        let root = dir.0.join("user");
        let folder = folder(&root, false).unwrap();
        assert_eq!(entries(MARKER, &folder).unwrap().len(), MAX_MARKERS);
        assert_eq!(inspect(Some(root.clone()), false).unwrap().entries, 0);
        assert_eq!(inspect(Some(root), true).unwrap().entries, 0);
        assert!(last.unwrap().found());
    }
}
