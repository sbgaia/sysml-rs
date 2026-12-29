//! One decoded library, kept for later loads in the same process. It never
//! replaces the snapshot on disk. The caller has verified that snapshot for
//! every load, and only saves the decoding here.
//!
//! A library is kept from its second use on. A process that loads it once can
//! then still move its storage into the model instead of copying it.
use super::{Hash, Library};
use std::env;
use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// A verified snapshot. The input covers the build, paths and source bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    /// Device and inode of the opened cache directory.
    pub directory: (u64, u64),
    pub input: Hash,
    /// The checksum of the dropped counts and the payload.
    pub content: Hash,
}

struct Entry {
    id: Identity,
    /// With the worker count that it was decoded for.
    library: Option<(usize, Library)>,
}

pub(super) enum Lookup {
    Hit(Library),
    /// Used before in this process, so worth keeping once it is decoded.
    Repeated,
    First,
}

pub(super) struct Resident(Mutex<Option<Entry>>);

static SHARED: Resident = Resident::new();

/// The entry of this process, or none if the environment opts out.
pub(super) fn shared() -> Option<&'static Resident> {
    if env::var_os("SYSML_TRY_NO_RESIDENT").as_deref() == Some("1".as_ref()) {
        SHARED.clear();
        return None;
    }
    Some(&SHARED)
}

/// Release the entry of this process.
pub(super) fn clear() {
    SHARED.clear();
}

// The lock only covers changes of the entry. Decode a library before keeping
// it, and drop a replaced one after the guard.
impl Resident {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn entry(&self) -> MutexGuard<'_, Option<Entry>> {
        // Every change is a single assignment, also if a holder panicked.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Release a library that does not match before another one is decoded.
    pub(super) fn find(&self, id: Identity, workers: usize) -> Lookup {
        let mut entry = self.entry();
        let mut repeated = false;
        if let Some(known) = entry.as_ref().filter(|e| e.id == id) {
            repeated = true;
            if let Some((_, library)) = known.library.as_ref().filter(|(n, _)| *n == workers) {
                return Lookup::Hit(Library::plain(library.0.isolated()));
            }
        }
        let old = entry.replace(Entry { id, library: None });
        drop(entry);
        drop(old);
        if repeated {
            Lookup::Repeated
        } else {
            Lookup::First
        }
    }

    /// Keep a decoded library unless the entry was cleared or replaced since
    /// the lookup, or another thread was first. Returns the one to use.
    pub(super) fn keep(&self, id: Identity, workers: usize, library: Library) -> Library {
        let mut entry = self.entry();
        match entry.as_mut() {
            Some(known) if known.id == id && known.library.is_none() => {
                let result = Library::plain(library.0.isolated());
                known.library = Some((workers, library));
                result
            }
            _ => library,
        }
    }

    /// Count a published snapshot as the first use of its library.
    pub(super) fn published(&self, id: Identity) {
        let mut entry = self.entry();
        if entry.as_ref().is_some_and(|e| e.id == id) {
            return;
        }
        let old = entry.replace(Entry { id, library: None });
        drop(entry);
        drop(old);
    }

    pub(super) fn clear(&self) {
        let old = self.entry().take();
        drop(old);
    }
}

/// Reports a phase on standard error with SYSML_TRY_PROFILE=1.
pub(super) struct Timer(Option<Instant>);

impl Timer {
    pub(super) fn start() -> Self {
        let enabled = env::var_os("SYSML_TRY_PROFILE").as_deref() == Some("1".as_ref());
        Self(enabled.then(Instant::now))
    }

    pub(super) fn finish(self, name: &str) {
        if let Some(start) = self.0 {
            let micros = start.elapsed().as_micros();
            let _ = writeln!(io::stderr(), "sysml_profile name={name} us={micros}");
        }
    }
}
