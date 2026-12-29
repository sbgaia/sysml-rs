//! Where the model or its libraries have an element with a missing name, or
//! with one that differs in upper and lower case.
use super::reasons::quoted;
use super::{Batch, Field, ImportConflict, Site};
use crate::batch::SitePath;
use crate::{Handle, Kind, Result};
use std::collections::{HashMap, HashSet};

/// What the memberships of the model and its libraries have for each name
/// that has no target.
#[derive(Default)]
pub(super) struct Declared {
    members: HashMap<String, Vec<Option<Handle>>>,
    // By the name in lower case, how it is spelled elsewhere.
    spellings: HashMap<String, Vec<String>>,
    lengths: HashSet<usize>,
    // The answers for a name, by the kind that is needed.
    places: HashMap<String, Vec<(Kind, Places)>>,
}

/// The elements with a name whose full names lead to them.
#[derive(Default)]
struct Places {
    first: Option<(String, Handle)>,
    count: usize,
}

impl Declared {
    pub(super) fn want(&mut self, name: &str) {
        self.members.entry(name.to_owned()).or_default();
        self.spellings.entry(name.to_ascii_lowercase()).or_default();
        self.lengths.insert(name.len());
    }

    pub(super) fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub(super) fn may_want(&self, name: &str) -> bool {
        self.lengths.contains(&name.len())
    }

    pub(super) fn add(&mut self, name: &str, target: Option<Handle>) {
        if let Some(members) = self.members.get_mut(name) {
            members.push(target);
        } else if let Some(found) = self.spellings.get_mut(&name.to_ascii_lowercase()) {
            if !found.iter().any(|other| other == name) {
                found.push(name.to_owned());
            }
        }
    }

    pub(super) fn count(&self, name: &str) -> usize {
        self.members.get(name).map_or(0, Vec::len)
    }
}

impl Batch {
    /// Only what works at the site if it is written there. The caller knows
    /// that the name is missing.
    pub(super) fn found_elsewhere(
        &self,
        site: &Site,
        declared: &mut Declared,
    ) -> Result<Option<ImportConflict>> {
        let [name] = site.path.parts.as_slice() else {
            return Ok(None);
        };
        if site.path.global
            || site.field == Field::RedefinedFeature
            || self.chain_receiver(site)?.is_some()
        {
            return Ok(None);
        }
        let subject = self.parent(site.owner)?;
        let instance = match subject {
            Some(h) => self.kind(h)?.is_a(Kind::InstantiationExpression),
            None => false,
        };
        let expected = match site.expected {
            // What an invocation or a constructor names.
            Kind::Element | Kind::Type if instance => Kind::Classifier,
            Kind::ConjugatedPortDefinition => Kind::PortDefinition,
            // An alias can stand for anything, but most often this is a value.
            Kind::Element => Kind::Feature,
            // A usage is a type too, but a typing asks for a definition.
            Kind::Type if site.field == Field::Type => Kind::Classifier,
            expected => expected,
        };
        let known = declared.places.entry(name.clone()).or_default();
        let at = match known.iter().position(|(kind, _)| *kind == expected) {
            Some(at) => at,
            None => {
                let members = declared.members.get(name).map_or(&[][..], Vec::as_slice);
                known.push((expected, self.places(members, expected)?));
                known.len() - 1
            }
        };
        let Places { first, count } = &known[at].1;
        let owner = first.as_ref().and_then(|(_, h)| self.structural_owner(*h));
        let package = match owner {
            Some(owner) if *count == 1 && self.kind(owner)?.is_a(Kind::Package) => {
                self.current_names()?.qualified_name(owner)?
            }
            _ => None,
        };
        let quoted_name = quoted(name);
        let message = match first {
            None => {
                let Some(other) = self.other_case(
                    site,
                    &declared.spellings[&name.to_ascii_lowercase()],
                    expected,
                )?
                else {
                    return Ok(None);
                };
                format!(
                    "{quoted_name} was not found, but {} is here.",
                    quoted(other)
                )
            }
            Some((path, _)) if *count == 1 => {
                format!("{quoted_name} was not found here. Import {path}, or write this full name.")
            }
            Some((path, _)) => format!(
                "{quoted_name} was not found here. Import {path}, or write this full name. \
                 {} more with this name elsewhere.",
                count - 1
            ),
        };
        Ok(Some(ImportConflict {
            message,
            scope: String::new(),
            waits_for: None,
            nowhere: false,
            package,
        }))
    }

    fn places(&self, members: &[Option<Handle>], expected: Kind) -> Result<Places> {
        let names = self.current_names()?;
        let mut places = Places::default();
        let mut seen = HashSet::new();
        for &h in members.iter().flatten() {
            let kind = self.kind(h)?;
            // A feature of a type needs an object, not only its full name.
            if !kind.is_a(expected) || kind.is_a(Kind::Feature) && self.owning_type(h)?.is_some() {
                continue;
            }
            let Some(path) = names.qualified_name(h)? else {
                continue;
            };
            let found = matches!(self.resolve_global(&path), Ok(Some((found, _))) if found == h);
            if found && seen.insert(h) {
                places.count += 1;
                places.first.get_or_insert((path, h));
            }
        }
        Ok(places)
    }

    // The first of these spellings that is found at the site.
    fn other_case<'a>(
        &self,
        site: &Site,
        spellings: &'a [String],
        expected: Kind,
    ) -> Result<Option<&'a str>> {
        for other in spellings {
            let path = SitePath {
                parts: vec![other.clone()],
                global: false,
            };
            let respelled = Site {
                path: path.into(),
                ..site.clone()
            };
            if let Ok(Some((found, _))) = self.lookup(&respelled) {
                if self.kind(found)?.is_a(expected) {
                    return Ok(Some(other));
                }
            }
        }
        Ok(None)
    }
}
