//! Local source discovery and ordered, independent whole-file parses.
use crate::builder::{build_tree, Build};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use sysml_syntax::{parse_full, SyntaxTree, MAX_SOURCE_BYTES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceRole {
    Library,
    Model,
}

/// Preserve the spelling the caller supplied, even for repeated paths.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub role: SourceRole,
    pub entry: &'static str,
}

#[derive(Debug)]
pub enum SourceError {
    Unreadable(io::Error),
    Rejected(sysml_syntax::Error),
}

#[derive(Debug)]
pub struct SourceRecord<T> {
    pub source: Source,
    pub outcome: Result<T, SourceError>,
}

fn entry(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "sysml" => Some("sysml"),
        "kerml" => Some("kerml"),
        _ => None,
    }
}

impl Source {
    fn new(path: PathBuf, role: SourceRole) -> io::Result<Self> {
        let entry = entry(&path).ok_or_else(|| {
            let missing = match path.try_exists() {
                Ok(true) => "",
                Ok(false) => "does not exist and ",
                // Perhaps a directory, below one that cannot be entered.
                Err(error) => {
                    let reason = format!("{}: {error}", path.display());
                    return io::Error::new(error.kind(), reason);
                }
            };
            let suffix = path.extension();
            let path = path.display();
            let mut reason = format!("{path} {missing}is not a .sysml or .kerml file");
            if missing.is_empty() && suffix.is_some_and(|s| s.eq_ignore_ascii_case("kpar")) {
                reason += ". 'python -m sysml_rs unpack' writes the files of a project, \
                           and exchange.read_project loads them";
            }
            io::Error::new(io::ErrorKind::InvalidInput, reason)
        })?;
        Ok(Self { path, role, entry })
    }
}

/// Expand each directory in place using [discover_library]. Keep explicit
/// files in caller order, including repeated paths and overlaps with trees.
/// File suffixes and readability are checked at load time.
pub fn discover_paths(paths: &[impl AsRef<Path>]) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let path = path.as_ref();
        if path.is_dir() {
            let entries = discover_library(path)
                .map_err(|e| io::Error::new(e.kind(), format!("{path:?}: {e}")))?;
            files.extend(entries);
        } else {
            files.push(path.to_owned());
        }
    }
    Ok(files)
}

/// Enumerate a local library in path-component order. A symlink to a
/// regular file is an input. Skip directory symlinks and nested .sysml-cache
/// directories. An explicitly supplied root is always examined.
/// An error names a directory below the root, but leaves the root to the caller.
pub fn discover_library(root: &Path) -> io::Result<Vec<PathBuf>> {
    search(root, |folder, error| {
        let reason = format!("{}: {error}", folder.display());
        Err(io::Error::new(error.kind(), reason))
    })
}

/// Files, and the folders that cannot be read with the reason.
pub type Readable = (Vec<PathBuf>, Vec<(PathBuf, io::Error)>);

/// Like [discover_library], but a folder below the root that cannot be read is
/// set apart. It is an error if no file is found because of it.
pub fn discover_readable(root: &Path) -> io::Result<Readable> {
    let mut closed = Vec::new();
    let found = search(root, |folder, error| {
        closed.push((folder.to_owned(), error));
        Ok(())
    });
    match (found, closed.is_empty()) {
        (Ok(files), _) => {
            closed.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
            Ok((files, closed))
        }
        (Err(error), true) => Err(error),
        (Err(_), false) => discover_library(root).map(|files| (files, Vec::new())),
    }
}

fn search(
    root: &Path,
    mut refuse: impl FnMut(&Path, io::Error) -> io::Result<()>,
) -> io::Result<Vec<PathBuf>> {
    let mut pending = vec![root.to_owned()];
    let mut paths = Vec::new();
    while let Some(dir) = pending.pop() {
        let items = match fs::read_dir(&dir) {
            Ok(items) => items,
            Err(error) if dir == root => return Err(error),
            Err(error) => {
                refuse(&dir, error)?;
                continue;
            }
        };
        for item in items {
            let found = item.and_then(|item| Ok((item.file_type()?, item)));
            let (kind, item) = match found {
                Ok(found) => found,
                Err(error) => {
                    refuse(&dir, error)?;
                    break;
                }
            };
            let path = item.path();
            if kind.is_dir() {
                if item.file_name() != ".sysml-cache" {
                    pending.push(path);
                }
            } else if entry(&path).is_some() {
                // A link that leads nowhere is no file. Reading the file gives
                // the reason why any other one cannot be examined.
                let linked = || match fs::metadata(&path) {
                    Ok(info) => info.is_file(),
                    Err(error) => error.kind() != io::ErrorKind::NotFound,
                };
                if kind.is_file() || kind.is_symlink() && linked() {
                    paths.push(path);
                }
            }
        }
    }
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no .sysml or .kerml files",
        ));
    }
    paths.sort_unstable();
    Ok(paths)
}

/// Read at most one byte past the grammar limit. The result must be passed
/// through the full parser before use so an oversized input is rejected.
pub fn read_source(path: &Path) -> io::Result<Vec<u8>> {
    let info = fs::metadata(path)?;
    if !info.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected file"));
    }
    // Read one byte past the grammar limit so the parser can reject even
    // a file that grows during the read. Keep byte positions unchanged.
    let bound = MAX_SOURCE_BYTES as u64 + 1;
    let mut bytes = Vec::with_capacity(info.len().min(bound) as usize);
    File::open(path)?.take(bound).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Validate every suffix before any reads. Parse libraries first in the
/// catalog, followed by models. Each group retains caller order.
///
/// The callback can run concurrently in any order. It consumes the borrowed
/// tree while its input is alive and returns an owned per-file result for
/// later assembly. Read and parse failures occupy their own catalog slots.
/// Zero threads selects the available parallelism.
pub fn load_files<T: Send>(
    libraries: &[PathBuf],
    models: &[PathBuf],
    threads: usize,
    build: impl Fn(&Source, &[u8], &SyntaxTree<'_>) -> T + Sync,
) -> io::Result<Vec<SourceRecord<T>>> {
    try_load_files(libraries, models, threads, |source, bytes, tree| {
        Ok(build(source, bytes, tree))
    })
}

/// Construct source records directly from each parse. A successful parse
/// can still have construction issues, which remain attached to its Build.
pub fn build_files(
    libraries: &[PathBuf],
    models: &[PathBuf],
    threads: usize,
) -> io::Result<Vec<SourceRecord<Build>>> {
    try_load_files(libraries, models, threads, |source, bytes, tree| {
        build_tree(source.entry, bytes, tree)
    })
}

/// A finalized source, and whether a library has a place for each record.
/// Keep the construction record immutable until it is mounted.
pub struct PreparedSource {
    pub(crate) record: SourceRecord<Build>,
    pub(crate) checked: crate::Result<()>,
    pub(crate) failure: Option<Box<sysml_syntax::ParseFailure>>,
}

impl PreparedSource {
    /// Build a borrowed source without consulting the filesystem. The label
    /// provides the language suffix and is retained for diagnostics.
    pub fn parse(path: impl Into<PathBuf>, role: SourceRole, bytes: &[u8]) -> io::Result<Self> {
        let source = Source::new(path.into(), role)?;
        Ok(Self::build(source, bytes))
    }

    fn build(source: Source, bytes: &[u8]) -> Self {
        let outcome = crate::builder::build(source.entry, bytes).map_err(SourceError::Rejected);
        let mut prepared = Self::from(SourceRecord { source, outcome });
        // Collect recovery details only for rejected sources, using the
        // exact bytes the strict recognizer saw, before releasing the file.
        if let Err(SourceError::Rejected(sysml_syntax::Error(
            "syntax" | "encoding" | "unsupported token",
            _,
        ))) = prepared.record.outcome
        {
            let entry = prepared.record.source.entry;
            prepared.failure = sysml_syntax::parse_detailed(entry, bytes)
                .err()
                .map(Box::new);
        }
        prepared
    }

    /// Bounded diagnostics for a syntax, lexical or decoding error. The
    /// record retains the first strict error, including for resource limits.
    pub fn parse_failure(&self) -> Option<&sysml_syntax::ParseFailure> {
        self.failure.as_deref()
    }

    pub fn record(&self) -> &SourceRecord<Build> {
        &self.record
    }
}

impl From<SourceRecord<Build>> for PreparedSource {
    fn from(mut record: SourceRecord<Build>) -> Self {
        let checked = match &mut record.outcome {
            Ok(build) => {
                build.finish();
                if !build.is_finished() || !build.issues.is_empty() {
                    Err(crate::Error::Unsupported)
                } else if record.source.role == SourceRole::Library {
                    crate::library_ids::check(build, record.source.entry)
                } else {
                    Ok(())
                }
            }
            Err(_) => Ok(()),
        };
        Self {
            record,
            checked,
            failure: None,
        }
    }
}

/// Apply document-local defaults and check library sources on the same
/// workers that parse each file. Diagnostics retain input order.
pub fn prepare_files(
    libraries: &[PathBuf],
    models: &[PathBuf],
    threads: usize,
) -> io::Result<Vec<PreparedSource>> {
    Ok(prepare_sources(catalog(libraries, models)?, threads))
}

/// Read files in the supplied order, using each source's explicit entry
/// (`sysml` or `kerml`) and role. Failures occupy their original slots.
pub fn prepare_sources(sources: Vec<Source>, threads: usize) -> Vec<PreparedSource> {
    collect_files(sources, threads, |source, bytes| match bytes {
        Ok(bytes) => PreparedSource::build(source, &bytes),
        Err(error) => SourceRecord {
            source,
            outcome: Err(SourceError::Unreadable(error)),
        }
        .into(),
    })
}

/// Parse labelled in-memory documents in caller order. Labels select the
/// grammar without reading the filesystem. Repeated labels create distinct
/// documents and rejected inputs retain their original positions.
pub fn prepare_buffers(
    buffers: &[(impl AsRef<Path>, impl AsRef<[u8]>)],
    role: SourceRole,
    threads: usize,
) -> io::Result<Vec<PreparedSource>> {
    let mut sources = Vec::with_capacity(buffers.len());
    for (label, bytes) in buffers {
        let source = Source::new(label.as_ref().to_owned(), role)?;
        sources.push((source, bytes.as_ref()));
    }
    Ok(collect(
        sources,
        threads,
        || (),
        |(), (source, bytes)| PreparedSource::build(source, bytes),
    ))
}

fn try_load_files<T: Send>(
    libraries: &[PathBuf],
    models: &[PathBuf],
    threads: usize,
    build: impl Fn(&Source, &[u8], &SyntaxTree<'_>) -> Result<T, sysml_syntax::Error> + Sync,
) -> io::Result<Vec<SourceRecord<T>>> {
    let sources = catalog(libraries, models)?;
    Ok(collect_files(sources, threads, |source, bytes| {
        let outcome = bytes.map_err(SourceError::Unreadable).and_then(|bytes| {
            let tree = parse_full(source.entry, &bytes).map_err(SourceError::Rejected)?;
            build(&source, &bytes, &tree).map_err(SourceError::Rejected)
        });
        SourceRecord { source, outcome }
    }))
}

/// Check file suffixes and assign roles in load order before reading any inputs.
pub fn catalog(libraries: &[PathBuf], models: &[PathBuf]) -> io::Result<Vec<Source>> {
    let mut sources = Vec::with_capacity(libraries.len() + models.len());
    for (paths, role) in [
        (libraries, SourceRole::Library),
        (models, SourceRole::Model),
    ] {
        for path in paths {
            sources.push(Source::new(path.clone(), role)?);
        }
    }
    Ok(sources)
}

fn collect_files<Output: Send>(
    sources: Vec<Source>,
    threads: usize,
    process: impl Fn(Source, io::Result<Vec<u8>>) -> Output + Sync,
) -> Vec<Output> {
    collect(
        sources,
        threads,
        || (),
        |(), source| {
            let bytes = read_source(&source.path);
            process(source, bytes)
        },
    )
}

/// Zero threads selects the available parallelism.
#[doc(hidden)]
pub fn available(threads: usize) -> usize {
    match threads {
        0 => thread::available_parallelism().map_or(1, usize::from),
        _ => threads,
    }
}

/// Process each input on one of the threads, each of which has a state of its
/// own. The results have the order of the inputs.
#[doc(hidden)]
pub fn collect<Input: Send, State, Output: Send>(
    inputs: Vec<Input>,
    threads: usize,
    state: impl Fn() -> State + Sync,
    process: impl Fn(&mut State, Input) -> Output + Sync,
) -> Vec<Output> {
    let workers = available(threads).min(inputs.len());
    let mut records = Vec::new();
    records.resize_with(inputs.len(), || None);
    let queue = Mutex::new(inputs.into_iter().zip(&mut records));
    let run = || {
        let mut state = state();
        loop {
            // Hand each worker a distinct slot, dropping the lock before I/O.
            let task = queue.lock().unwrap().next();
            let Some((input, slot)) = task else { break };
            *slot = Some(process(&mut state, input));
        }
    };
    thread::scope(|scope| {
        for _ in 1..workers {
            // The caller can finish the queue if no more threads can start.
            if thread::Builder::new().spawn_scoped(scope, run).is_err() {
                break;
            }
        }
        run();
    });
    records.into_iter().map(Option::unwrap).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::time::Duration;

    #[test]
    fn discovery_skips_nested_model_caches() {
        let root = std::env::temp_dir().join(format!("sysml-search-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let cache = root.join("child/.sysml-cache");
        fs::create_dir_all(&cache).unwrap();
        let source = root.join("child/user.sysml");
        let scratch = cache.join("temp.kerml");
        fs::write(&source, "").unwrap();
        fs::write(&scratch, "").unwrap();
        let strict = discover_library(&root);
        let readable = discover_readable(&root);
        let explicit = discover_library(&cache);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(strict.unwrap(), std::slice::from_ref(&source));
        let (files, closed) = readable.unwrap();
        assert_eq!(files, [source]);
        assert!(closed.is_empty());
        assert_eq!(explicit.unwrap(), [scratch]);
    }

    #[test]
    fn results_have_the_order_of_the_inputs() {
        for threads in [1, 2, 8] {
            let process = |done: &mut usize, input: usize| {
                // Later inputs are often ready first, such as 21 before 20.
                thread::sleep(Duration::from_micros([300, 0, 150, 20][input % 4]));
                *done += 1;
                match input {
                    20 | 21 | 50 => Err(input),
                    _ => Ok((input, *done)),
                }
            };
            let results = collect((0..100).collect(), threads, || 0, process);
            let inputs = results.iter().map(|r| r.map_or_else(|i| i, |(i, _)| i));
            assert!(inputs.eq(0..100), "{threads}");
            // Each thread keeps its own state.
            assert!(results.iter().flatten().all(|&(i, done)| done <= i + 1));
            let first: Result<Vec<_>, _> = results.into_iter().collect();
            assert_eq!(first, Err(20), "{threads}");
        }
    }

    #[test]
    fn a_panic_reaches_the_caller() {
        for threads in [1, 2, 8] {
            for bad in [0, 1, 99] {
                let run = || {
                    collect(
                        (0..100).collect(),
                        threads,
                        || (),
                        |(), i| assert_ne!(i, bad),
                    )
                };
                assert!(catch_unwind(AssertUnwindSafe(run)).is_err(), "{threads}");
            }
        }
    }
}
