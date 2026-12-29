//! Sets and maps keyed by handles. The store numbers its elements, so a key
//! needs no protection against chosen collisions.
use crate::Handle;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

pub(crate) type HandleSet = HashSet<Handle, BuildHasherDefault<HandleHasher>>;
pub(crate) type HandleMap<V> = HashMap<Handle, V, BuildHasherDefault<HandleHasher>>;

#[derive(Default)]
pub(crate) struct HandleHasher(u64);

impl Hasher for HandleHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(byte.into());
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}
