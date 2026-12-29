//! Source-local IDs and field assignments, before linking.
use crate::{scalar, Field, Kind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Set,
    Append,
    Flag,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceSpan {
    pub start: u32,
    pub end: u32,
}

impl SourceSpan {
    pub const ABSENT: Self = Self {
        start: u32::MAX,
        end: u32::MAX,
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Id(pub u32);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    Text(String),
    Flag(bool),
    Element(Id),
    /// Read alias derived from ownership or a typed relationship end.
    Projected(Id),
}

#[derive(Clone, Debug)]
pub struct Assignment {
    pub field: Field,
    pub value: Value,
}

#[derive(Debug)]
pub struct BuildRecord {
    pub kind: Kind,
    pub span: SourceSpan,
    pub owner: Option<Id>,
    pub values: Vec<Assignment>,
}

impl BuildRecord {
    pub fn assigned(&self, field: Field) -> impl Iterator<Item = &Value> {
        self.values
            .iter()
            .filter(move |a| a.field == field)
            .map(|a| &a.value)
    }

    pub fn text(&self, field: Field) -> Option<&str> {
        let field = match field {
            Field::ReqId if scalar(self.kind, field).is_some() => Field::DeclaredShortName,
            _ => field,
        };
        self.assigned(field).find_map(|value| match value {
            Value::Text(s) => Some(s.as_str()),
            _ => None,
        })
    }

    pub fn flag(&self, field: Field) -> bool {
        self.assigned(field).any(|x| *x == Value::Flag(true))
    }

    pub fn elements(&self, field: Field) -> impl Iterator<Item = Id> + '_ {
        self.assigned(field).filter_map(|value| match value {
            Value::Element(id) | Value::Projected(id) => Some(*id),
            _ => None,
        })
    }

    pub fn set(&mut self, field: Field, value: Value, mode: Mode) {
        if matches!(mode, Mode::Set | Mode::Flag) {
            self.values.retain(|v| v.field != field);
        }
        self.values.push(Assignment { field, value });
    }
}
