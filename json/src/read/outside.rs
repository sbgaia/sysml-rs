//! Elements that a file names and its library has.
use super::super::references::{Place, MEMBER};
use super::super::Field;
use super::wire::{Object, Result, Site};
use super::{Id, Interchange, Kind, ReadError, Value};
use crate::batch::Library;
use crate::Handle;
use uuid::Uuid;

/// The library that a file was read over. The Ids of its elements follow
/// those of the records, in the order in which the file first names them.
#[derive(Debug)]
pub(crate) struct Outside {
    pub library: Library,
    elements: Vec<Named>,
    /// Whether the records at hand can come from a completion.
    generated: bool,
}

#[derive(Debug)]
struct Named {
    /// The metaclass that a relationship asks for stands for an element that
    /// the library lacks. Completion made such an element for the library, and
    /// derives it again together with the relationship.
    found: std::result::Result<Handle, Kind>,
    /// See [crate::batch::Batch::description].
    description: Option<String>,
}

impl Outside {
    pub fn new(library: &Library) -> Self {
        Self {
            library: library.clone(),
            elements: Vec::new(),
            generated: false,
        }
    }

    /// The handle that every model of this library has for the element.
    pub fn element(&self, identity: &str) -> Option<Handle> {
        let id = Uuid::try_parse(identity).ok()?;
        let h = self.library.find_identity(&id).ok()??;
        // Only one spelling of an identity is written.
        (id.to_string() == identity).then_some(h)
    }

    pub fn kinds(&self) -> impl Iterator<Item = Kind> + '_ {
        self.elements.iter().map(|e| match e.found {
            Ok(h) => self.library.node(h).kind,
            Err(lacking) => lacking,
        })
    }

    /// The elements that the file names, if the library has all of them.
    pub fn handles(&self) -> std::result::Result<Vec<Handle>, Kind> {
        self.elements.iter().map(|e| e.found).collect()
    }
}

impl ReadError {
    /// Add how the text of the model names the element that is missing.
    pub(super) fn spelled(mut self, record: &Object<'_>, property: &str) -> Self {
        let texts = record.get(MEMBER).and_then(|texts| texts.object().ok());
        let text = texts.and_then(|texts| texts.get(property)?.parse::<String>().ok());
        if let Some(text) = text {
            self.reason += &format!(". The {property} is written {text:?}");
        }
        self
    }
}

impl Interchange {
    pub(super) fn is_record(&self, id: Id) -> bool {
        (id.0 as usize) < self.model.nodes.len()
    }

    fn named(&self, id: Id) -> Option<&Named> {
        let index = (id.0 as usize).checked_sub(self.model.nodes.len())?;
        self.outside.as_ref()?.elements.get(index)
    }

    fn outside(&self, id: Id) -> Option<(&Library, Handle)> {
        let h = self.named(id)?.found.ok()?;
        Some((&self.outside.as_ref()?.library, h))
    }

    pub(crate) fn library_lacks(&self, id: Id) -> bool {
        self.named(id).is_some_and(|e| e.found.is_err())
    }

    /// How a reference to this element describes it beside the identity.
    pub(super) fn description(&self, id: Id) -> Option<&str> {
        self.named(id)?.description.as_deref()
    }

    /// Whether a reference can lead to this record or element of the library.
    pub(super) fn accepts(&mut self, id: Id, expected: Kind) -> bool {
        if let Some(node) = self.record(id) {
            return node.kind.is_a(expected);
        }
        if let Some((library, h)) = self.outside(id) {
            return library.node(h).kind.is_a(expected);
        }
        let index = id.0 as usize - self.model.nodes.len();
        let lacking = self
            .outside
            .as_mut()
            .map(|outside| &mut outside.elements[index].found);
        if let Some(Err(kind)) = lacking.filter(|k| k.is_err_and(|kind| expected.is_a(kind))) {
            *kind = expected;
        }
        true
    }

    /// The target of a relationship, also in the library.
    pub(super) fn target_of(&self, id: Id) -> Option<Id> {
        if let Some(node) = self.record(id) {
            return node.elements(Field::Target).next();
        }
        let (library, h) = self.outside(id)?;
        let target = library.node(h).target?;
        let id = library.stored_identity(target).ok()?;
        self.find(&id.to_string())
    }

    /// The first implied relationship is the first record of a completion.
    pub(super) fn note_implied(&mut self, fields: &Object<'_>) -> Result<()> {
        if let Some(outside) = self.outside.as_mut().filter(|o| !o.generated) {
            let flag = fields.get(Field::IsImplied.name());
            outside.generated = flag.map(Site::parse::<bool>).transpose()? == Some(true);
        }
        Ok(())
    }

    /// Find an element in the library that no record has. A changed library
    /// can have another element with the identity of one without a qualified
    /// name. That one has another description.
    pub(super) fn enter(
        &mut self,
        value: Site<'_>,
        identity: &str,
        description: Option<String>,
    ) -> Result<Id> {
        let Some(outside) = &mut self.outside else {
            return Err(value.error(format!(
                "unknown reference {identity}. A file that was saved without its library \
                 needs the library to be read"
            )));
        };
        let library = &outside.library;
        let same = |&h: &Handle| library.description(h) == Ok(description.clone());
        let found = outside.element(identity).filter(same);
        if found.is_none() && !outside.generated {
            let called = description.map(|text| format!(" called {text}"));
            return Err(value.error(format!(
                "the library has no element {identity}{}. Use the library that the model was \
                 saved with, or load the text of the model",
                called.unwrap_or_default()
            )));
        }
        let id =
            u32::try_from(self.ids.len()).map_err(|_| value.error("element count exceeded"))?;
        outside.elements.push(Named {
            found: found.ok_or(Kind::Element),
            description,
        });
        let identity = std::sync::Arc::<str>::from(identity);
        self.index.insert(identity.clone(), Id(id));
        self.ids.push(identity);
        Ok(Id(id))
    }

    /// Keep the first records and what they say about each other and about the
    /// library. The Ids of the library elements follow them.
    pub(crate) fn truncate(&mut self, count: usize) {
        let records = self.model.nodes.len();
        let mut names = self.ids.split_off(records).into_iter();
        self.ids.truncate(count);
        let mut moved = Vec::new();
        if let Some(outside) = &mut self.outside {
            outside.elements.retain(|e| {
                let name = names.next().filter(|_| e.found.is_ok());
                moved.push(name.as_ref().map(|_| Id(self.ids.len() as u32)));
                self.ids.extend(name);
                e.found.is_ok()
            });
        }
        let place = |id: &mut Id| {
            let to = match (id.0 as usize).checked_sub(records) {
                Some(outside) => moved.get(outside).copied().flatten(),
                None => Some(*id).filter(|id| (id.0 as usize) < count),
            };
            *id = to.unwrap_or(*id);
            to.is_some()
        };
        self.model.nodes.truncate(count);
        self.related.truncate(count);
        self.library.truncate(count);
        for node in &mut self.model.nodes {
            node.values.retain_mut(|a| match &mut a.value {
                Value::Element(id) | Value::Projected(id) => place(id),
                _ => true,
            });
        }
        let references = &mut self.model.references;
        references.retain(|r| (r.owner.0 as usize) < count);
        self.places.truncate(references.len());
        for reference in &mut self.places {
            if let Place::At(id) = reference {
                place(id);
            }
        }
        self.index.retain(|_, id| place(id));
    }
}
