//! What a validation pass collects before its checks, and how long its parts
//! take. One walk over the records replaces a scan for each question.
use super::{Batch, Handle, Kind};
use std::collections::HashSet;
use std::io::Write;
use std::time::Instant;

/// Facts that depend only on the stored records. All slots are ascending.
#[derive(Default)]
pub(super) struct Census {
    /// The types that own a conjugation.
    pub(super) conjugated: HashSet<Handle>,
    pub(super) successions: Vec<usize>,
    pub(super) functions: Vec<usize>,
    /// Whether any relationship can omit its ends. Without one there are no
    /// omitted references to look for.
    pub(super) omits_ends: bool,
}

impl Census {
    pub(super) fn new(batch: &Batch) -> Self {
        let mut found = Self::default();
        for (slot, node) in batch.nodes().iter().enumerate() {
            let kind = node.kind;
            if kind.is_a(Kind::Conjugation) && !node.owned_as_related {
                found.conjugated.extend(node.parent);
            }
            if kind.is_a(Kind::Succession) {
                found.successions.push(slot);
                found.omits_ends = true;
            }
            found.omits_ends |= matches!(kind, Kind::Flow | Kind::SuccessionFlow);
            if kind.is_a(Kind::Function) {
                found.functions.push(slot);
            }
        }
        found
    }
}

/// Timings on standard error with SYSML_TRY_PROFILE=1. The environment is
/// read once for each validation.
#[derive(Clone, Copy)]
pub(super) struct Profile(bool);

impl Profile {
    pub(super) fn from_env() -> Self {
        Self(std::env::var_os("SYSML_TRY_PROFILE").as_deref() == Some("1".as_ref()))
    }

    pub(super) fn start(self) -> Option<Instant> {
        self.0.then(Instant::now)
    }

    pub(super) fn report(self, name: &str, started: Option<Instant>) {
        if let Some(started) = started {
            let line = line(name, started.elapsed().as_micros());
            // A closed standard error must not end the validation.
            let _ = writeln!(std::io::stderr(), "{line}");
        }
    }
}

fn line(name: &str, micros: u128) -> String {
    format!("sysml_profile name={name} us={micros}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate, Code, Severity};

    const KERML: &str = "package P {
        classifier A;
        classifier C;
        classifier B conjugates A;
        specialization S subclassifier B specializes C;
        function f { in feature x; return feature r; }
        behavior G { step a; step b; succession a then b; }
    }";

    #[test]
    fn census_agrees_with_separate_scans() {
        let batch = Batch::parse("p.kerml", KERML).unwrap();
        let census = Census::new(&batch);
        let slots = |kind: Kind| -> Vec<usize> {
            let rows = batch.nodes().iter().enumerate();
            rows.filter(|(_, n)| n.kind.is_a(kind))
                .map(|(slot, _)| slot)
                .collect()
        };
        let conjugated: HashSet<_> = batch
            .nodes()
            .iter()
            .filter(|n| !n.owned_as_related && n.kind.is_a(Kind::Conjugation))
            .filter_map(|n| n.parent)
            .collect();
        assert_eq!(census.conjugated, conjugated);
        assert!(conjugated.contains(&batch.find("P::B").unwrap().unwrap()));
        assert_eq!(census.successions, slots(Kind::Succession));
        assert_eq!(census.functions, slots(Kind::Function));
        assert_eq!(census.successions.len(), 1);
        assert_eq!(census.functions.len(), 1);
        assert!(census.omits_ends);
    }

    #[test]
    fn no_omitted_references_without_connecting_relationships() {
        let batch = Batch::parse("p.kerml", "package P { classifier A; }").unwrap();
        assert!(!Census::new(&batch).omits_ends);
        assert!(batch.succession_references().unwrap().is_empty());
    }

    #[test]
    fn conjugated_specific_type_is_still_reported() {
        let batch = Batch::parse("p.kerml", KERML).unwrap();
        let findings = validate(&batch).unwrap();
        let code = Code::SpecializationSpecificNotConjugated;
        assert!(findings
            .iter()
            .any(|d| d.code == code && d.severity == Severity::Error));
    }

    #[test]
    fn successions_of_a_control_node_are_still_counted() {
        let text = "action def A {
            action a;
            action b;
            fork f;
            first a then f;
            first b then f;
        }";
        let batch = Batch::parse("a.sysml", text).unwrap();
        let findings = validate(&batch).unwrap();
        let degree: Vec<_> = findings
            .iter()
            .filter(|d| d.code == Code::ForkNodeIncomingSuccessions)
            .collect();
        assert_eq!(degree.len(), 1);
        assert_eq!(degree[0].severity, Severity::Error);
        assert!(degree[0].message.contains("2 incoming successions"));
    }

    #[test]
    fn profile_lines_have_a_fixed_form() {
        assert_eq!(
            line("validation_setup", 12),
            "sysml_profile name=validation_setup us=12"
        );
        assert!(Profile(false).start().is_none());
        assert!(Profile(true).start().is_some());
    }
}
