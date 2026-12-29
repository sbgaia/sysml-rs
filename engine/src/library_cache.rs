//! Private bound library and model snapshots. Project snapshots require
//! an independent digest from the private user cache.
use crate::{
    batch::{Batch, Library},
    sources::{self, PreparedSource, Source},
};
use std::{io, path::PathBuf};

fn parse(source: &Source, bytes: &[u8]) -> PreparedSource {
    PreparedSource::parse(&source.path, source.role, bytes).expect("catalog checked source suffix")
}

/// Current private snapshot storage. Disabled storage has no directory.
#[derive(Debug, Default)]
pub struct Status {
    pub directory: Option<PathBuf>,
    pub entries: usize,
    pub bytes: u64,
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::Origin;
#[cfg(unix)]
pub use unix::{clear, status, Cache, CleanCheck, ModelCache};

#[cfg(not(unix))]
pub(crate) use disabled::Origin;
#[cfg(not(unix))]
pub use disabled::{clear, status, Cache, CleanCheck, ModelCache};

// Use the ordinary loader where we cannot verify private storage.
#[cfg(not(unix))]
mod disabled {
    use super::*;

    #[derive(Clone)]
    pub(crate) struct Origin;
    impl Origin {
        pub(crate) fn dropped(&self) -> &[usize] {
            &[]
        }
    }

    pub struct Cache;
    impl Cache {
        pub fn enabled() -> bool {
            false
        }
        pub fn new(_: &[Source], _: &[Vec<u8>]) -> Option<Self> {
            None
        }
        pub(crate) fn new_with(_: &[Source], _: &[Vec<u8>], _: usize) -> Option<Self> {
            None
        }
        pub fn load(&self, _: usize) -> Option<(Library, Vec<usize>)> {
            None
        }
        pub fn store(&self, _: &Library, _: &[usize]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn identify(&self, library: Library, _: &[usize]) -> Library {
            library
        }
    }

    pub struct CleanCheck;
    impl CleanCheck {
        pub fn new(_: &[Source], _: &[Vec<u8>], _: &[u8]) -> Option<Self> {
            None
        }
        pub fn found(&self) -> bool {
            false
        }
        pub fn store(&self) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    pub struct ModelCache;
    impl ModelCache {
        pub fn enabled() -> bool {
            false
        }
        pub fn new(_: &[Source], _: &[Vec<u8>]) -> Option<Self> {
            None
        }
        pub(crate) fn new_with(_: &[Source], _: &[Vec<u8>], _: usize) -> Option<Self> {
            None
        }
        pub(crate) fn over(_: &Library, _: &[Source], _: &[Vec<u8>], _: usize) -> Option<Self> {
            None
        }
        pub fn load(&self, _: usize) -> Option<(Batch, Vec<usize>)> {
            None
        }
        pub(crate) fn library_cache(&self) -> Option<Cache> {
            None
        }
        pub fn prepared(
            &self,
            files: &[Source],
            bytes: &[Vec<u8>],
            workers: usize,
        ) -> Vec<PreparedSource> {
            sources::collect(
                files.iter().zip(bytes).collect(),
                workers,
                || (),
                |(), (file, text)| parse(file, text),
            )
        }
        pub fn previous(&self) -> Option<Vec<u8>> {
            None
        }
        pub fn store(&self, _: &Batch, _: &[usize]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    pub fn status() -> io::Result<Status> {
        Ok(Status::default())
    }
    pub fn clear() -> io::Result<usize> {
        Ok(0)
    }
}
