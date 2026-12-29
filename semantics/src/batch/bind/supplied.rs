//! A name that an edit supplies can change what other references name. While it
//! was missing they were found elsewhere, further out or in another general.
use super::{Batch, Result};
use crate::batch::edit::Change;

impl Batch {
    /// Resolve imports, then explicit parents, then other references. Revisit
    /// pending sites after a pass that supplied new targets.
    pub fn bind(&mut self) -> Result<()> {
        self.bind_with_hints(&[])
    }

    pub(in crate::batch) fn bind_with_hints(&mut self, hints: &[u8]) -> Result<()> {
        if self.bound {
            return Ok(());
        }
        self.bind_open(hints)?;
        self.follow_supplied()
    }

    // Look up again what depends on the names that were missing before the edit
    // and have an element now. A reference whose text led elsewhere already
    // before keeps the element that it follows, for instance across a rename,
    // and so does one that an edit gave its element.
    fn follow_supplied(&mut self) -> Result<()> {
        let mut open = std::mem::take(&mut self.open_names);
        let found = |i: &usize| self.sites[*i].target.is_some();
        let supplied: Vec<_> = open.iter().copied().filter(found).collect();
        // The names of a settled library cannot change.
        if self.settled > 0 || supplied.is_empty() {
            return Ok(());
        }
        // A library cannot see a model.
        let mut in_library = false;
        for &i in &supplied {
            in_library |= self.in_library_source(self.sites[i].owner)?;
        }
        let mut retained = Vec::new();
        for (i, site) in self.sites.iter().enumerate() {
            if let Some(target) = site.target {
                if !site.given
                    && supplied.binary_search(&i).is_err()
                    && self.is_in_model(site.owner)
                    && (in_library || !self.in_library_source(site.owner)?)
                {
                    retained.push((i, target));
                }
            }
        }
        let mut moves = false;
        for &(i, target) in &retained {
            moves = !self.still_bound(i, target)?;
            if moves {
                break;
            }
        }
        if !moves {
            return Ok(());
        }
        // Which texts led to their element while the names were missing?
        open.retain(|&i| !self.sites[i].given);
        let given = supplied.iter().filter(|&&i| self.sites[i].given);
        let state = |&i: &usize| (i, self.sites[i].installed, self.sites[i].target);
        let given: Vec<_> = given.map(state).collect();
        self.bound = false;
        for i in supplied {
            self.unbind(i)?;
        }
        self.refresh_roles()?;
        self.refresh_member_names()?;
        let mut leading = Vec::new();
        for (i, target) in retained {
            if self.still_bound(i, target)? {
                leading.push((i, target));
            }
        }
        for (i, installed, target) in given {
            match installed {
                Some(side) => {
                    self.apply_change(Change::End(self.sites[i].owner, side, Some(i), target))
                }
                None => self.sites[i].set_target(target),
            }
            self.sites[i].given = true;
        }
        let mut again = open;
        loop {
            for &i in &again {
                if self.sites[i].target.is_some() {
                    self.unbind(i)?;
                }
            }
            self.bound = false;
            self.model_dirty = true;
            self.passed.clear();
            self.bind_open(&[])?;
            let mut left = Vec::new();
            for &(i, target) in &leading {
                if !self.still_bound(i, target)? {
                    left.push(i);
                }
            }
            if left.is_empty() {
                return Ok(());
            }
            leading.retain(|(i, _)| left.binary_search(i).is_err());
            again.extend(left);
        }
    }
}
