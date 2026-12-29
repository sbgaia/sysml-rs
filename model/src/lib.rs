//! Shared metaclasses, source records and handle-indexed model storage.
//! The store owns slot lifetimes. Binding and derived queries live in the engine.
#![forbid(unsafe_code)]

mod field;
mod records;
mod schema;
pub mod store;

pub use field::{containment_alias, scalar, Field, Scalar};
pub use records::{Assignment, BuildRecord, Id, Mode, SourceSpan, Value};
pub use schema::{Kind, KINDS};
pub use store::{Handle, Node, Store, Visibility};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Syntax(&'static str, usize),
    Foreign,
    WrongKind,
    Cycle,
    Duplicate,
    Dirty,
    StaleReference,
    Pending,
    Missing,
    Unsupported,
    Limit,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Syntax(reason, byte) => return write!(f, "{reason} at byte {byte}"),
            Self::Foreign => "invalid handle for this model",
            Self::WrongKind => "unexpected metaclass",
            Self::Cycle => "cycle detected",
            Self::Duplicate => "duplicate value",
            Self::Dirty => "refresh the model after editing",
            Self::StaleReference => "reference has changed since it was read",
            Self::Pending => "query pending",
            Self::Missing => "required value missing",
            Self::Unsupported => "unsupported operation",
            Self::Limit => "resource limit exceeded",
        })
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
