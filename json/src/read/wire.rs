//! Preserve the borrowed JSON spelling until the destination field is known.
//! In particular integer values never pass through a floating-point type.
use serde::de::{Deserialize, IgnoredAny};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::fmt;

/// The member of a reference that describes an element of the library.
pub(crate) const DESCRIPTION: &str = "name";

const REFERENCE: &str = "a reference requires exactly one @id";

#[derive(Debug)]
pub struct ReadError {
    pub offset: usize,
    pub element_id: Option<String>,
    pub reason: String,
}

impl fmt::Display for ReadError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "JSON at byte {}", self.offset)?;
        if let Some(id) = &self.element_id {
            write!(out, ", element {id:.100}")?;
        }
        // The input decides how long a name or an id in the reason is.
        write!(out, ", {:.500}", self.reason)
    }
}
impl std::error::Error for ReadError {}

pub(crate) type Result<T> = std::result::Result<T, ReadError>;

impl ReadError {
    pub(crate) fn on(mut self, id: &str) -> Self {
        self.element_id = Some(id.to_owned());
        self
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Site<'a> {
    text: &'a str,
    offset: usize,
}

impl<'a> Site<'a> {
    pub fn new(input: &'a [u8]) -> Result<Self> {
        let text = std::str::from_utf8(input).map_err(|e| ReadError {
            offset: e.valid_up_to(),
            element_id: None,
            reason: "invalid UTF-8".into(),
        })?;
        let input = Self { text, offset: 0 };
        // Later only the extent of each value remains to be found.
        input.parse::<IgnoredAny>()?;
        let start = text.trim_ascii_start();
        Ok(Self {
            text: start,
            offset: text.len() - start.len(),
        })
    }

    pub fn at(self, raw: &'a RawValue) -> Self {
        let text = raw.get();
        // RawValue is borrowed directly from the parent JSON slice.
        let start = text.as_ptr().addr() - self.text.as_ptr().addr();
        Self {
            text,
            offset: self.offset + start,
        }
    }

    pub fn is_null(self) -> bool {
        self.text == "null"
    }

    pub fn error(self, reason: impl Into<String>) -> ReadError {
        ReadError {
            offset: self.offset,
            element_id: None,
            reason: reason.into(),
        }
    }

    pub fn parse<T: Deserialize<'a>>(self) -> Result<T> {
        serde_json::from_str(self.text).map_err(|e| {
            let line = self
                .text
                .split_inclusive('\n')
                .take(e.line().saturating_sub(1))
                .map(str::len)
                .sum::<usize>();
            let column = e.column().saturating_sub(1);
            let mut reason = e.to_string();
            if self.offset > 0 {
                // serde_json counts lines and columns from the start of this value.
                let place = format!(" at line {} column {}", e.line(), e.column());
                reason.truncate(reason.trim_end_matches(&place).len());
            }
            let mut error = self.error(reason);
            error.offset += self.text.len().min(line + column);
            error
        })
    }

    /// The values between the brackets of a checked text, those of an object
    /// after their keys.
    fn values(self, open: char) -> Option<impl Iterator<Item = Self>> {
        let mut rest = self.text.strip_prefix(open)?;
        Some(std::iter::from_fn(move || {
            let between = |b: &u8| !b" \n\r\t,:".contains(b);
            rest = &rest[rest.bytes().position(|b| between(&b))?..];
            if rest.starts_with([']', '}']) {
                return None;
            }
            let offset = self.offset + self.text.len() - rest.len();
            let (text, after) = rest.split_at(extent(rest));
            rest = after;
            Some(Self { text, offset })
        }))
    }

    pub fn array(self) -> Result<Vec<Self>> {
        let values = self.values('[');
        let values = values.ok_or_else(|| self.error("expected an array"))?;
        Ok(values.collect())
    }

    pub fn object(self) -> Result<Object<'a>> {
        let values = self.values('{');
        let mut values = values.ok_or_else(|| self.error("expected an object"))?;
        let mut fields = Vec::<(Cow<str>, Self)>::new();
        while let (Some(at), Some(value)) = (values.next(), values.next()) {
            let key = at.text()?;
            // The largest generated payload fits the native 64-key limit.
            if fields.len() >= 64 {
                return Err(at.error("too many payload fields"));
            }
            if fields.iter().any(|(k, _)| *k == key) {
                return Err(at.error(format!("repeated member {key}")));
            }
            fields.push((key, value));
        }
        Ok(Object(fields))
    }

    /// A string, borrowed unless it has an escape.
    pub fn text(self) -> Result<Cow<'a, str>> {
        let text = self.text.strip_prefix('"');
        let text = text.and_then(|text| text.strip_suffix('"'));
        match text.filter(|text| !text.as_bytes().contains(&b'\\')) {
            Some(text) => Ok(Cow::Borrowed(text)),
            None => self.parse().map(Cow::Owned),
        }
    }

    pub fn reference(self) -> Result<Cow<'a, str>> {
        match self.described_reference()? {
            (id, None) => Ok(id),
            _ => Err(self.error(REFERENCE)),
        }
    }

    /// An element of the library can have a description beside its identity.
    pub fn described_reference(self) -> Result<(Cow<'a, str>, Option<String>)> {
        if let Some(id) = self.plain_reference() {
            return Ok((Cow::Borrowed(id), None));
        }
        let fields = self.object()?;
        let description = fields.get(DESCRIPTION);
        if fields.0.len() != 1 + usize::from(description.is_some()) {
            return Err(self.error(REFERENCE));
        }
        let id = fields.required(self, "@id")?.text()?;
        Ok((id, description.map(Self::parse).transpose()?))
    }

    /// The identity of a reference that is spelled as the writer does it.
    pub fn plain_reference(self) -> Option<&'a str> {
        let text = self.text.strip_prefix("{\"@id\":\"")?;
        let id = text.strip_suffix("\"}")?;
        let plain = |b: u8| b >= 32 && !matches!(b, b'"' | b'\\');
        id.bytes().all(plain).then_some(id)
    }

    /// The first member with this name. Unlike [Self::object] it does not look
    /// for a repeated one.
    pub fn member(self, name: &str) -> Result<Self> {
        let mut values = self.values('{').into_iter().flatten();
        while let (Some(key), Some(value)) = (values.next(), values.next()) {
            if key.text()? == name {
                return Ok(value);
            }
        }
        Err(self.error(format!("missing {name}")))
    }

    pub fn number(self, integer: bool) -> Result<String> {
        let text = self.text;
        if integer {
            let digits = text.strip_prefix('-').unwrap_or(text);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(self.error("expected an integer"));
            }
        } else if !crate::builder::representable_real(text) {
            return Err(self.error("expected a real number in range"));
        }
        Ok(text.to_owned())
    }

    /// The integer in a value that JSON Schema takes as one.
    pub fn whole(self) -> Self {
        Self {
            text: whole(self.text),
            ..self
        }
    }
}

/// An integer without a fraction of zeros, which JSON Schema allows it to have.
pub(crate) fn whole(number: &str) -> &str {
    match number.split_once('.') {
        Some((digits, zeros)) if !zeros.is_empty() && zeros.bytes().all(|b| b == b'0') => digits,
        _ => number,
    }
}

/// The members in the order of the text.
pub(crate) struct Object<'a>(pub Vec<(Cow<'a, str>, Site<'a>)>);

impl<'a> Object<'a> {
    pub fn get(&self, key: &str) -> Option<Site<'a>> {
        self.0.iter().find(|(k, _)| k == key).map(|field| field.1)
    }
    pub fn required(&self, parent: Site<'a>, key: &str) -> Result<Site<'a>> {
        self.get(key)
            .ok_or_else(|| parent.error(format!("missing {key}")))
    }
}

/// The length of the value at the start of a checked text.
fn extent(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0;
    let mut at = 0;
    while let Some(b) = bytes.get(at) {
        at += 1;
        match b {
            b'"' => at = string_end(text, at),
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ if depth > 0 => continue,
            _ => {
                let end = |b: &u8| b",]} \n\r\t".contains(b);
                return bytes.iter().position(end).unwrap_or(bytes.len());
            }
        }
        if depth == 0 {
            break;
        }
    }
    at
}

/// The position after the quote that ends the string which is open here.
fn string_end(text: &str, start: usize) -> usize {
    let mut at = start;
    while let Some(quote) = text[at..].find('"') {
        at += quote + 1;
        let before = text.as_bytes()[start..at - 1].iter().rev();
        // A quote after an odd number of backslashes belongs to the string.
        if before.take_while(|b| **b == b'\\').count() % 2 == 0 {
            return at;
        }
    }
    text.len()
}
