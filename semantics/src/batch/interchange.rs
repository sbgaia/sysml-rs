//! Stored properties, graph projection and restoration of prepared records.
mod apart;
#[rustfmt::skip]
pub mod fields;
#[doc(hidden)]
pub use fields as generated;
mod mount;
mod references;
mod restore;
use super::{expand::Expansion, Batch, Field};
pub use super::{memberships::Walks, structure::Side};
use crate::{Handle, Kind};
pub use mount::prepare_records;
pub use references::{end_list, pending, Place};
pub use restore::{mount, EditState, Fault, Layout, MemberName, Mounted, RestoreError};
use std::{collections::HashMap, io, sync::OnceLock};
use uuid::Uuid;
pub(super) fn end_field(kind: Kind, field: Field) -> Option<(Side, bool)> {
    fields::columns(kind)
        .iter()
        .find_map(|&column| match column {
            Column::End(f, side, many) if f == field => Some((side, many)),
            _ => None,
        })
}

/// A property that every record needs although nothing defines its default.
/// Reading reports a missing value and saving leaves it out. The tables mark
/// a text of this sort with an empty default. A kind has no default either,
/// although its column holds the first literal.
pub fn needs_value(column: Column) -> bool {
    match column {
        Column::Integer(_) | Column::Real(_) | Column::Boolean(Field::Value, _) => true,
        Column::Text(field, default) => field == Field::Kind || default == Some(""),
        _ => false,
    }
}

/// Subclasses inherit the defaults set by these attribute redefinitions.
#[rustfmt::skip]
const REDEFINED: [(Kind, Field, &str); 10] = [
    (Kind::CollectExpression, Field::Operator, "collect"), // KerML 8.3.4.8.2, Figure 33
    (Kind::FeatureChainExpression, Field::Operator, "."), // KerML 8.3.4.8.4, Figure 33
    (Kind::IndexExpression, Field::Operator, "#"), // KerML 8.3.4.8.6, Figure 33
    (Kind::SelectExpression, Field::Operator, "select"), // KerML 8.3.4.8.18, Figure 33
    (Kind::EnumerationDefinition, Field::IsVariation, "true"), // SysML 8.3.8.2, Figure 11
    (Kind::ConnectionDefinition, Field::IsSufficient, "true"), // SysML 8.3.13.3, Figure 19
    (Kind::FramedConcernMembership, Field::Kind, "requirement"), // SysML 8.3.21.5, Figure 40
    (Kind::RequirementVerificationMembership, Field::Kind, "requirement"), // SysML 8.3.24.2, Figure 46
    (Kind::Expose, Field::Visibility, "protected"), // SysML 8.3.26.2, Figure 52
    (Kind::Expose, Field::IsImportAll, "true"), // SysML 8.3.26.2, Figure 52
];

pub fn redefined_default(kind: Kind, field: Field) -> Option<&'static str> {
    let mut rows = REDEFINED.iter();
    let row = rows.find(|row| row.1 == field && kind.is_a(row.0))?;
    Some(row.2)
}

/// What a new record holds before anything is assigned to it.
pub(super) fn initial_values(kind: Kind) -> impl Iterator<Item = (Field, &'static str)> {
    let rows = REDEFINED.iter().filter(move |row| kind.is_a(row.0));
    rows.map(|&(_, field, text)| (field, text))
}

pub(super) fn boolean_default(kind: Kind, field: Field) -> Option<bool> {
    fields::columns(kind)
        .iter()
        .find_map(|&column| match column {
            Column::Boolean(f, default) if f == field => Some(default),
            _ => None,
        })
}

fn text_default(kind: Kind, field: Field) -> Option<Option<&'static str>> {
    fields::columns(kind)
        .iter()
        .find_map(|&column| match column {
            Column::Text(f, default) if f == field => Some(default),
            _ => None,
        })
}

pub(super) fn string_default(kind: Kind, field: Field) -> crate::Result<Option<&'static str>> {
    // Names have additional membership and resolution invariants.
    if matches!(
        field,
        Field::DeclaredName | Field::DeclaredShortName | Field::MemberName | Field::MemberShortName
    ) || !fields::literals(kind, field).is_empty()
    {
        return Err(crate::Error::WrongKind);
    }
    text_default(kind, field).ok_or(crate::Error::WrongKind)
}

/// The literals of an enumeration and the default of the property. A kind that
/// nobody has set has neither a default nor the first literal.
pub fn enumeration(
    kind: Kind,
    field: Field,
) -> Option<(&'static [&'static str], Option<&'static str>)> {
    let literals = fields::literals(kind, field);
    if literals.is_empty() {
        return None;
    }
    let default = match field {
        Field::Kind => redefined_default(kind, field),
        _ => text_default(kind, field)?,
    };
    Some((literals, default))
}

#[derive(Clone, Copy)]
pub enum Column {
    Identity,
    Library,
    Owner,
    OwningRelationship,
    OwningRelatedElement,
    ImportedElement,
    Owned(Field),
    End(Field, Side, bool),
    Text(Field, Option<&'static str>),
    Texts(Field),
    Boolean(Field, bool),
    Integer(Field),
    Real(Field),
}

impl Column {
    pub fn name(self) -> &'static str {
        use Column::*;
        match self {
            Identity => "elementId",
            Library => "isLibraryElement",
            Owner => "owner",
            OwningRelationship => "owningRelationship",
            OwningRelatedElement => "owningRelatedElement",
            ImportedElement => "importedElement",
            Owned(f)
            | End(f, ..)
            | Text(f, _)
            | Texts(f)
            | Boolean(f, _)
            | Integer(f)
            | Real(f) => f.name(),
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn invalid_text(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl Side {
    pub fn field(self) -> Field {
        match self {
            Self::Source => Field::Source,
            Self::Target => Field::Target,
        }
    }
}

/// A value in a file that this model does not give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub element_id: Uuid,
    pub property: &'static str,
    /// As it stands in the file.
    pub stated: String,
    /// None if this model has no known value.
    pub computed: Option<String>,
}

/// An implied relationship that only the file or only this model has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpliedDifference {
    pub element_id: Uuid,
    pub owner_id: Uuid,
    pub kind: Kind,
    pub target_id: Option<Uuid>,
    pub in_file: bool,
}

/// What a completed file has otherwise than its reopened model.
#[derive(Debug, Clone, Default)]
pub struct Reopened {
    /// Generated relationships and helper elements. One that differs in
    /// more than its owner, metaclass and target appears once for each side.
    pub implied: Vec<ImpliedDifference>,
    /// Ends of associations and connectors that follow from those.
    pub ends: Vec<Difference>,
}

impl Batch {
    /// How the file of a completed model differed from this version's own
    /// completion of it. None without a difference.
    pub fn reopened(&self) -> Option<&Reopened> {
        self.reopened.as_deref()
    }

    /// Whether something is undecided for lack of a name, a deleted part or
    /// the end of an unfinished relationship. A strict export can then refuse
    /// a derived name or flag.
    pub fn is_undecided(&self) -> bool {
        self.has_undecided()
            || self.deferred_types().is_ok_and(|count| count > 0)
            || !self.empty_ends().is_empty()
    }

    /// Read the relationships of the model alone, without those that a name
    /// lookup assumes until completion adds them. The identities do not
    /// depend on this choice.
    #[doc(hidden)]
    pub fn without_implied<R>(
        &mut self,
        read: impl FnOnce(&Batch) -> io::Result<R>,
    ) -> io::Result<R> {
        if self.generated_flags.is_some() {
            return Err(invalid("an explicit graph is required"));
        }
        let generals = std::mem::take(&mut self.session.library_generals);
        let valued = std::mem::take(&mut self.session.valued);
        let roles = std::mem::take(&mut self.session.role_redefinitions);
        let names = std::mem::replace(&mut self.name_roles, OnceLock::from(Ok(HashMap::new())));
        self.generated_flags = Some(Expansion::nothing());
        let result = read(self);
        self.generated_flags = None;
        self.name_roles = names;
        self.session.role_redefinitions = roles;
        self.session.valued = valued;
        self.session.library_generals = generals;
        result
    }

    #[doc(hidden)]
    pub fn dependency_tails(&self) -> impl Iterator<Item = (Handle, &[Handle])> {
        self.dependency_tails
            .iter()
            .map(|(&(h, _), v)| (h, v.as_slice()))
    }

    #[doc(hidden)]
    pub fn with_completion<E>(
        &mut self,
        failure: fn(crate::Error) -> E,
        run: impl FnOnce(&Self) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        self.complete_scope_with(super::expand::Request::All, failure, run)
    }
}

impl super::Site {
    #[doc(hidden)]
    pub fn given(&self) -> bool {
        self.given
    }
}
