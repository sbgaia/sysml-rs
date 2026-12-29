//! What is not listed by itself: names and checks that wait for a missing name,
//! and what has a mistake in common with another finding.
use std::collections::BTreeMap;
use std::fmt::Display;
use sysml_engine::batch::validation::Diagnostic;
use sysml_syntax::Position;

/// What waits for one name.
#[derive(Default)]
pub(super) struct Waiting<'a> {
    pub names: usize,
    pub checks: usize,
    /// The names among them that no element has.
    pub nowhere: Vec<&'a str>,
}

/// The first of them, and how many more there are.
fn some(items: &[impl Display], last: &str) -> String {
    let mut shown: Vec<_> = items.iter().take(3).map(ToString::to_string).collect();
    if items.len() > 3 {
        shown.push(format!("{} more", items.len() - 3));
    }
    joined(shown, last)
}

fn joined(mut shown: Vec<String>, last: &str) -> String {
    match shown.pop() {
        Some(end) if !shown.is_empty() => format!("{} {last} {end}", shown.join(", ")),
        end => end.unwrap_or_default(),
    }
}

fn count(n: usize, what: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {what}")),
        n => Some(format!("{n} {what}s")),
    }
}

/// What can depend on the standard library if that is not loaded.
#[derive(Default)]
pub(super) struct Unlisted {
    pub names: usize,
    pub checks: usize,
    pub errors: usize,
}

impl Unlisted {
    pub(super) fn lines<'a>(&self, packages: impl Iterator<Item = &'a &'a str>) -> Vec<String> {
        let mut lines = Vec::new();
        let mut absent = Vec::new();
        for package in packages.map(|name| format!("{name:?}")) {
            if !absent.contains(&package) {
                absent.push(package);
            }
        }
        if !absent.is_empty() {
            lines.push(format!("Not found without it: {}.", joined(absent, "and")));
        }
        let what = [count(self.names, "name"), count(self.checks, "check")];
        let what: Vec<_> = what.into_iter().flatten().collect();
        if !what.is_empty() {
            let errors = count(self.errors, "error");
            let errors = errors.map_or_else(String::new, |n| format!(", {n} among them,"));
            let verb = if self.names + self.checks == 1 {
                "is"
            } else {
                "are"
            };
            lines.push(format!(
                "{}{errors} can depend on it and {verb} not listed (--all lists them)",
                what.join(" and "),
            ));
        }
        lines
    }
}

/// The lines about what waits for these names.
pub(super) fn waiting<'a>(
    names: &[&'a str],
    waiting: &mut BTreeMap<&'a str, Waiting<'a>>,
) -> Vec<String> {
    let mut all = Waiting::default();
    for name in names {
        if let Some(w) = waiting.remove(name) {
            all.names += w.names;
            all.checks += w.checks;
            all.nowhere.extend(w.nowhere);
        }
    }
    let what = [count(all.names, "more name"), count(all.checks, "check")];
    let what: Vec<_> = what.into_iter().flatten().collect();
    if what.is_empty() {
        return Vec::new();
    }
    let quoted: Vec<_> = names.iter().map(|name| format!("{name:?}")).collect();
    let mut lines = vec![format!(
        "{} cannot be decided until {} {} found (--all lists them)",
        what.join(" and "),
        some(&quoted, "and"),
        if names.len() == 1 { "is" } else { "are" },
    )];
    if !all.nowhere.is_empty() {
        let names: Vec<_> = all.nowhere.iter().map(|name| format!("{name:?}")).collect();
        lines.push(format!(
            "No element is called {} either.",
            some(&names, "or")
        ));
    }
    lines
}

/// A name with the file and position of the place that lacks it.
pub(super) struct Place<'a> {
    pub name: &'a str,
    pub file: usize,
    pub at: Option<Position>,
}

/// The names that are missing for the same reason as the first one.
pub(super) fn repeated(
    first: &Place,
    more: &[Place],
    package: Option<&str>,
    file_name: impl Fn(usize) -> String,
) -> Vec<String> {
    let at = |p: &Place| {
        let at = p.at.map(|at| format!("{}:{}", at.line, at.column));
        match (p.file == first.file, at) {
            (true, at) => at.unwrap_or_default(),
            (false, Some(at)) => format!("{}:{at}", file_name(p.file)),
            (false, None) => file_name(p.file),
        }
    };
    let mut lines = Vec::new();
    let same: Vec<_> = more
        .iter()
        .filter(|p| p.name == first.name)
        .map(at)
        .collect();
    if !same.is_empty() {
        lines.push(format!(
            "The same name is missing at {}.",
            some(&same, "and")
        ));
    }
    let mut others = Vec::<&Place>::new();
    for p in more.iter().filter(|p| p.name != first.name) {
        if !others.iter().any(|other| other.name == p.name) {
            others.push(p);
        }
    }
    if let (Some(package), false) = (package, others.is_empty()) {
        let verb = if others.len() == 1 { "is" } else { "are" };
        let names: Vec<_> = others
            .iter()
            .map(|p| format!("{:?} ({})", p.name, at(p)))
            .collect();
        lines.push(format!(
            "So {verb} {}. 'private import {package}::*;' supplies them all.",
            some(&names, "and"),
        ));
    }
    lines
}

/// The checks and names that can follow from one finding.
pub(super) fn following(
    checks: &[(&Diagnostic, Option<Position>)],
    names: &[Place],
) -> Option<String> {
    let at = |at: Option<Position>| {
        at.map(|at| format!("{}:{} ", at.line, at.column))
            .unwrap_or_default()
    };
    let checks = checks
        .iter()
        .map(|(d, place)| format!("{}{}", at(*place), d.code.rule()));
    let names = names.iter().map(|p| format!("{}{:?}", at(p.at), p.name));
    let all: Vec<_> = checks.chain(names).collect();
    let what = count(all.len(), "more finding")?;
    Some(format!("{what} can follow from it: {}.", some(&all, "and")))
}
