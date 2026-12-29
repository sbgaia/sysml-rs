//! Translate binding and validation results without changing the model.
mod places;
use super::{Finding, Related, Sources};
use places::Row;
use std::collections::HashMap;
use sysml_engine::batch::validation::{Code, Diagnostic, Severity};
use sysml_engine::batch::{Batch, ImportConflict, Site};
use sysml_engine::builder::SourceSpan;
use sysml_engine::sources::SourceRole;
use sysml_engine::{Handle, Kind, Result as EngineResult};

pub(super) fn collect(
    batch: &Batch,
    findings: &[Diagnostic],
    include_libraries: bool,
    all: bool,
    sources: Option<&mut Sources>,
    bytes: &mut [Vec<u8>],
) -> Result<Vec<Finding>, String> {
    let rows = report(batch, findings, include_libraries, all).map_err(|e| e.to_string())?;
    Ok(places::locate(batch, rows, sources, bytes))
}

fn report(
    batch: &Batch,
    checks: &[Diagnostic],
    libraries: bool,
    all: bool,
) -> EngineResult<Vec<Row>> {
    let conflicts = batch.reference_conflicts()?;
    let library = batch.has_standard_library()?;
    let mut missing = Vec::new();
    for (index, site) in batch.unbound_references()? {
        let (file, _) = batch.location(site.owner)?;
        if libraries || batch.documents()[file].source.role == SourceRole::Model {
            missing.push((file, index, site));
        }
    }
    missing.sort_by_key(|(file, _, site)| (*file, site.span.start));
    let mut rows = Vec::new();
    let mut types = HashMap::new();
    let mut causes = vec![None; checks.len()];
    let mut duplicate = vec![None; checks.len()];
    if !all {
        causes = batch.causes(checks)?;
    }
    // Both declarations have a finding. Link the second to the first and
    // show the first as its own diagnostic only with --all.
    let mut first = HashMap::new();
    for (i, d) in checks.iter().enumerate() {
        if d.is_wrong_type() {
            types.insert(d.element, i);
        }
        if d.code == Code::NamespaceDistinguishability && d.severity != Severity::Undecided {
            if let (Some(scope), Some(name)) = (
                batch.structural_owner(d.element),
                batch.declared_name(d.element)?,
            ) {
                if batch.declared_short_name(d.element)?.is_none() {
                    let j = *first
                        .entry((scope, name, batch.kind(d.element)?))
                        .or_insert(i);
                    if j != i {
                        duplicate[i] = Some((checks[j].element, "first declared here".into()));
                        if duplicate[j].is_none() {
                            duplicate[j] = Some((d.element, "also declared here".into()));
                            if !all {
                                causes[j] = Some(i);
                            }
                        }
                    }
                }
            }
        }
    }
    for (i, d) in checks.iter().enumerate() {
        rows.push(validation(batch, d, duplicate[i].take(), library)?);
    }
    // By reference index, the row representing the missing name. The
    // engine already flattens waits_for to the earliest missing reference.
    let mut by_site = HashMap::new();
    let mut repeats = HashMap::new();
    let mut waits = Vec::new();
    for (file, index, site) in missing {
        let reasons = conflicts.get(&index).map_or(&[][..], Vec::as_slice);
        let mut cause = None;
        if !all {
            if let Some(first) = reasons.iter().find_map(|r| r.waits_for) {
                waits.push((rows.len(), first));
            } else {
                if !types.is_empty() {
                    cause = batch
                        .redefining_type(index)?
                        .and_then(|id| types.get(&id).copied());
                }
                if cause.is_none() {
                    let key = (file, scope(batch, site), &site.text, site.expected, reasons);
                    let leader = *repeats.entry(key).or_insert(rows.len());
                    cause = (leader != rows.len()).then_some(leader);
                }
            }
        }
        by_site.insert(index, rows.len());
        causes.push(cause);
        rows.push(unresolved(batch, file, index, site, reasons, library)?);
    }
    if all {
        return Ok(rows);
    }
    for (row, first) in waits {
        causes[row] = by_site.get(&first).copied();
    }
    if !by_site.is_empty() {
        let open = checks
            .iter()
            .enumerate()
            .filter(|(_, d)| d.severity == Severity::Undecided);
        let (indices, elements): (Vec<_>, Vec<_>) = open.map(|(i, d)| (i, d.element)).unzip();
        for (i, missing) in indices
            .into_iter()
            .zip(batch.missing_references(&elements)?)
        {
            if let Some(&row) = missing.and_then(|m| by_site.get(&m)) {
                causes[i] = Some(row);
            }
        }
    }
    // The dependency order is check -> name -> repeated name -> wrong type.
    for cause in causes.iter().flatten() {
        let mut root = *cause;
        while let Some(parent) = causes[root] {
            root = parent;
        }
        rows[root].finding.blocked += 1;
    }
    Ok(rows
        .into_iter()
        .zip(causes)
        .filter_map(|(r, c)| c.is_none().then_some(r))
        .collect())
}

// A display path may include the very name that is duplicated. Walk only
// the enclosing declarations, without testing uniqueness among siblings.
fn context(batch: &Batch, mut id: Handle) -> Option<String> {
    let mut names = Vec::new();
    loop {
        if let Some(name) = batch.declared_name(id).ok()? {
            names.push(name);
            let Some(owner) = batch.structural_owner(id) else {
                break;
            };
            id = owner;
        } else if names.is_empty() {
            id = batch.parent(id).ok()??;
        } else {
            break;
        }
    }
    let mut path = String::new();
    for name in names.into_iter().rev() {
        sysml_engine::library_ids::append_name(&mut path, name);
    }
    Some(path)
}

fn validation(
    batch: &Batch,
    d: &Diagnostic,
    duplicate: Option<(Handle, String)>,
    library: bool,
) -> EngineResult<Row> {
    let severity = match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Undecided => "undecided",
    };
    let mut finding = Finding {
        severity,
        code: d.code.name().into(),
        message: d.message.clone(),
        element: context(batch, d.element),
        ..Finding::default()
    };
    let mut span = d.span;
    let mut declaration = duplicate.as_ref().map(|_| d.element);
    // An implicit element has no text. Anchor it at an enclosing declaration
    // only if that declaration was written in the reported document.
    if span.is_none() {
        let mut current = d.element;
        while let Some(parent) = batch.parent(current)? {
            current = parent;
            if batch.documents()[d.source].contains_slot(parent) {
                if let Some(place) = batch.span(parent)? {
                    span = Some(place);
                    declaration = Some(parent);
                    break;
                }
            }
        }
    }
    let mut related = duplicate;
    if related.is_some() {
        if let Some(name) = batch.declared_name(d.element)? {
            finding.message = format!("Duplicate member `{name}`.");
            finding.help = Some("Choose a distinct name for each member.".into());
        }
    } else if let Some(element) = &finding.element {
        finding.message = if d.span.is_none() {
            format!(
                "In `{element}` ({}): {}",
                batch.kind(d.element)?.name(),
                d.message
            )
        } else {
            format!("`{element}`: {}", d.message)
        };
    }
    if !library && d.rests_on_library() && finding.help.is_none() {
        finding.help =
            Some("Load the standard library with --library PATH to check implicit types.".into());
    }
    if d.is_wrong_type() {
        // The validator reports the required metaclass in its first sentence.
        // Confirm it against the schema and locate an explicit typing only.
        if let Some(kind) = required_type(&d.message) {
            finding.expected = Some(kind.name().into());
            for edge in batch.owned_relationships(d.element, Kind::FeatureTyping) {
                let Some(target) = batch.node(edge)?.target else {
                    continue;
                };
                let actual = batch.kind(target)?;
                if actual.is_a(kind) || batch.span(edge)?.is_none() {
                    continue;
                }
                finding.found = Some(actual.name().into());
                related = Some((target, format!("{} declared here", actual.name())));
                span = batch.span(edge)?;
                declaration = None;
                break;
            }
        }
    }
    Ok(Row {
        file: d.source,
        span,
        declaration,
        related,
        finding,
    })
}

fn required_type(message: &str) -> Option<Kind> {
    let name = message
        .strip_prefix("Each type of this usage must be of kind ")
        .or_else(|| message.strip_prefix("This usage requires exactly one "))?;
    Kind::from_name(name.split_once('.')?.0)
}

fn scope(batch: &Batch, site: &Site) -> Option<Handle> {
    let mut id = batch.parent(site.owner).ok()??;
    if batch.kind(site.owner).ok()?.is_a(Kind::FeatureTyping) {
        id = batch.structural_owner(id)?;
    }
    while !batch.kind(id).ok()?.is_a(Kind::Namespace) {
        id = batch.parent(id).ok()??;
    }
    Some(id)
}

fn unresolved(
    batch: &Batch,
    file: usize,
    index: usize,
    site: &Site,
    reasons: &[ImportConflict],
    library: bool,
) -> EngineResult<Row> {
    let expected = site.expected.name().trim_start_matches("Conjugated");
    let element = context(batch, site.owner);
    let at = element
        .as_ref()
        .map(|n| format!(" in `{n}`"))
        .unwrap_or_default();
    let mut finding = Finding {
        severity: "error",
        code: "unresolved-name".into(),
        message: format!("Unresolved name `{}`{at} (expected {expected}).", site.text),
        expected: Some(expected.into()),
        element,
        ..Finding::default()
    };
    let mut related = None;
    for reason in reasons {
        finding.message.push(' ');
        finding.message.push_str(&reason.to_string());
    }
    if let Some(package) = reasons.iter().find_map(|r| r.package.as_ref()) {
        finding.help = Some(format!("Import the needed member from `{package}`."));
    } else if !library && batch.absent_package(index, reasons)?.is_some() {
        finding.help =
            Some("If this package is in the standard library, load it with --library PATH.".into());
    } else if reasons.is_empty() {
        if let Some((id, name)) = suggest(batch, site) {
            finding.help = Some(format!("Did you mean `{name}`?"));
            related = Some((id, format!("`{name}` declared here")));
        }
    } else if let Some(scope) = scope(batch, site) {
        if let Ok(Some((target, _))) = batch.resolve(scope, &site.text) {
            let actual = batch.kind(target)?;
            if !actual.is_a(site.expected) && !site.expected.is_a(Kind::Membership) {
                finding.found = Some(actual.name().into());
                related = Some((target, format!("{} declared here", actual.name())));
            }
        }
    }
    Ok(Row {
        file,
        span: Some(site.span),
        declaration: None,
        related,
        finding,
    })
}

// Only offer a single nearby spelling from a small lexical scope. Verify
// visibility through the binder and skip aliases, paths and quoted names.
fn suggest<'a>(batch: &'a Batch, site: &Site) -> Option<(Handle, &'a str)> {
    let simple = |s: &str| {
        (3..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    if !simple(&site.text) || !batch.kind(site.owner).ok()?.is_a(Kind::FeatureTyping) {
        return None;
    }
    let scope = scope(batch, site)?;
    let mut budget = 256usize;
    let mut best = None;
    let mut outer = Some(scope);
    while let Some(namespace) = outer {
        budget = budget.checked_sub(batch.children(namespace).ok()?.len())?;
        for id in batch.owned_members_of_kind(namespace, Kind::OwningMembership, site.expected) {
            let Some(name) = batch.declared_name(id).ok()? else {
                continue;
            };
            if simple(name) && near(name.as_bytes(), site.text.as_bytes()) {
                if best.is_some() {
                    return None;
                }
                best = Some((id, name));
            }
        }
        outer = batch.structural_owner(namespace);
    }
    let (id, name) = best?;
    (batch.resolve_local(scope, name).ok()??.0 == id).then_some((id, name))
}

fn near(a: &[u8], b: &[u8]) -> bool {
    if a.len() > b.len() {
        return near(b, a);
    }
    if b.len() - a.len() > 1 {
        return false;
    }
    let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if a.len() != b.len() {
        return a[n..] == b[n + 1..];
    }
    n < a.len()
        && (a[n + 1..] == b[n + 1..]
            || (n + 1 < a.len()
                && a[n] == b[n + 1]
                && a[n + 1] == b[n]
                && a[n + 2..] == b[n + 2..]))
}
