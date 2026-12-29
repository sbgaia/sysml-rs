//! Import routes that share namespaces.
//!
//! A traversal leaves out only the namespaces on its current route (KerML
//! 8.3.2.4.5, `excluded`), and so reads a shared one once for each route to
//! it. In packages that import each other the number of routes grows like a
//! factorial. A later route to a namespace adds nothing to what the first one
//! found, so reading each namespace once gives the same memberships in the
//! same order, unless a route reads more of it than another or filters it. The
//! import with which a route starts gives its visibility to all that it finds.
use crate::{Error, Handle, Result, Visibility};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Reached {
    /// Whether private members of the namespace were read too.
    namespaces: HashMap<Handle, bool>,
    read: HashSet<(Handle, Option<Visibility>)>,
    /// Of the import with which the current route starts.
    pub(super) visibility: Option<Visibility>,
}

impl Reached {
    /// Every route has to be read, which only a short traversal can do.
    pub(super) fn give_up<T>() -> Result<T> {
        Err(Error::Limit)
    }

    /// Whether to read a namespace, or leave it out because it was read before.
    pub(super) fn enter(&mut self, scope: Handle, recursive: bool, all: bool) -> Result<bool> {
        if recursive || *self.namespaces.entry(scope).or_insert(all) != all {
            return Self::give_up();
        }
        Ok(self.read.insert((scope, self.visibility)))
    }
}
