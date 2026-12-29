//! Count installed relationships only when a caller requests a report.
use super::Graph;
use std::collections::BTreeMap;
use sysml_engine::builder::Field;
use sysml_engine::{Kind, Result};

pub(super) type Totals = BTreeMap<&'static str, usize>;

pub(super) fn installed(graph: &Graph) -> Result<Totals> {
    let mut totals = Totals::new();
    totals.insert("deferred_types", graph.deferred_types()?);
    for h in graph.explicit_elements() {
        if graph.kind(h)?.is_a(Kind::Type) && graph.boolean(h, Field::IsImpliedIncluded)? {
            *totals.entry("included_types").or_default() += 1;
        }
    }
    for h in graph.generated() {
        if !graph.is_required(h)? {
            continue;
        }
        let family = match graph.kind(h)? {
            Kind::BindingConnector => "binding_connector",
            Kind::CrossSubsetting => "cross_subsetting",
            Kind::FeatureTyping => "feature_typing",
            Kind::Redefinition => "parameter_redefinition",
            Kind::ReferenceSubsetting => "reference_subsetting",
            Kind::Subclassification => "subclassification",
            Kind::TypeFeaturing => "type_featuring",
            Kind::Subsetting => {
                let owner = graph.parent(h)?.ok_or(sysml_engine::Error::Missing)?;
                if graph.kind(owner)?.is_a(Kind::Expression) {
                    "expression_subsetting"
                } else {
                    "feature_subsetting"
                }
            }
            _ => continue,
        };
        *totals.entry(family).or_default() += 1;
    }
    Ok(totals)
}

/// Complete the graph and optionally count what this call installed.
pub(super) fn complete(graph: &mut Graph, report: bool) -> Result<Option<Totals>> {
    let already = graph.is_expanded();
    let partial = if report && graph.is_partially_expanded() {
        Some(installed(graph)?)
    } else {
        None
    };
    graph.complete()?;
    if !report {
        return Ok(None);
    }
    if already {
        return Ok(Some(Totals::new()));
    }
    let mut totals = installed(graph)?;
    if let Some(prior) = partial {
        for (key, n) in prior {
            if key != "deferred_types" {
                *totals.entry(key).or_default() -= n;
            }
        }
    }
    Ok(Some(totals))
}
