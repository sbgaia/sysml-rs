//! References that contradict each other, such as an alias whose target gives
//! its own name to something else. One after the other they end in a state that
//! depends on their order in the text. So look all of them up again in rounds.
//! Every lookup of a round sees the answers of the round before.
use super::{Batch, Changes, Handle, Result};
use std::collections::BTreeSet;

#[derive(Default)]
pub(in crate::batch) struct Rounds {
    pub active: bool,
    /// An answer was given up because it led to its own refutation.
    pub refuted: bool,
}

type Pair = (Handle, Handle);

impl Batch {
    pub(super) fn bind_in_rounds(&mut self, groups: &[Vec<usize>; 5]) -> Result<Vec<usize>> {
        for &i in groups.iter().flatten() {
            if self.sites[i].target.is_some() {
                self.unbind(i)?;
            }
        }
        self.refresh_roles()?;
        self.refresh_member_names()?;
        self.rounds.active = true;
        let pending = self.bind_groups(groups, &[]);
        self.rounds = Rounds::default();
        pending
    }

    /// The answers of a round, before any of them is written.
    pub(super) fn round(&mut self, pending: &[usize]) -> Result<Option<Vec<Option<Pair>>>> {
        if !self.rounds.active {
            return Ok(None);
        }
        let answers = pending.iter().map(|&i| self.candidate(i));
        answers.collect::<Result<_>>().map(Some)
    }

    // Withdraw answers and look the names up again. An answer that failed
    // before is given up. The result is what remains open.
    pub(super) fn revise(
        &mut self,
        failed: &[(usize, Handle)],
        rejected: &mut BTreeSet<(usize, Handle)>,
    ) -> Result<Vec<usize>> {
        let mut again = Vec::new();
        for &(i, old) in failed {
            self.unbind(i)?;
            if rejected.insert((i, old)) {
                again.push(i);
            } else {
                self.rounds.refuted = true;
            }
        }
        self.settle(again)
    }

    pub(super) fn note_revised(&self, failed: &mut Vec<(usize, Handle)>, changes: &mut Changes) {
        for (i, old) in failed.drain(..) {
            let new = self.sites[i].target.map(|target| (i, target));
            changes.sites.extend([(i, old)].into_iter().chain(new));
        }
    }
}
