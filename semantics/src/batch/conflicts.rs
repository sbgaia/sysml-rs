//! Explain after binding why a name has no target. Never supply a binding
//! by picking a declaration.
use super::{Batch, Field, Site};
use crate::builder::SourceSpan;
use crate::lookup::Search;
use crate::{Error, Handle, Kind, Result};
use std::collections::{BTreeMap, HashSet};
use std::fmt;

mod elsewhere;
mod reasons;
use elsewhere::Declared;
use reasons::{quoted, Suppliers};

/// Why a name has no target, although it is not misspelled. It is declared
/// more than once, it names an element of another kind, it is a redefined
/// feature that the generals of its owning type do not supply, or something
/// that is missing itself leaves it open.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ImportConflict {
    /// Namespace that lacks a general, an import or the name itself, or the
    /// one in which the search ended undecided. Empty for root elements.
    pub scope: String,
    /// The missing name that comes first and leaves this one open, as an index
    /// in [Batch::references]. None if this name is to be corrected itself.
    /// With an index the name is undecided and no error of its own.
    pub waits_for: Option<usize>,
    /// The name waits for another one, but no element of the model or its
    /// libraries has it. So it can be a mistake of its own.
    pub nowhere: bool,
    /// The package whose import would supply the name.
    pub package: Option<String>,
    message: String,
}

impl fmt::Display for ImportConflict {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl Batch {
    /// Lexical references without a target, paired with their indices in
    /// [Batch::references]. Rebind after edits before requesting this report.
    /// An element that an edit took out of the model does not count.
    /// The omitted source of a transition repeats the name of `first` and is
    /// left out while that name is reported.
    ///
    /// ```
    /// use sysml_semantics::batch::Batch;
    /// let text = "package Garage { part def Tire; part front : Tire; part rear : Missing; }";
    /// let model = Batch::parse("garage.sysml", text)?;
    /// let (index, site) = model.unbound_references()?.next().unwrap();
    /// assert_eq!(index, 1);
    /// assert_eq!(site.text, "Missing");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn unbound_references(&self) -> Result<impl Iterator<Item = (usize, &Site)>> {
        self.require_bound()?;
        Ok(self
            .sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s.target.is_none() && !self.repeats_first(s))
            .filter(|(_, s)| self.is_in_model(s.owner)))
    }

    /// Whether the base type of the standard library is among the libraries of
    /// this model. Without it nothing has its implied types.
    pub fn has_standard_library(&self) -> Result<bool> {
        Ok(self.standard_target(&["Base", "Anything"])?.is_some())
    }

    /// The first name of an unresolved path or import, if it is no root element.
    /// Without the standard library it can be one of its packages. None also if
    /// the reasons, those of the reference, name an element elsewhere.
    pub fn absent_package(
        &self,
        reference: usize,
        reasons: &[ImportConflict],
    ) -> Result<Option<&str>> {
        let site = &self.sites[reference];
        let Some((head, tail)) = site.path.parts.split_first() else {
            return Ok(None);
        };
        let is_path = !tail.is_empty() || site.field == Field::ImportedNamespace;
        let elsewhere = reasons.iter().any(|reason| !reason.scope.is_empty());
        // Ambiguous roots are present even when lookup cannot select a target.
        if !is_path || elsewhere || self.roots.contains_key(head) {
            return Ok(None);
        }
        Ok(Some(head))
    }

    fn repeats_first(&self, site: &Site) -> bool {
        let written = |h| self.span(h).is_ok_and(|span| span.is_some());
        let file = |h| self.location(h).ok().map(|(file, _)| file);
        self.kind(site.owner) == Ok(Kind::Membership)
            && site.span != SourceSpan::ABSENT
            && !written(site.owner)
            && self.sites.iter().any(|other| {
                other.target.is_none()
                    && other.span == site.span
                    && written(other.owner)
                    && file(other.owner) == file(site.owner)
            })
    }

    /// Proven reasons, keyed by index in [Batch::references]. A name of the
    /// reference belongs to more than one root element, the element found is
    /// of another kind, a redefined feature is not looked up where it is
    /// declared, a part of a qualified name is missing, the lookup could not
    /// be decided, or the name is missing here and an element elsewhere has
    /// it. No report means that the name is missing.
    pub fn reference_conflicts(&self) -> Result<BTreeMap<usize, Vec<ImportConflict>>> {
        let first = |site: &Site| site.path.parts.first().cloned();
        let mut declared = Declared::default();
        for (_, site) in self.unbound_references()? {
            site.path.parts.first().inspect(|name| declared.want(name));
        }
        if declared.is_empty() {
            return Ok(BTreeMap::new());
        }
        // A name of fewer than two members is missing. Do not search again.
        let mut filtered = HashSet::new();
        for (slot, node) in self.session.store.nodes().iter().enumerate() {
            if node.kind == Kind::ElementFilterMembership {
                filtered.extend(node.parent);
            }
            if node.kind.is_a(Kind::Membership) {
                for name in self.session.member_names(node, node.target)? {
                    let member = self.session.store.at(slot)?;
                    // What an edit removed is nowhere.
                    if declared.may_want(name) && self.is_in_model(member) {
                        declared.add(name, node.target);
                    }
                }
            }
        }
        let mut result = BTreeMap::new();
        let _index = self.session.index_names();
        let suppliers = self.suppliers(filtered)?;
        // The search can depend on something else that is not known.
        fn known<T: Default>(answer: Result<T>) -> Result<T> {
            match answer {
                Err(Error::Pending | Error::Cycle | Error::Missing) => Ok(T::default()),
                answer => answer,
            }
        }
        for (index, site) in self.unbound_references()? {
            let count = first(site).map_or(0, |name| declared.count(&name));
            let mut conflicts: Vec<_> = Vec::new();
            if count > 1 {
                conflicts = known(self.root_conflict(site))?.into_iter().collect();
            }
            if conflicts.is_empty() && site.field == Field::RedefinedFeature {
                conflicts.extend(known(self.redefinition_conflict(site, &suppliers))?);
            }
            if conflicts.is_empty() {
                let reason = self.unbound_reason(site, &suppliers);
                let certain = reason.as_ref().is_ok_and(Vec::is_empty);
                conflicts.extend(known(reason)?);
                if certain {
                    conflicts.extend(known(self.found_elsewhere(site, &mut declared))?);
                }
            }
            if !conflicts.is_empty() {
                result.insert(index, conflicts);
            }
        }
        first_causes(&mut result);
        for (&index, conflicts) in &mut result {
            let Some(name) = first(&self.sites[index]).filter(|name| declared.count(name) == 0)
            else {
                continue;
            };
            for conflict in conflicts {
                let cause = conflict.waits_for.map(|cause| first(&self.sites[cause]));
                conflict.nowhere = cause.is_some_and(|cause| cause.as_ref() != Some(&name));
            }
        }
        Ok(result)
    }

    // A redefined feature is looked up in the generals of its owning type and
    // nowhere else (KerML 8.2.3.5.1).
    fn redefinition_conflict(
        &self,
        site: &Site,
        suppliers: &Suppliers<'_>,
    ) -> Result<Option<ImportConflict>> {
        let Some(feature) = self.parent(site.owner)? else {
            return Ok(None);
        };
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(None);
        };
        if site.path.global || self.argument_scope(site.owner)?.is_some() {
            return Ok(None);
        }
        let names = self.current_names()?;
        let explain = |scope: Handle, message, waits_for: Option<usize>| -> Result<_> {
            Ok(Some(ImportConflict {
                waits_for,
                nowhere: false,
                package: None,
                scope: names.qualified_name(scope)?.unwrap_or_default(),
                message,
            }))
        };
        let [qualifiers @ .., name] = site.path.parts.as_slice() else {
            return Ok(None);
        };
        // Any general of a general can supply a single name. A qualifier is
        // also found past a missing one, unless it is the direct general.
        let mut todo = vec![owner];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if let Some(&(index, missing)) = suppliers.generals.get(&h) {
                let message = format!(
                    "Cannot resolve {} yet. The unresolved {} could supply it.",
                    quoted(&site.text),
                    missing.supplier()
                );
                return explain(h, message, Some(index));
            }
            if qualifiers.is_empty() && seen.insert(h) {
                todo.extend(self.session.inheritance_generals(h)?);
            }
        }
        if self.kind(owner)? == Kind::FlowEnd {
            return Ok(None);
        }
        // Otherwise the name leads to a feature of some other type.
        let Some((head, tail)) = qualifiers.split_first() else {
            return Ok(None);
        };
        let generals = self.redefinition_generals(owner)?;
        let next = self.parent(owner)?;
        let outward = self.search_outward(feature, next, head, Some(feature))?;
        // The generals decide first what the qualifier means.
        let mut other = false;
        for &general in &generals {
            let found = self.name_from_general(general, head, feature, owner, |_| ())?;
            other |= found.is_some_and(|found| outward.is_none_or(|o| o.0 != found.0));
        }
        let missing = |part, scope| {
            if other {
                return Ok(None);
            }
            Ok(self.missing_part(site, part, scope, suppliers)?.pop())
        };
        let Some(mut found) = outward else {
            return missing(0, None);
        };
        let mut general = found.0;
        for (before, part) in tail.iter().chain([name]).enumerate() {
            general = found.0;
            match self.qualify(found, std::slice::from_ref(part), None)? {
                Some(next) => found = next,
                None => return missing(before + 1, Some(general)),
            }
        }
        if !self.kind(general)?.is_a(Kind::Type) || generals.contains(&general) {
            return Ok(None);
        }
        let place = names.qualified_name(owner)?;
        let place = place.as_deref().unwrap_or("its owner");
        let general = names.qualified_name(general)?;
        let general = general.as_deref().unwrap_or(head);
        explain(
            owner,
            format!(
                "The redefined feature {} is looked up in the generals of {place}, and \
                 {general} is none of them.",
                quoted(&site.text)
            ),
            None,
        )
    }

    // Repeat the search for the first name. If it reaches the global namespace,
    // several root elements can have the name.
    fn root_conflict(&self, site: &Site) -> Result<Option<ImportConflict>> {
        let (name, tail) = site.path.parts.split_first().ok_or(Error::Missing)?;
        if self.chain_receiver(site)?.is_some()
            || (site.field == Field::RedefinedFeature && tail.is_empty())
        {
            // This name is no lexical one.
            return Ok(None);
        }
        let edge = self.context_edge(site)?;
        let mut excluded = self.named_by_edge(edge, name)?;
        let mut next = match self.parent(edge)? {
            Some(subject) if !site.path.global => self.lexical_start(self.kind(edge)?, subject)?,
            _ => None,
        };
        while let Some(scope) = self.next_scope(&mut next, &mut excluded)? {
            match self.local_except(scope, name, Search::Lexical, excluded) {
                // The members of a root namespace are the root elements.
                Err(Error::Pending) if self.parent(scope)?.is_none() => break,
                found => {
                    if found?.is_some() {
                        return Ok(None);
                    }
                }
            }
        }
        let Some(members) = self.roots.get(name) else {
            return Ok(None);
        };
        // The same members as in the search of the global namespace.
        let models = if self.has_library && self.in_library_source(site.owner)? {
            &[][..]
        } else {
            &members.model
        };
        let mut files = Vec::new();
        let mut count = 0;
        for &member in members.library.iter().chain(models) {
            let target = self.session.store.get(member)?.target;
            if target.is_none() || target != excluded {
                files.push(self.path_of(member)?);
                count += 1;
            }
        }
        if count < 2 {
            return Ok(None);
        }
        files.dedup();
        Ok(Some(ImportConflict {
            scope: String::new(),
            waits_for: None,
            nowhere: false,
            package: None,
            message: format!(
                "The name '{name}' is ambiguous: {count} root elements have it, in {}. \
                 Rename all but one.",
                files.join(" and ")
            ),
        }))
    }

    fn path_of(&self, h: Handle) -> Result<String> {
        let file = self.containing_document(h)?.ok_or(Error::Missing)?;
        Ok(self.documents[file].source.path.display().to_string())
    }
}

// Follow each missing name to the one that comes first. If names wait for each
// other in a circle, the first of them in the text is the one to correct.
fn first_causes(conflicts: &mut BTreeMap<usize, Vec<ImportConflict>>) {
    let cause = |(&index, found): (&usize, &Vec<ImportConflict>)| {
        Some((index, found.iter().find_map(|c| c.waits_for)?))
    };
    let mut causes: BTreeMap<_, _> = conflicts.iter().filter_map(cause).collect();
    for &index in conflicts.keys() {
        let mut seen = HashSet::new();
        let mut at = index;
        while let Some(&next) = causes.get(&at).filter(|&&next| seen.insert(next)) {
            at = next;
        }
        if seen.contains(&index) {
            causes.remove(&index);
        }
    }
    for (index, found) in conflicts {
        let mut first = causes.get(index);
        while let Some(next) = first.and_then(|cause| causes.get(cause)) {
            first = Some(next);
        }
        for conflict in found {
            conflict.waits_for = first.copied();
        }
    }
}

#[test]
fn ambiguous_root_is_present() {
    use crate::sources::{prepare_buffers, SourceRole};
    let records = prepare_buffers(
        &[
            ("one.sysml", "package Supply { part def Cell; }"),
            ("two.sysml", "package Supply {}"),
            (
                "app.sysml",
                "package Flight { part main : Supply::Cell; part spare : Missing::Cell; }",
            ),
        ],
        SourceRole::Model,
        1,
    )
    .unwrap();
    let model = Batch::from_prepared(records).unwrap();
    let conflicts = model.reference_conflicts().unwrap();
    let missing: Vec<_> = model
        .unbound_references()
        .unwrap()
        .map(|(i, site)| {
            let reasons = conflicts.get(&i).map_or(&[][..], Vec::as_slice);
            (
                site.text.as_str(),
                model.absent_package(i, reasons).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        missing,
        [("Supply::Cell", None), ("Missing::Cell", Some("Missing"))]
    );
}
