//! Replay typed records in the same canonical field order as the batch
//! writer, preserving the string identities supplied by the input.
use super::super::references::{self, Place};
use super::super::{array, integer, invalid, needs_value, quoted, real, write_description};
use super::{columns, Column, Id, Interchange, Value};
use std::io::{self, Write};

impl Interchange {
    pub fn write_source_json(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(b"[")?;
        for i in 0..self.records().len() {
            out.write_all(if i > 0 { b",\n" } else { b"\n" })?;
            self.write_record(out, i)?;
        }
        if !self.ids.is_empty() {
            out.write_all(b"\n")?;
        }
        out.write_all(b"]\n")
    }

    /// One of the records, without what separates it from the next.
    pub(crate) fn write_record(&self, out: &mut impl Write, i: usize) -> io::Result<()> {
        let (node, identity) = (&self.records()[i], &self.ids[i]);
        out.write_all(b"{\"payload\":{\"@type\":")?;
        quoted(out, node.kind.name())?;
        out.write_all(b",\"@id\":")?;
        quoted(out, identity)?;
        let id = Id(i as u32);
        for &column in columns(node.kind) {
            use Column::*;
            let mut key = || write!(out, ",\"{}\":", column.name());
            match column {
                Identity => {
                    key()?;
                    quoted(out, identity)?;
                }
                Library => {
                    key()?;
                    write!(out, "{}", self.library[i])?;
                }
                Owner | OwningRelationship | OwningRelatedElement | ImportedElement => {
                    if let Some(target) = self.opposite(id, column) {
                        key()?;
                        self.reference(out, target)?;
                    }
                }
                Owned(field) => {
                    key()?;
                    self.list(out, node.elements(field))?;
                }
                End(_, side, many) => {
                    let mut items = node.elements(side.field());
                    if many {
                        key()?;
                        self.list(out, items)?;
                    } else if let Some(target) = items.next() {
                        key()?;
                        self.reference(out, target)?;
                    }
                }
                Text(field, _) => {
                    if let Some(value) = node.text(field) {
                        key()?;
                        quoted(out, value)?;
                    }
                }
                Texts(field) => {
                    key()?;
                    array(out, node.assigned(field), |out, value| match value {
                        Value::Text(text) => quoted(out, text),
                        _ => Err(invalid("expected text")),
                    })?;
                }
                // The input did not set a value that has no default.
                Boolean(field, _) | Integer(field) | Real(field)
                    if needs_value(column) && node.assigned(field).next().is_none() => {}
                Boolean(field, _) => {
                    key()?;
                    write!(out, "{}", node.flag(field))?;
                }
                Integer(field) => {
                    key()?;
                    integer(
                        out,
                        node.text(field).ok_or_else(|| invalid("missing integer"))?,
                    )?;
                }
                Real(field) => {
                    key()?;
                    real(
                        out,
                        node.text(field).ok_or_else(|| invalid("missing real"))?,
                    )?;
                }
            }
        }
        // Reading appended the references in record order.
        let all = &self.model.references;
        let from = all.partition_point(|r| r.owner.0 < id.0);
        let own = all[from..].iter().zip(&self.places[from..]);
        let own = own.take_while(|(r, _)| r.owner == id).map(|(r, place)| {
            let place = match place {
                Place::At(id) => Place::At(self.ids[id.0 as usize].to_string()),
                Place::Open => Place::Open,
                Place::Implied => Place::Implied,
            };
            (r.field, r.text.as_str(), place)
        });
        references::write(out, own)?;
        out.write_all(b"},\"identity\":")?;
        self.reference(out, id)?;
        out.write_all(b"}")
    }

    fn reference(&self, out: &mut impl Write, id: Id) -> io::Result<()> {
        out.write_all(b"{\"@id\":")?;
        quoted(out, &self.ids[id.0 as usize])?;
        write_description(out, self.description(id))?;
        out.write_all(b"}")
    }

    fn list(&self, out: &mut impl Write, values: impl Iterator<Item = Id>) -> io::Result<()> {
        array(out, values, |out, id| self.reference(out, id))
    }
}
