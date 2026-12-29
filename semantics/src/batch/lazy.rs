//! The assignments of a restored snapshot stay in their encoded form until
//! something reads them. The reader checks every row before it keeps the
//! bytes, so a corrupt snapshot is still refused as a whole.
use super::codec::Reader;
use crate::builder::{Assignment, Value};
use std::io::Write;
use std::sync::{Arc, OnceLock};

/// The assignments of one element. Most elements have none.
#[derive(Clone)]
pub(super) enum Values {
    Empty,
    // The models of one library share these until one of them is edited.
    Owned(Arc<Vec<Assignment>>),
    // A row of a snapshot. Its models share the bytes and the decoded values.
    Deferred(Arc<Rows>, u32),
}

impl From<Vec<Assignment>> for Values {
    fn from(values: Vec<Assignment>) -> Self {
        if values.is_empty() {
            Self::Empty
        } else {
            Self::Owned(Arc::new(values))
        }
    }
}

impl Values {
    pub(super) fn get(&self) -> &[Assignment] {
        match self {
            Self::Empty => &[],
            Self::Owned(values) => values,
            Self::Deferred(rows, row) => rows.values(*row),
        }
    }

    /// An edit takes its own copy of a snapshot row.
    pub(super) fn get_mut(&mut self) -> &mut Vec<Assignment> {
        let own = match self {
            Self::Owned(_) => None,
            Self::Empty => Some(Vec::new()),
            Self::Deferred(rows, row) => Some(rows.copy(*row)),
        };
        if let Some(own) = own {
            *self = Self::Owned(Arc::new(own));
        }
        let Self::Owned(values) = self else {
            unreachable!("the values were just copied");
        };
        Arc::make_mut(values)
    }

    /// Whether each local element index is below `count`. This does not
    /// decode a snapshot row.
    pub(super) fn within(&self, count: usize) -> bool {
        match self {
            Self::Empty => true,
            Self::Owned(values) => !values
                .iter()
                .any(|a| matches!(a.value, Value::Element(id) if id.0 as usize >= count)),
            Self::Deferred(rows, row) => rows.rows[*row as usize].elements as usize <= count,
        }
    }

    /// The checked bytes of an unedited snapshot row. The encoding is
    /// canonical, so they equal what the writer makes of the values.
    pub(super) fn encoded(&self) -> Option<&[u8]> {
        match self {
            Self::Deferred(rows, row) => Some(rows.encoded(*row)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn is_undecoded(&self) -> bool {
        matches!(self, Self::Deferred(rows, row)
            if rows.rows[*row as usize].values.get().is_none())
    }
}

struct Row {
    // It ends where the next one starts.
    start: u32,
    // One past the largest local element index, or zero without any.
    elements: u32,
    values: OnceLock<Box<[Assignment]>>,
}

/// All rows with assignments of one snapshot.
pub(super) struct Rows {
    bytes: Vec<u8>,
    rows: Vec<Row>,
    // The number of elements in the snapshot, which limits every local index.
    slots: usize,
    profile: bool,
}

impl Rows {
    pub(super) fn new(slots: usize) -> Self {
        Self {
            bytes: Vec::new(),
            rows: Vec::new(),
            slots,
            profile: false,
        }
    }

    /// Keep the bytes of a row that [Reader::check_assignments] accepted. A
    /// snapshot whose rows exceed 4 GiB is refused and counts as a miss.
    pub(super) fn push(&mut self, bytes: &[u8], elements: u32) -> Option<()> {
        self.rows.push(Row {
            start: self.bytes.len().try_into().ok()?,
            elements,
            values: OnceLock::new(),
        });
        self.bytes.extend_from_slice(bytes);
        Some(())
    }

    pub(super) fn finish(mut self) -> Arc<Self> {
        self.bytes.shrink_to_fit();
        self.rows.shrink_to_fit();
        self.profile = std::env::var_os("SYSML_TRY_PROFILE").is_some_and(|v| v == "1");
        self.report(|| {
            format!(
                "deferred {} rows of {} elements, {} bytes",
                self.rows.len(),
                self.slots,
                self.bytes.len()
            )
        });
        Arc::new(self)
    }

    fn encoded(&self, row: u32) -> &[u8] {
        let row = row as usize;
        let start = self.rows[row].start as usize;
        let end = self
            .rows
            .get(row + 1)
            .map_or(self.bytes.len(), |next| next.start as usize);
        &self.bytes[start..end]
    }

    fn decode(&self, row: u32) -> Vec<Assignment> {
        Reader::new(self.encoded(row))
            .assignments(self.slots)
            .expect("a checked snapshot row")
    }

    fn values(&self, row: u32) -> &[Assignment] {
        self.rows[row as usize]
            .values
            .get_or_init(|| self.decode(row).into())
    }

    fn copy(&self, row: u32) -> Vec<Assignment> {
        match self.rows[row as usize].values.get() {
            Some(values) => values.to_vec(),
            None => self.decode(row),
        }
    }

    // A closed error stream must not stop a load or a drop.
    fn report(&self, text: impl FnOnce() -> String) {
        if self.profile {
            let _ = writeln!(std::io::stderr(), "lazy assignments: {}", text());
        }
    }
}

impl Drop for Rows {
    fn drop(&mut self) {
        self.report(|| {
            let decoded = self.rows.iter().filter(|r| r.values.get().is_some());
            format!(
                "decoded {} of {} rows for reading",
                decoded.count(),
                self.rows.len()
            )
        });
    }
}
