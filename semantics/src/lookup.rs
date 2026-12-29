mod expansion;
mod imports;
mod index;
mod routes;
use crate::eligibility::{distinct, matching, Member};
use crate::{Error, Gate, Handle, Result, Session};
pub(crate) use index::ScopeNames;

// An import-all qualification may read private members, but it does not
// start a lexical search from inside the referenced namespace.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Search {
    Lexical,
    Visible,
    All,
}

// Deferred aliases can be followed during loading. Pending filters need
// external input, so retain their possible targets for later queries.
pub(crate) enum Selection {
    Bound(Handle, Handle),
    Deferred(Handle),
    Pending(Vec<Handle>),
    Missing,
}

impl Session {
    pub(crate) fn select_key(items: Vec<Member<'_>>, key: &str, public: bool) -> Result<Selection> {
        if key.is_empty() {
            return Err(Error::Unsupported);
        }
        let matches = matching(distinct(&items), key, public);
        let Some(first) = matches.first() else {
            return Ok(Selection::Missing);
        };
        if let Some(alias) = first.dependency {
            return Ok(Selection::Deferred(alias));
        }
        if first.gate == Gate::Pending {
            return Ok(Selection::Pending(
                matches.iter().filter_map(|m| m.target).collect(),
            ));
        }
        Ok(Selection::Bound(
            first.target.ok_or(Error::Missing)?,
            first.membership,
        ))
    }
}
