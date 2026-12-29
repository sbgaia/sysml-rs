//! Lexical references beside the strict fields. The trailing member maps a
//! property to the text of its site, or to an array of texts in position
//! order. As in the native export it covers bound sites too, so a reload can
//! retry, respell and reorder references exactly as the original batch.
//! The strict list of a dependency omits open and repeated positions. If the
//! texts do not tell which ones, each position is an object with its `text`
//! and, unless it is open, the `@id` of its target. So is a single reference
//! that an edit gave its element, since its text does not decide.
//! An answer that depends on an open reference is omitted and reported. An
//! end list with an open position is reported and holds the known elements.
use super::read::wire::{Result as Read, Site as Input};
use super::{fields::columns, quoted, Column, Field, Interchange, Kind};
use crate::builder::{reference_route, Id, Reference, SourceSpan};
use std::io::{self, Write};
pub(super) use sysml_semantics::batch::interchange::{end_list, pending, Place};
pub(super) const MEMBER: &str = "@unresolved";

const TEXT: &str = "text";

/// Write the texts of one element, grouped by property in the order of its
/// sites. An element without lexical references gets no member.
pub(super) fn write<'a>(
    out: &mut impl Write,
    sites: impl Iterator<Item = (Field, &'a str, Place<String>)>,
) -> io::Result<()> {
    let mut groups = Vec::<(Field, Vec<(&str, Place<String>)>)>::new();
    for (field, text, place) in sites {
        match groups.iter_mut().find(|(f, _)| *f == field) {
            Some((_, texts)) => texts.push((text, place)),
            None => groups.push((field, vec![(text, place)])),
        }
    }
    if groups.is_empty() {
        return Ok(());
    }
    write!(out, ",\"{MEMBER}\":")?;
    for (i, (field, texts)) in groups.iter().enumerate() {
        out.write_all(if i == 0 { b"{" } else { b"," })?;
        quoted(out, field.name())?;
        out.write_all(b":")?;
        if let [text] = &texts[..] {
            write_text(out, text)?;
            continue;
        }
        for (i, text) in texts.iter().enumerate() {
            out.write_all(if i == 0 { b"[" } else { b"," })?;
            write_text(out, text)?;
        }
        out.write_all(b"]")?;
    }
    out.write_all(b"}")
}

fn write_text(out: &mut impl Write, (text, place): &(&str, Place<String>)) -> io::Result<()> {
    if *place == Place::Implied {
        return quoted(out, text);
    }
    write!(out, "{{\"{TEXT}\":")?;
    quoted(out, text)?;
    if let Place::At(id) = place {
        out.write_all(b",\"@id\":")?;
        quoted(out, id)?;
    }
    out.write_all(b"}")
}

impl Interchange {
    // Only a list can tell that a position is open.
    fn position<'a>(
        &mut self,
        item: Input<'a>,
        many: bool,
    ) -> Read<(Input<'a>, String, Place<Id>)> {
        let fields = match item.object() {
            Ok(fields) if many || fields.get("@id").is_some() => fields,
            _ => return Ok((item, item.parse()?, Place::Implied)),
        };
        let text = fields.required(item, TEXT)?.parse()?;
        let place = match fields.get("@id") {
            Some(id) => Place::At(self.resolve_id(id, &id.text()?, Kind::Element)?),
            None => Place::Open,
        };
        if fields.0.len() > 1 + usize::from(place != Place::Open) {
            return Err(item.error("expected a text and an @id"));
        }
        Ok((item, text, place))
    }

    pub(super) fn assign_references(&mut self, id: Id, site: Input<'_>) -> Read<()> {
        let kind = self.records()[id.0 as usize].kind;
        let fields = site.object()?;
        if fields.0.is_empty() {
            return Err(site.error("expected at least one reference"));
        }
        for &(ref key, value) in &fields.0 {
            let (field, route) = columns(kind)
                .iter()
                .find_map(|column| match *column {
                    Column::End(field, ..) if field.name() == key => {
                        Some((field, reference_route(kind, field)?))
                    }
                    _ => None,
                })
                .ok_or_else(|| value.error(format!("{} has no reference {key}", kind.name())))?;
            let texts = match self.position(value, route.many) {
                Ok(text) => vec![text],
                Err(error) if !route.many || value.object().is_ok() => return Err(error),
                Err(_) => {
                    let items = value.array()?;
                    if items.len() < 2 {
                        return Err(value.error("expected several references in an array"));
                    }
                    items
                        .into_iter()
                        .map(|item| self.position(item, true))
                        .collect::<Read<_>>()?
                }
            };
            for (value, text, place) in texts {
                let reference = Reference {
                    owner: id,
                    field,
                    expected: route.expected,
                    span: SourceSpan::ABSENT,
                    text,
                };
                reference
                    .path()
                    .map_err(|_| value.error("expected a qualified name"))?;
                self.model.references.push(reference);
                self.places.push(place);
            }
        }
        Ok(())
    }
}
