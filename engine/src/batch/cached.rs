use super::{Batch, Library, LoadError};
use crate::{
    library_cache::{Cache, ModelCache},
    sources::{self, PreparedSource, Source, SourceError, SourceRecord},
};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// Opt-in phase timings, one line per completed phase on standard error.
///
/// `SYSML_TRY_PROFILE=1` enables them, and is read once per process. A name
/// ending in `_inclusive` covers other phases, whose lines come before its own.
/// Never add it to the phases that it covers. Lookups end in `_hit` or `_miss`,
/// ahead of any `_inclusive`. Parallel work counts as wall time of the caller.
#[doc(hidden)]
impl ModelInput {
    /// Run `work` as one phase, whether or not it succeeds.
    pub fn timed<T>(name: &str, work: impl FnOnce() -> T) -> T {
        measure(work, |_| name)
    }

    /// Run a lookup, choosing between the names for a hit and a miss.
    pub fn timed_lookup<T>([hit, miss]: [&str; 2], work: impl FnOnce() -> Option<T>) -> Option<T> {
        measure(work, |found| if found.is_some() { hit } else { miss })
    }
}

fn measure<'a, T>(work: impl FnOnce() -> T, name: impl FnOnce(&T) -> &'a str) -> T {
    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("SYSML_TRY_PROFILE").is_some_and(|v| v == "1"));
    if !*ENABLED {
        return work();
    }
    let start = Instant::now();
    let result = work();
    let line = profile_line(name(&result), start.elapsed());
    // Write whole lines, and never fail a load because of its profile.
    let _ = io::stderr().write_all(line.as_bytes());
    result
}

fn profile_line(name: &str, elapsed: Duration) -> String {
    format!("sysml_profile name={name} us={}\n", elapsed.as_micros())
}

fn load_library(cache: Option<&Cache>, workers: usize) -> Option<(Library, Vec<usize>)> {
    let cache = cache?;
    ModelInput::timed_lookup(
        [
            "library_lookup_hit_inclusive",
            "library_lookup_miss_inclusive",
        ],
        || cache.load(workers),
    )
}

/// On a miss, callers that support partial loads can report each rejected
/// source. Only store a library if all of its sources were admitted.
#[doc(hidden)]
pub enum LibraryInput {
    Cached(Library, Vec<usize>),
    Parsed(Vec<PreparedSource>, Option<Cache>),
}

impl Library {
    /// Bind one library file or directory and ensure a private snapshot exists.
    /// Returns an error if the cache is disabled or cannot be written.
    pub fn prepare(path: impl AsRef<Path>) -> Result<Self, LoadError> {
        Self::prepare_paths(&[path], 0)
    }

    /// Prepare an ordered set of paths together. Zero workers uses available parallelism.
    pub fn prepare_paths(paths: &[impl AsRef<Path>], workers: usize) -> Result<Self, LoadError> {
        Self::prepare_with_counts(paths, workers).map(|(library, _)| library)
    }

    /// Load one library file or directory, reusing a matching snapshot when available.
    /// A cache miss or storage error falls back to the original source bytes.
    pub fn load_cached(path: impl AsRef<Path>) -> Result<Self, LoadError> {
        Self::load_cached_paths(&[path], 0)
    }

    /// Like [Self::load], using a best-effort persistent cache.
    pub fn load_cached_paths(
        paths: &[impl AsRef<Path>],
        workers: usize,
    ) -> Result<Self, LoadError> {
        let files = sources::discover_paths(paths).map_err(LoadError::Input)?;
        Self::cached_files(&files, workers)
            .map_err(LoadError::Input)?
            .bind(workers, false)
            .map(|(library, _)| library)
    }

    /// Prepare a snapshot and return dropped reference counts in document order.
    #[doc(hidden)]
    pub fn prepare_with_counts(
        paths: &[impl AsRef<Path>],
        workers: usize,
    ) -> Result<(Self, Vec<usize>), LoadError> {
        let files = sources::discover_paths(paths).map_err(LoadError::Input)?;
        if files.is_empty() {
            return Err(LoadError::Input(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected at least one library file or directory",
            )));
        }
        Self::cached_files(&files, workers)
            .map_err(LoadError::Input)?
            .bind(workers, true)
    }

    /// Per-document counts for a snapshot. Rejected records have no build.
    #[doc(hidden)]
    pub fn dropped_counts(records: &[PreparedSource]) -> Vec<usize> {
        records
            .iter()
            .map(|record| {
                record
                    .record()
                    .outcome
                    .as_ref()
                    .map_or(0, |build| build.dropped_references)
            })
            .collect()
    }

    /// Look up already discovered library files, parsing the same bytes on a miss.
    #[doc(hidden)]
    pub fn cached_files(files: &[PathBuf], workers: usize) -> io::Result<LibraryInput> {
        let sources = ModelInput::timed("input_catalog", || sources::catalog(files, &[]))?;
        if sources.is_empty() || !Cache::enabled() {
            let records = ModelInput::timed("input_read_parse", || {
                sources::prepare_sources(sources, workers)
            });
            return Ok(LibraryInput::Parsed(records, None));
        }
        let inputs = Inputs::read(sources, workers);
        let cache = inputs.library_cache(files.len(), workers);
        if let Some((library, counts)) = load_library(cache.as_ref(), workers) {
            return Ok(LibraryInput::Cached(library, counts));
        }
        Ok(LibraryInput::Parsed(inputs.parse(0, workers), cache))
    }

    /// Like [Batch::cached_files] over this library, whose files are not read
    /// again. The key has the bytes that it was bound from, even if the files
    /// have since changed. Counts and records only cover the models.
    #[doc(hidden)]
    pub fn cached_model(&self, models: &[PathBuf], workers: usize) -> io::Result<ModelInput> {
        let sources = ModelInput::timed("input_catalog", || sources::catalog(&[], models))?;
        let origin = self.1.as_ref().filter(|_| ModelCache::enabled());
        let Some(origin) = origin.filter(|_| !models.is_empty()) else {
            let records = ModelInput::timed("input_read_parse", || {
                sources::prepare_sources(sources, workers)
            });
            return Ok(ModelInput::parsed(records, 0, None, None, None));
        };
        let inputs = Inputs::read(sources, workers);
        let mut cache = if inputs.errors.is_empty() {
            ModelInput::timed("model_cache_open_inclusive", || {
                ModelCache::over(self, &inputs.sources, &inputs.bytes, workers)
            })
        } else {
            None
        };
        if let Some((batch, mut counts)) =
            find_model(&mut cache, &inputs.sources, &inputs.bytes, workers)
        {
            counts.drain(..origin.dropped().len());
            return Ok(ModelInput::Cached(Box::new(batch), counts));
        }
        let records = match &cache {
            Some(cache) => ModelInput::timed("model_miss_prepare_inclusive", || {
                cache.prepared(&inputs.sources, &inputs.bytes, workers)
            }),
            None => inputs.parse(0, workers),
        };
        Ok(ModelInput::parsed(records, 0, None, None, cache))
    }

    /// Bind the admitted sources of [Self::cached_model]. Only pass its cache
    /// if every source was admitted, with one dropped count for each of them.
    #[doc(hidden)]
    pub fn bind_model(
        &self,
        models: Vec<PreparedSource>,
        workers: usize,
        snapshot: Option<(&ModelCache, &[usize])>,
    ) -> Result<Batch, LoadError> {
        let mut all = self
            .1
            .as_ref()
            .map_or(Vec::new(), |origin| origin.dropped().to_vec());
        let snapshot = snapshot.map(|(cache, counts)| {
            all.extend_from_slice(counts);
            (cache, all.as_slice())
        });
        Batch::bind_snapshot(Some(self.clone()), models, workers, snapshot)
    }
}

/// Look for a snapshot of these exact sources, then for one to patch.
fn find_model(
    cache: &mut Option<ModelCache>,
    files: &[Source],
    bytes: &[Vec<u8>],
    workers: usize,
) -> Option<(Batch, Vec<usize>)> {
    let cache = cache.as_mut()?;
    let exact = ModelInput::timed_lookup(
        ["model_exact_hit_inclusive", "model_exact_miss_inclusive"],
        || cache.load(workers),
    );
    // This path can read an older snapshot and store the patched model. The
    // lines of those phases come between the exact lookup and this one.
    #[cfg(unix)]
    let exact = exact.or_else(|| {
        ModelInput::timed_lookup(
            [
                "model_literal_hit_inclusive",
                "model_literal_miss_inclusive",
            ],
            || cache.load_literal(files, bytes, workers),
        )
    });
    #[cfg(not(unix))]
    let _ = (files, bytes);
    exact
}

/// A snapshot of every explicit source, or inputs for partial admission.
/// Counts follow the full catalog, including the leading library files.
#[doc(hidden)]
pub enum ModelInput {
    Cached(Box<Batch>, Vec<usize>),
    Parsed {
        library: Option<LibraryInput>,
        models: Vec<PreparedSource>,
        cache: Option<Box<ModelCache>>,
    },
}

impl Batch {
    /// Restore a trusted bound model after checking its key and integrity.
    #[doc(hidden)]
    pub fn decode_cache(bytes: &[u8], workers: usize) -> Option<Self> {
        sysml_semantics::batch::Batch::decode_cache(bytes, workers).map(Self)
    }

    /// Check the full input before parsing any text or loading a library snapshot.
    /// On a miss, store only if every source was admitted, before edits or completion.
    #[doc(hidden)]
    pub fn cached_files(
        models: &[PathBuf],
        libraries: &[PathBuf],
        workers: usize,
    ) -> io::Result<ModelInput> {
        let sources = ModelInput::timed("input_catalog", || sources::catalog(libraries, models))?;
        let count = libraries.len();
        if models.is_empty() || !ModelCache::enabled() {
            let records = ModelInput::timed("input_read_parse", || {
                sources::prepare_sources(sources, workers)
            });
            return Ok(ModelInput::parsed(records, count, None, None, None));
        }
        let inputs = Inputs::read(sources, workers);
        if inputs.errors.is_empty() {
            return Ok(Self::cached_sources(
                &inputs.sources,
                &inputs.bytes,
                count,
                workers,
            ));
        }
        // Unreadable sources retain their catalog slots. A readable library
        // prefix can still serve the admitted files of a partial load.
        let library = inputs.library_cache(count, workers);
        let hit = load_library(library.as_ref(), workers);
        let records = inputs.parse(if hit.is_some() { count } else { 0 }, workers);
        Ok(ModelInput::parsed(records, count, library, hit, None))
    }

    /// The CLI retains the original disk bytes for diagnostic excerpts. Use the
    /// same ordered files for the exact snapshot, prepared sources and binding.
    #[doc(hidden)]
    pub fn cached_sources(
        files: &[Source],
        bytes: &[Vec<u8>],
        library_count: usize,
        workers: usize,
    ) -> ModelInput {
        let mut cache = ModelInput::timed("model_cache_open_inclusive", || {
            ModelCache::new_with(files, bytes, workers)
        });
        if let Some((batch, counts)) = find_model(&mut cache, files, bytes, workers) {
            return ModelInput::Cached(Box::new(batch), counts);
        }
        let library = if library_count > 0 {
            cache
                .as_ref()
                .and_then(ModelCache::library_cache)
                .or_else(|| {
                    Cache::new_with(&files[..library_count], &bytes[..library_count], workers)
                })
        } else {
            None
        };
        let hit = load_library(library.as_ref(), workers);
        let start = if hit.is_some() { library_count } else { 0 };
        let files = &files[start..];
        let bytes = &bytes[start..];
        let records = match &cache {
            Some(cache) => ModelInput::timed("model_miss_prepare_inclusive", || {
                cache.prepared(files, bytes, workers)
            }),
            None => ModelInput::timed("source_parse", || {
                sources::collect(
                    files.iter().zip(bytes).collect(),
                    workers,
                    || (),
                    |(), (file, data)| {
                        PreparedSource::parse(&file.path, file.role, data)
                            .expect("catalog checked suffix")
                    },
                )
            }),
        };
        ModelInput::parsed(records, library_count, library, hit, cache)
    }

    /// Bind the admitted sources. A partial catalog or in-memory input never
    /// supplies a snapshot, even when some of its labels are on disk.
    #[doc(hidden)]
    pub fn bind_snapshot(
        library: Option<Library>,
        models: Vec<PreparedSource>,
        workers: usize,
        snapshot: Option<(&ModelCache, &[usize])>,
    ) -> Result<Self, LoadError> {
        let hints = snapshot.and_then(|(cache, _)| cache.previous());
        let phase = if hints.is_some() {
            "model_bind_incremental"
        } else {
            "model_bind_full"
        };
        let batch = ModelInput::timed(phase, || -> Result<Self, LoadError> {
            Ok(match (library, hints) {
                (Some(library), Some(hints)) => {
                    Self(library.0.into_model_incremental(models, workers, &hints)?)
                }
                (None, Some(hints)) => Self(super::core::Batch::bind_incremental(
                    models, workers, &hints,
                )?),
                (Some(library), None) => library.into_model(models, workers)?,
                (None, None) => Self::bind_prepared(models, workers)?,
            })
        })?;
        if let Some((cache, counts)) = snapshot {
            let _ = cache.store(&batch, counts);
        }
        Ok(batch)
    }
}

impl ModelInput {
    fn parsed(
        mut records: Vec<PreparedSource>,
        count: usize,
        library_cache: Option<Cache>,
        hit: Option<(Library, Vec<usize>)>,
        cache: Option<ModelCache>,
    ) -> Self {
        let library = match hit {
            Some((bound, counts)) => Some(LibraryInput::Cached(bound, counts)),
            None if count > 0 => {
                let models = records.split_off(count);
                let library = LibraryInput::Parsed(records, library_cache);
                records = models;
                Some(library)
            }
            None => None,
        };
        Self::Parsed {
            library,
            models: records,
            cache: cache.map(Box::new),
        }
    }

    /// Strict admission for Rust callers and the CLI.
    pub fn bind(self, workers: usize) -> Result<Batch, LoadError> {
        let (library, models, cache) = match self {
            Self::Cached(batch, _) => return Ok(*batch),
            Self::Parsed {
                library,
                models,
                cache,
            } => (library, models, cache),
        };
        let (library, mut counts) = match library {
            Some(input) => {
                let (bound, counts) = input.bind(workers, false)?;
                (Some(bound), counts)
            }
            None => (None, Vec::new()),
        };
        if cache.is_some() {
            counts.extend(Library::dropped_counts(&models));
        }
        Batch::bind_snapshot(
            library,
            models,
            workers,
            cache.as_deref().map(|c| (c, counts.as_slice())),
        )
    }
}

// Read once for the fingerprint and the parser. Keep failed reads in their
// original positions so an earlier syntax error still takes precedence.
struct Inputs {
    sources: Vec<Source>,
    bytes: Vec<Vec<u8>>,
    errors: Vec<(usize, io::Error)>,
}

impl Inputs {
    fn read(sources: Vec<Source>, workers: usize) -> Self {
        let reads = ModelInput::timed("input_read", || {
            sources::collect(
                sources.iter().collect(),
                workers,
                || (),
                |(), file| sources::read_source(&file.path),
            )
        });
        let mut errors = Vec::new();
        let bytes: Vec<_> = reads
            .into_iter()
            .enumerate()
            .map(|(i, read)| {
                read.unwrap_or_else(|e| {
                    errors.push((i, e));
                    Vec::new()
                })
            })
            .collect();
        Self {
            sources,
            bytes,
            errors,
        }
    }

    fn library_cache(&self, count: usize, workers: usize) -> Option<Cache> {
        if count == 0 || self.errors.iter().any(|(i, _)| *i < count) {
            return None;
        }
        ModelInput::timed("library_fingerprint", || {
            Cache::new_with(&self.sources[..count], &self.bytes[..count], workers)
        })
    }

    fn parse(self, skip: usize, workers: usize) -> Vec<PreparedSource> {
        let Self {
            sources,
            bytes,
            errors,
        } = self;
        let mut inputs: Vec<_> = sources
            .into_iter()
            .zip(bytes.into_iter().map(Ok))
            .skip(skip)
            .collect();
        for (i, error) in errors {
            inputs[i - skip].1 = Err(error);
        }
        ModelInput::timed("source_parse", || {
            sources::collect(
                inputs,
                workers,
                || (),
                |(), (source, bytes): (Source, _)| match bytes {
                    Ok(bytes) => PreparedSource::parse(source.path, source.role, &bytes)
                        .expect("catalog checked suffix"),
                    Err(e) => SourceRecord {
                        source,
                        outcome: Err(SourceError::Unreadable(e)),
                    }
                    .into(),
                },
            )
        })
    }
}

impl LibraryInput {
    pub(crate) fn bind(
        self,
        workers: usize,
        required: bool,
    ) -> Result<(Library, Vec<usize>), LoadError> {
        let (records, cache) = match self {
            LibraryInput::Cached(library, counts) => return Ok((library, counts)),
            LibraryInput::Parsed(records, cache) => (records, cache),
        };
        let counts = Library::dropped_counts(&records);
        let mut library =
            ModelInput::timed("library_bind", || Library::bind_prepared(records, workers))?;
        let stored = match cache {
            Some(cache) => {
                library = cache.identify(library, &counts);
                ModelInput::timed("library_store_inclusive", || cache.store(&library, &counts))
            }
            None if required => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cache unavailable or disabled, check SYSML_RS_CACHE_DIR and directory permissions",
            )),
            None => Ok(()),
        };
        if required {
            stored.map_err(|e| {
                LoadError::Input(io::Error::new(
                    e.kind(),
                    format!("cannot store library cache: {e}"),
                ))
            })?;
        }
        Ok((library, counts))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{batch::Batch, library_cache};
    use std::{env, fs, process};

    // Compare each edit with a fresh bind that bypasses all persistent storage.
    fn edited_files(root: &Path, library: &[PathBuf]) {
        let paths = [root.join("parts.sysml"), root.join("assembly.sysml")];
        let parts = &paths[0];
        let assembly = &paths[1];
        fs::write(assembly, "package Bike { part front : Parts::Wheel; }").unwrap();
        for libraries in [library, &[]] {
            for source in [
                "package Parts { part def Wheel; }",
                "package Parts { part def Pedal; }",
                "package Parts { part def Seat; part def Wheel; }",
            ] {
                fs::write(parts, source).unwrap();
                let records = sources::prepare_files(libraries, &paths, 1).unwrap();
                let clean = Batch::bind_prepared(records, 1).unwrap();
                let snapshot = |batch: &Batch| {
                    let mut data = Vec::new();
                    batch.write_source_json_with_references(&mut data).unwrap();
                    data
                };
                let expected = snapshot(&clean);
                let changed = Batch::load_files(&paths, libraries, 2).unwrap();
                assert_eq!(snapshot(&changed), expected);
                let hit = Batch::cached_files(&paths, libraries, 1).unwrap();
                assert!(matches!(hit, ModelInput::Cached(..)));
                assert_eq!(snapshot(&hit.bind(1).unwrap()), expected);
            }
        }

        // Rejected records stay in source order, even after a successful load.
        fs::write(parts, "package Parts {").unwrap();
        fs::remove_file(assembly).unwrap();
        let ModelInput::Parsed { models, cache, .. } =
            Batch::cached_files(&paths, library, 2).unwrap()
        else {
            panic!("a partial load must not reuse a bound snapshot");
        };
        assert!(cache.is_none());
        assert!(models[0].parse_failure().is_some());
        assert!(matches!(
            models[1].record().outcome,
            Err(SourceError::Unreadable(_))
        ));
        assert!(
            matches!(Batch::load_files(&paths, library, 2), Err(LoadError::Parse(path, _)) if path == *parts)
        );
    }

    #[test]
    fn profile_lines_use_whole_microseconds() {
        assert_eq!(
            profile_line("input_read", Duration::from_nanos(1_234_567)),
            "sysml_profile name=input_read us=1234\n"
        );
    }

    // The setting is read once per process, so each case needs its own.
    #[test]
    fn profile_is_opt_in_and_separates_hits_from_misses() {
        const ROOT: &str = "SYSML_RS_TEST_PROFILE_ROOT";
        if let Some(root) = env::var_os(ROOT) {
            Batch::load(PathBuf::from(root).join("model.sysml")).unwrap();
            return;
        }
        let root = env::temp_dir().join(format!("sysml-rs-profile-{}", process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("model.sysml"), "package App;").unwrap();
        let phases = |setting: &str| -> Vec<String> {
            let out = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "batch::cached::tests::profile_is_opt_in_and_separates_hits_from_misses",
                ])
                .env(ROOT, &root)
                .env("SYSML_RS_CACHE_DIR", root.join("cache"))
                .env("SYSML_TRY_PROFILE", setting)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stderr)
                .unwrap()
                .lines()
                .filter_map(|line| line.strip_prefix("sysml_profile name="))
                .map(|line| {
                    let (name, us) = line.split_once(" us=").unwrap();
                    us.parse::<u64>().unwrap();
                    name.to_owned()
                })
                .collect()
        };
        let runs = ["1", "1", "0"].map(phases);
        fs::remove_dir_all(&root).unwrap();
        let [miss, hit, off] = &runs;
        let has = |run: &[String], name: &str| run.iter().any(|n| n == name);
        for name in [
            "input_catalog",
            "input_read",
            "model_fingerprint",
            "model_cache_open_inclusive",
        ] {
            assert!(has(miss, name) && has(hit, name), "{name}: {runs:?}");
        }
        for name in [
            "model_exact_miss_inclusive",
            "model_literal_miss_inclusive",
            "model_miss_prepare_inclusive",
            "model_bind_full",
            "model_store_inclusive",
        ] {
            assert!(has(miss, name) && !has(hit, name), "{name}: {runs:?}");
        }
        for name in ["model_whole_decode_hit", "model_exact_hit_inclusive"] {
            assert!(!has(miss, name) && has(hit, name), "{name}: {runs:?}");
        }
        assert!(off.is_empty(), "{off:?}");
    }

    fn source_json(batch: &Batch) -> Vec<u8> {
        let mut data = Vec::new();
        batch.write_source_json_with_references(&mut data).unwrap();
        data
    }

    fn live_library_models(root: &Path) {
        let kit = root.join("kit.sysml");
        let text = "package Kit { part def Wheel; part wheel : Wheel; }";
        fs::write(&kit, text).unwrap();
        let paths = [root.join("a.sysml"), root.join("b.sysml")];
        fs::write(&paths[0], "package A { attribute size = 1; }").unwrap();
        fs::write(&paths[1], "package B { part front : Kit::Wheel; }").unwrap();
        let libraries = std::slice::from_ref(&kit);
        let clean = || {
            let records = sources::prepare_files(libraries, &paths, 1).unwrap();
            source_json(&Batch::bind_prepared(records, 1).unwrap())
        };
        let expected = clean();
        let cached =
            |library: &Library, paths: &[PathBuf]| match library.cached_model(paths, 2).unwrap() {
                ModelInput::Cached(batch, counts) => {
                    assert_eq!(counts, vec![0; paths.len()]);
                    Some(*batch)
                }
                ModelInput::Parsed { .. } => None,
            };

        // A library that did not come through the cache leaves it alone.
        let plain = Library::load(libraries, 1).unwrap();
        for _ in 0..2 {
            assert_eq!(source_json(&plain.load_model(&paths, 1).unwrap()), expected);
            assert!(cached(&plain, &paths).is_none());
        }
        if !Cache::enabled() {
            let library = Library::load_cached(&kit).unwrap();
            for _ in 0..2 {
                assert_eq!(
                    source_json(&library.load_model(&paths, 1).unwrap()),
                    expected
                );
                assert!(cached(&library, &paths).is_none());
            }
            return;
        }

        // The freshly bound library and the one from disk share the snapshots.
        let library = Library::prepare(&kit).unwrap();
        assert!(cached(&library, &paths).is_none());
        let first = library.load_model(&paths, 2).unwrap();
        assert_eq!(source_json(&first), expected);
        let mut hit = cached(&library, &paths).unwrap();
        assert_eq!(source_json(&hit), expected);
        assert_eq!(hit.thread_limit(), 2);
        let files: Vec<_> = hit.documents().iter().map(|d| &d.source.path).collect();
        assert_eq!(files, [&kit, &paths[0], &paths[1]]);
        assert!(cached(&Library::load_cached(&kit).unwrap(), &paths).is_some());
        assert!(matches!(
            Batch::cached_files(&paths, libraries, 1).unwrap(),
            ModelInput::Cached(_, counts) if counts == [0; 3]
        ));

        // Models have the handles of the library, but none of each other's edits.
        let wheel = hit.require("Kit::Wheel").unwrap();
        assert_eq!(first.require("Kit::Wheel").unwrap(), wheel);
        let front = hit.require("B::front").unwrap();
        assert!(first.kind(front).is_err());
        hit.rename(front, "rear").unwrap();
        hit.rename(wheel, "Disc").unwrap();
        let next = cached(&library, &paths).unwrap();
        assert_eq!(source_json(&next), expected);
        assert!(next.kind(front).is_err());
        assert_eq!(next.require("Kit::Wheel").unwrap(), wheel);

        // A new value patches the document after those of the library.
        fs::write(&paths[0], "package A { attribute size = 27; }").unwrap();
        let expected = clean();
        assert_eq!(source_json(&cached(&library, &paths).unwrap()), expected);
        fs::write(&paths[0], "package A { part def Other; }").unwrap();
        let expected = clean();
        assert!(cached(&library, &paths).is_none());
        let changed = library.load_model(&paths, 1).unwrap();
        assert_eq!(source_json(&changed), expected);
        assert_eq!(source_json(&cached(&library, &paths).unwrap()), expected);

        // Extensions of the library need a full snapshot with other handles.
        let extension = [root.join("extension.kerml")];
        fs::write(
            &extension[0],
            "classifier Extra; typing Kit::wheel : Extra;",
        )
        .unwrap();
        Batch::load_files(&extension, libraries, 1).unwrap();
        for _ in 0..2 {
            assert!(cached(&library, &extension).is_none());
            let model = library.load_model(&extension, 1).unwrap();
            assert_eq!(model.require("Kit::Wheel").unwrap(), wheel);
        }

        // Rejected and missing files report as they do without a cache.
        let bad = [paths[1].clone(), root.join("bad.sysml")];
        fs::write(&bad[1], "package Bad {").unwrap();
        assert!(
            matches!(library.load_model(&bad, 1), Err(LoadError::Parse(path, _)) if path == bad[1])
        );
        fs::remove_file(&bad[1]).unwrap();
        assert!(
            matches!(library.load_model(&bad, 1), Err(LoadError::Source(path, _)) if path == bad[1])
        );

        // The live library keeps its contents after its file changed, and the
        // models of the new contents never reach it.
        fs::write(&kit, text.replace("Wheel", "Wheal")).unwrap();
        assert_eq!(source_json(&cached(&library, &paths).unwrap()), expected);
        let mut other = Batch::load_files(&paths, libraries, 1).unwrap();
        assert_eq!(other.report().unwrap().unresolved, ["Kit::Wheel"]);
        for _ in 0..2 {
            assert!(cached(&library, &paths).is_none());
            let model = library.load_model(&paths, 1).unwrap();
            assert_eq!(source_json(&model), expected);
        }
        let fresh = Library::load_cached(&kit).unwrap();
        let mut model = cached(&fresh, &paths).unwrap();
        assert_eq!(model.report().unwrap().unresolved, ["Kit::Wheel"]);
    }

    #[test]
    fn live_libraries_reuse_model_snapshots_of_their_own_contents() {
        const ROOT: &str = "SYSML_RS_TEST_LIVE_ROOT";
        if let Some(root) = env::var_os(ROOT) {
            return live_library_models(Path::new(&root));
        }
        let root = env::temp_dir().join(format!("sysml-rs-live-{}", process::id()));
        for cache in [root.join("cache"), PathBuf::new()] {
            fs::create_dir(&root).unwrap();
            let status = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "batch::cached::tests::live_libraries_reuse_model_snapshots_of_their_own_contents",
                ])
                .env(ROOT, &root)
                .env("SYSML_RS_CACHE_DIR", cache)
                .status()
                .unwrap();
            fs::remove_dir_all(&root).unwrap();
            assert!(status.success());
        }
    }

    // Keep process-wide cache settings local to this test, even under parallel cargo test.
    #[test]
    fn library_snapshots() {
        const ROOT: &str = "SYSML_RS_TEST_SNAPSHOT_ROOT";
        if let Some(root) = env::var_os(ROOT) {
            let root = PathBuf::from(root);
            let library = root.join("lib");
            let file = library.join("catalog.sysml");
            let model = root.join("model.sysml");
            let text = "package App { part reel : Catalog::Reel; }";
            fs::create_dir(&library).unwrap();
            fs::write(&file, "package Catalog { part def Reel; }").unwrap();
            fs::write(&model, text).unwrap();
            let loader = Batch::loader().library(&library).workers(1);
            let ready = Library::prepare(&library);
            if !Cache::enabled() || env::var_os("SYSML_RS_CACHE_DIR").is_some_and(|p| p == model) {
                assert!(matches!(ready, Err(LoadError::Input(_))));
                assert!(Library::load_cached(&library).is_ok());
                assert!(loader.load(&model).is_ok());
                return;
            }
            ready.unwrap();
            assert!(
                matches!(Library::cached_files(std::slice::from_ref(&file), 2).unwrap(), LibraryInput::Cached(_, counts) if counts == [0])
            );
            let bound = Library::load_cached_paths(&[&library], 2).unwrap();
            assert!(bound
                .parse_model(&model, text)
                .unwrap()
                .require("Catalog::Reel")
                .is_ok());
            assert!(loader
                .load(&model)
                .unwrap()
                .report()
                .unwrap()
                .unresolved
                .is_empty());
            let paths = std::slice::from_ref(&model);
            let libraries = std::slice::from_ref(&file);
            edited_files(&root, libraries);
            let hit = Batch::cached_files(paths, libraries, 2).unwrap();
            let ModelInput::Cached(mut restored, counts) = hit else {
                panic!("expected a model snapshot with library");
            };
            assert_eq!(counts, [0, 0]);
            let reel = restored.require("App::reel").unwrap();
            restored.rename(reel, "changed").unwrap();
            let independent = Batch::load_paths(paths, libraries, 1).unwrap();
            assert!(independent.require("App::reel").is_ok());
            assert!(independent.require("App::changed").is_err());

            // A standalone model with the same path has a different binding.
            let mut plain = Batch::load(&model).unwrap();
            assert_eq!(plain.report().unwrap().unresolved, ["Catalog::Reel"]);
            assert!(
                matches!(Batch::cached_files(paths, &[], 2).unwrap(), ModelInput::Cached(_, counts) if counts == [0])
            );
            fs::write(&file, "package Catalog { part def Roll; }").unwrap();
            assert_eq!(
                loader.load(&model).unwrap().report().unwrap().unresolved,
                ["Catalog::Reel"]
            );
            assert_eq!(
                loader
                    .parse(&model, text)
                    .unwrap()
                    .report()
                    .unwrap()
                    .unresolved,
                ["Catalog::Reel"]
            );
            assert_eq!(library_cache::status().unwrap().entries, 1);
            fs::write(&model, "package App {").unwrap();
            assert!(matches!(loader.load(&model), Err(LoadError::Parse(path, _)) if path == model));
            assert!(matches!(Batch::load(&model), Err(LoadError::Parse(path, _)) if path == model));
            fs::write(&file, "package Catalog {").unwrap();
            let missing = library.join("missing.sysml");
            assert!(
                matches!(Library::prepare_paths(&[&file, &missing], 2), Err(LoadError::Parse(path, _)) if path == file)
            );
            assert!(
                matches!(Library::load_cached_paths(&[&missing, &file], 2), Err(LoadError::Source(path, _)) if path == missing)
            );
            assert!(matches!(
                loader.load(root.join("bad.txt")),
                Err(LoadError::Input(_))
            ));
            return;
        }
        let root = env::temp_dir().join(format!("sysml-rs-snapshot-{}", process::id()));
        for cache in [root.join("cache"), root.join("model.sysml"), PathBuf::new()] {
            fs::create_dir(&root).unwrap();
            let status = process::Command::new(env::current_exe().unwrap())
                .args(["--exact", "batch::cached::tests::library_snapshots"])
                .env(ROOT, &root)
                .env("SYSML_RS_CACHE_DIR", cache)
                .status()
                .unwrap();
            fs::remove_dir_all(&root).unwrap();
            assert!(status.success());
        }
    }
}
