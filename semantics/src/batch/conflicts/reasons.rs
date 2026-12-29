//! What is known of a name that has no target although nothing collides. An
//! element has it but is of the wrong kind, the search ended undecided, or
//! something that is missing itself could supply it.
use super::super::reference_route;
use super::{Batch, Field, ImportConflict, Site};
use crate::library_ids::append_name;
use crate::lookup::Search;
use crate::{Error, Gate, Handle, Kind, Result};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// An unresolved name with its index in [Batch::references].
pub(super) type Missing<'a> = (usize, &'a Site);

/// What the unresolved names leave open.
#[derive(Default)]
pub(super) struct Suppliers<'a> {
    pub generals: HashMap<Handle, Missing<'a>>,
    imports: HashMap<Handle, Vec<Missing<'a>>>,
    // Each unresolved name by the owner of its site.
    open: HashMap<Handle, Vec<Missing<'a>>>,
    // Packages with an undecided filter, and the first name it waits for.
    filters: HashMap<Handle, Option<Missing<'a>>>,
    // The first site of each name that is looked up from its place outwards.
    names: HashMap<&'a [String], usize>,
    // The names that each element states, for a search that ended without a reason.
    stated: HashMap<Handle, usize>,
    // For each namespace those that it has members of and that lack a general
    // or an import, the nearest first.
    lacking: RefCell<HashMap<Handle, Rc<[Handle]>>>,
}

fn before_it((index, site): Missing<'_>) -> (String, usize) {
    let cause = format!("{} before it has no target", quoted(&site.text));
    (cause, index)
}

// How the search for one name in one namespace ended.
enum Stop {
    Found((Handle, Handle)),
    Absent,
    Open(Option<(String, usize)>),
}

/// A name in quotes, unless it has its own.
pub(super) fn quoted(text: &str) -> Cow<'_, str> {
    if text.contains('\'') {
        text.into()
    } else {
        format!("'{text}'").into()
    }
}

fn with_article(kind: Kind) -> String {
    let name = kind.name();
    let article = if name.starts_with(['A', 'E', 'I', 'O']) {
        "an"
    } else {
        "a"
    };
    format!("{article} {name}")
}

impl Batch {
    /// `filtered` are the packages and views that have filters.
    pub(super) fn suppliers(&self, filtered: HashSet<Handle>) -> Result<Suppliers<'_>> {
        let mut suppliers = Suppliers {
            filters: self.undecided_filters(filtered)?,
            stated: self.missing_names()?,
            ..Suppliers::default()
        };
        for (index, site) in self.unbound_references()? {
            let missing = (index, site);
            suppliers.open.entry(site.owner).or_default().push(missing);
            if site.field != Field::RedefinedFeature && self.chain_receiver(site) == Ok(None) {
                suppliers.names.entry(&site.path.parts).or_insert(index);
            }
            if matches!(
                site.field,
                Field::ImportedMembership | Field::ImportedNamespace
            ) {
                if let Some(h) = self.import_namespace(site.owner) {
                    suppliers.imports.entry(h).or_default().push(missing);
                }
            }
            for h in self.types_left_open(site.owner)? {
                suppliers.generals.entry(h).or_insert(missing);
            }
        }
        Ok(suppliers)
    }

    fn undecided_filters(
        &self,
        filtered: HashSet<Handle>,
    ) -> Result<HashMap<Handle, Option<Missing<'_>>>> {
        let mut filters = HashMap::new();
        for package in filtered {
            if self.import_condition(package)? == Some(Gate::Pending) {
                filters.insert(package, None);
            }
        }
        if filters.is_empty() {
            return Ok(filters);
        }
        let sites = self.sites.iter().enumerate();
        let open = sites.filter(|(_, site)| site.target.is_none());
        let passed = self
            .sites
            .iter()
            .filter_map(|site| Some((site.owner, *self.passed.get(&site.owner)?)));
        let passed = passed.map(|(owner, index)| (owner, (index, &self.sites[index])));
        for (mut h, missing) in open.map(|m| (m.1.owner, m)).chain(passed) {
            while let Some(parent) = self.parent(h)? {
                if self.kind(h)? == Kind::ElementFilterMembership {
                    if let Some(name @ None) = filters.get_mut(&parent) {
                        *name = Some(missing);
                    }
                    break;
                }
                h = parent;
            }
        }
        Ok(filters)
    }

    /// Empty if the name is missing for certain.
    pub(super) fn unbound_reason(
        &self,
        site: &Site,
        suppliers: &Suppliers<'_>,
    ) -> Result<Vec<ImportConflict>> {
        let open = match self.lookup(site) {
            Ok(Some(pair)) => return self.refusal(site, pair, suppliers),
            Ok(None) => false,
            Err(Error::Pending | Error::Cycle | Error::Missing) => true,
            Err(error) => return Err(error),
        };
        let reason = self.stopped_search(site, !open, suppliers)?;
        if !reason.is_empty() || !open {
            return Ok(reason);
        }
        self.undecided(site, None, None, suppliers)
    }

    // The search found an element that this reference cannot have.
    fn refusal(
        &self,
        site: &Site,
        (element, member): (Handle, Handle),
        suppliers: &Suppliers<'_>,
    ) -> Result<Vec<ImportConflict>> {
        let route =
            reference_route(self.kind(site.owner)?, site.field).ok_or(Error::Unsupported)?;
        let value = if route.membership { member } else { element };
        let kind = self.kind(value)?;
        let expected = [route.expected, route.write_kind]
            .into_iter()
            .find(|&expected| !kind.is_a(expected));
        let Some(expected) = expected else {
            // One of several names in a list keeps those behind it open.
            let open = suppliers.open.get(&site.owner).filter(|_| route.many);
            let before = open
                .into_iter()
                .flatten()
                .find(|(_, other)| other.field == site.field && other.position < site.position);
            let cause = before.map(|&missing| before_it(missing));
            return self.undecided(site, None, cause, suppliers);
        };
        let expected = match expected {
            Kind::ConjugatedPortDefinition => Kind::PortDefinition,
            expected => expected,
        };
        let names = self.current_names()?;
        let path = names.qualified_name(element)?;
        // A dot leads to a feature of a feature.
        let dotted = kind.is_a(Kind::Package) && site.field == Field::ChainingFeature;
        let advice = if dotted {
            " Write '::' after it, not '.'."
        } else {
            ""
        };
        let found = match path.filter(|path| *path != site.text) {
            Some(path) => format!("the {} {path}", kind.name()),
            None => with_article(kind),
        };
        Ok(vec![ImportConflict {
            message: format!(
                "{} is {found}, but {} is needed here.{advice}",
                quoted(&site.text),
                with_article(expected),
            ),
            scope: String::new(),
            waits_for: None,
            nowhere: false,
            package: None,
        }])
    }

    // Without a cause look for a missing name in the types around the site.
    fn undecided(
        &self,
        site: &Site,
        scope: Option<Handle>,
        cause: Option<(String, usize)>,
        suppliers: &Suppliers<'_>,
    ) -> Result<Vec<ImportConflict>> {
        let cause = match cause {
            Some(cause) => Some(cause),
            None => {
                let around = self.missing_around(site.owner, &suppliers.stated, Some(site))?;
                around.map(|index| {
                    let name = quoted(&self.sites[index].text);
                    (format!("{name} has no target"), index)
                })
            }
        };
        let (cause, waits_for) = match cause {
            Some((cause, index)) => (format!(": {cause}"), Some(index)),
            None => (String::new(), None),
        };
        Ok(vec![ImportConflict {
            message: format!("{} could not be decided{cause}.", quoted(&site.text)),
            scope: self.scope_name(scope)?,
            waits_for,
            nowhere: false,
            package: None,
        }])
    }

    fn scope_name(&self, scope: Option<Handle>) -> Result<String> {
        let name = scope.map(|h| self.current_names()?.qualified_name(h));
        Ok(name.transpose()?.flatten().unwrap_or_default())
    }

    /// The part of a qualified name that is missing for certain. `scope` is
    /// what the parts before it name.
    pub(super) fn missing_part(
        &self,
        site: &Site,
        part: usize,
        scope: Option<Handle>,
        suppliers: &Suppliers<'_>,
    ) -> Result<Vec<ImportConflict>> {
        let parts = &site.path.parts;
        if parts.len() < 2 {
            return Ok(Vec::new());
        }
        let name = quoted(&parts[part]);
        let place = self.scope_name(scope)?;
        let message = match scope {
            None => {
                // The text of the site can have notes and line breaks.
                let mut path = String::new();
                parts.iter().for_each(|part| append_name(&mut path, part));
                format!("{name} in {} was not found.", quoted(&path))
            }
            Some(h) => match self.local_except(h, &parts[part], Search::Lexical, None) {
                Ok(Some(_)) => format!("{name} is in {place}, but it is not public there."),
                _ => format!("{name} was not found in {place}."),
            },
        };
        Ok(vec![ImportConflict {
            message,
            scope: place,
            waits_for: suppliers.names.get(&parts[..=part]).copied(),
            nowhere: false,
            package: None,
        }])
    }

    // Repeat the search name by name, to see where and why it ended.
    fn stopped_search(
        &self,
        site: &Site,
        certain: bool,
        suppliers: &Suppliers<'_>,
    ) -> Result<Vec<ImportConflict>> {
        let (head, tail) = site.path.parts.split_first().ok_or(Error::Missing)?;
        let mut found = if site.path.global {
            self.global(Some(site.owner), head).ok().flatten()
        } else {
            match self.chain_receiver(site) {
                Err(Error::Pending | Error::Cycle | Error::Missing) => {
                    let cause = self.name_before(site, suppliers)?.map(before_it);
                    return self.undecided(site, None, cause, suppliers);
                }
                Err(error) => return Err(error),
                Ok(Some(receiver)) => {
                    match self.stop(receiver, head, Search::Visible, None, suppliers)? {
                        Stop::Found(pair) => Some(pair),
                        Stop::Absent => return self.supplied(site, receiver, head, suppliers),
                        Stop::Open(cause) => {
                            return self.undecided(site, Some(receiver), cause, suppliers)
                        }
                    }
                }
                Ok(None) => {
                    // The generals of the owning type were searched instead.
                    if site.field == Field::RedefinedFeature {
                        return Ok(Vec::new());
                    }
                    let edge = self.context_edge(site)?;
                    let mut excluded = self.named_by_edge(edge, head)?;
                    let mut next = match self.parent(edge)? {
                        Some(subject) => self.lexical_start(self.kind(edge)?, subject)?,
                        None => None,
                    };
                    let mut found = None;
                    let mut supplied = Vec::new();
                    while let Some(scope) = self.next_scope(&mut next, &mut excluded)? {
                        match self.stop(scope, head, Search::Lexical, excluded, suppliers)? {
                            Stop::Found(pair) => {
                                found = Some(pair);
                                break;
                            }
                            Stop::Open(cause) => {
                                return self.undecided(site, Some(scope), cause, suppliers)
                            }
                            Stop::Absent if supplied.is_empty() => {
                                supplied = self.supplied(site, scope, head, suppliers)?;
                            }
                            Stop::Absent => (),
                        }
                    }
                    if found.is_none() {
                        found = self.global_except(Some(site.owner), head, excluded)?;
                    }
                    if !supplied.is_empty() && found.is_none() {
                        return Ok(supplied);
                    }
                    found
                }
            }
        };
        if found.is_none() && certain {
            return self.missing_part(site, 0, None, suppliers);
        }
        let alias = (site.field == Field::MemberElement).then_some(site.owner);
        for (before, key) in tail.iter().enumerate() {
            let Some((scope, _)) = found else { break };
            if !self.kind(scope)?.is_a(Kind::Namespace) {
                break;
            }
            let search = self.qualification_search(Some(site));
            let stop = self.stop(scope, key, search, alias, suppliers)?;
            if let Stop::Found(pair) = stop {
                found = Some(pair);
                continue;
            }
            return match stop {
                Stop::Open(cause) => self.undecided(site, Some(scope), cause, suppliers),
                _ => {
                    let supplied = self.supplied(site, scope, key, suppliers)?;
                    if supplied.is_empty() && certain {
                        return self.missing_part(site, before + 1, Some(scope), suppliers);
                    }
                    Ok(supplied)
                }
            };
        }
        Ok(Vec::new())
    }

    fn stop(
        &self,
        scope: Handle,
        key: &str,
        search: Search,
        excluded: Option<Handle>,
        suppliers: &Suppliers<'_>,
    ) -> Result<Stop> {
        match self.local_except(scope, key, search, excluded) {
            Ok(Some(pair)) => return Ok(Stop::Found(pair)),
            Ok(_) => return Ok(Stop::Absent),
            Err(Error::Pending | Error::Cycle | Error::Missing) => (),
            Err(error) => return Err(error),
        }
        let public = search == Search::Visible;
        let session = &self.session;
        let mut rows = session.rows_except(scope, key, public, Some(self), excluded)?;
        rows.retain(|row| row.gate != Gate::No && row.names.contains(&key));
        let alias = rows
            .iter()
            .find_map(|row| suppliers.open.get(&row.dependency?)?.first());
        if let Some(&(index, site)) = alias {
            let cause = format!(
                "the alias '{key}' stands for {}, which has no target",
                quoted(&site.text)
            );
            return Ok(Stop::Open(Some((cause, index))));
        }
        // A feature without a name of its own is named by what it refers to.
        for feature in rows.iter().filter_map(|row| row.target) {
            let edges = self.related_children(feature, false).flat_map(|edge| {
                // Of a path the last name counts.
                let path = self.related_children(edge, true);
                std::iter::once(edge).chain(path.flat_map(|h| self.related_children(h, false)))
            });
            for edge in edges {
                let mut missing = suppliers.open.get(&edge).into_iter().flatten();
                if let Some((index, site)) =
                    missing.find(|(_, s)| s.path.parts.last().is_some_and(|p| p == key))
                {
                    let cause = format!("{} has no target", quoted(&site.text));
                    return Ok(Stop::Open(Some((cause, *index))));
                }
            }
        }
        // A filtered import keeps its filter in a package of its own.
        let imports = session.scope_for(scope).map_or(&[][..], |s| &s.imports);
        let mut near = std::iter::once(scope).chain(imports.iter().map(|i| i.source));
        let filtered = rows.iter().any(|row| row.gate == Gate::Pending);
        let filter = near.find_map(|h| suppliers.filters.get(&h));
        if let Some(name) = filter.filter(|_| filtered) {
            let place = match self.scope_name(Some(scope))? {
                place if place.is_empty() => place,
                place => format!(" of {place}"),
            };
            return Ok(Stop::Open(name.map(|(index, site)| {
                let cause = if site.text == key {
                    format!("a filter{place} needs it")
                } else {
                    format!("a filter{place} waits for {}", quoted(&site.text))
                };
                (cause, index)
            })));
        }
        Ok(Stop::Open(None))
    }

    // An unresolved general or import of this namespace, or of one whose
    // members it has.
    fn supplied(
        &self,
        site: &Site,
        scope: Handle,
        key: &str,
        suppliers: &Suppliers<'_>,
    ) -> Result<Vec<ImportConflict>> {
        let imports = !matches!(
            site.field,
            Field::ImportedMembership | Field::ImportedNamespace
        );
        let known = suppliers.lacking.borrow().get(&scope).cloned();
        let lacking = match known {
            Some(lacking) => lacking,
            None => {
                let lacking = Rc::from(self.lacking_from(scope, suppliers)?);
                let mut all = suppliers.lacking.borrow_mut();
                all.entry(scope).or_insert(lacking).clone()
            }
        };
        for &h in lacking.iter() {
            let import = suppliers.imports.get(&h).filter(|_| imports);
            let mut import = import.into_iter().flatten();
            let import = import.find(|(_, other)| self.may_import(other, key));
            let Some(&(index, missing)) = suppliers.generals.get(&h).or(import) else {
                continue;
            };
            return Ok(vec![ImportConflict {
                message: format!(
                    "{} was not found, but the unresolved {} could supply it.",
                    quoted(&site.text),
                    missing.supplier()
                ),
                scope: self.scope_name(Some(h))?,
                waits_for: Some(index),
                nowhere: false,
                package: None,
            }]);
        }
        Ok(Vec::new())
    }

    fn lacking_from(&self, scope: Handle, suppliers: &Suppliers<'_>) -> Result<Vec<Handle>> {
        let mut lacking = Vec::new();
        let mut todo = std::collections::VecDeque::from([scope]);
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop_front() {
            if !seen.insert(h) {
                continue;
            }
            if suppliers.generals.contains_key(&h) || suppliers.imports.contains_key(&h) {
                lacking.push(h);
            }
            if self.kind(h)?.is_a(Kind::Type) {
                todo.extend(self.session.inheritance_generals(h)?);
            }
            let imports = self.session.scope_for(h).map_or(&[][..], |s| &s.imports);
            let wide = imports.iter().filter(|import| import.resolved.is_none());
            todo.extend(wide.map(|import| import.source));
        }
        Ok(lacking)
    }

    // The first name without a target before this one in a chain.
    fn name_before<'a>(
        &self,
        site: &Site,
        suppliers: &Suppliers<'a>,
    ) -> Result<Option<Missing<'a>>> {
        let open = |h| suppliers.open.get(&h)?.first().copied();
        let Some(mut parent) = self.parent(site.owner)? else {
            return Ok(None);
        };
        if site.field == Field::ChainingFeature {
            for &edge in self.children(parent)? {
                if edge == site.owner {
                    break;
                }
                if let Some(name) = open(edge) {
                    return Ok(Some(name));
                }
            }
            let expression = self.enclosing_element(parent)?;
            parent = expression.unwrap_or(parent);
        }
        if self.kind(parent)? == Kind::FeatureChainExpression {
            let mut inner = vec![self.first_argument(parent)?];
            while let Some(h) = inner.pop() {
                if let Some(name) = open(h) {
                    return Ok(Some(name));
                }
                inner.extend(self.children(h)?.iter().rev());
            }
        }
        Ok(None)
    }
}
