//! Evaluate the model's value expressions where the language evaluates them.
use serde_json::{json, Value};
use std::io::{self, Write};
use sysml_engine::batch::evaluation::{
    EvaluatedComplex, EvaluatedValue, Evaluation, QuantityError, TransientFeature, UnitPower,
};
use sysml_engine::batch::Batch;
use sysml_engine::sources::{Source, SourceRole};
use sysml_engine::{Error, Handle, Kind, Result};

/// Describe a model element by its metaclass, path and library identity.
type Describe<'a> = &'a dyn Fn(Handle) -> Result<Value>;

/// Where an expression is evaluated, and on which element.
enum Site {
    Expression(&'static str, Handle, Option<Handle>),
    /// The engine tests a condition on the metadata of each member of an
    /// import, but does not offer the single answers.
    Filter(Handle, Handle),
}

/// Write one JSON record with every evaluation of the included documents in
/// containment order.
pub(super) fn write(
    batch: &Batch,
    case: &str,
    included: &[bool],
) -> std::result::Result<(), String> {
    let names = batch.names().map_err(|e| e.to_string())?;
    let element = |h| {
        // A name can depend on a reference without a target.
        let path = match names.path(h) {
            Ok(path) => Some(path),
            Err(Error::Pending) => None,
            Err(e) => return Err(e),
        };
        let id = batch.library_id(h)?.map(|id| id.to_string());
        Ok(json!({"metaclass": batch.kind(h)?.name(), "path": path, "id": id}))
    };
    let failed = |e: Error| format!("Evaluation failed ({e})");
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut separator = "";
    write!(
        out,
        "{{\"cases\":[{{\"case\":{},\"evaluations\":[",
        json!(case)
    )
    .map_err(|e| e.to_string())?;
    for (document, _) in batch.documents().iter().zip(included).filter(|(_, &on)| on) {
        for site in sites(batch, document.root).map_err(failed)? {
            let row = row(batch, &element, &document.source, site).map_err(failed)?;
            write!(out, "{separator}\n{row}").map_err(|e| e.to_string())?;
            separator = ",";
        }
    }
    writeln!(out, "\n]}}]}}")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

fn sites(batch: &Batch, root: Handle) -> Result<Vec<Site>> {
    let mut sites = Vec::new();
    let mut todo = vec![root];
    while let Some(element) = todo.pop() {
        let kind = batch.kind(element)?;
        // Arguments and bodies are evaluated with their invocation.
        if kind.is_a(Kind::InstantiationExpression) {
            continue;
        }
        let owner = batch.parent(element)?;
        if kind.is_a(Kind::FeatureValue) {
            if let (Some(value), Some(feature)) = (owned_expression(batch, element)?, owner) {
                let target = owning_type(batch, feature)?;
                sites.push(Site::Expression("feature-value", value, target));
            }
        } else if kind.is_a(Kind::MultiplicityRange) {
            let namespace = owner.map(|m| batch.parent(m)).transpose()?.flatten();
            for bound in batch.multiplicity_bound_expressions(element)? {
                sites.push(Site::Expression("multiplicity-bound", bound, namespace));
            }
        } else if kind.is_a(Kind::ElementFilterMembership) {
            if let (Some(condition), Some(package)) = (owned_expression(batch, element)?, owner) {
                for &import in batch.children(package)? {
                    if batch.kind(import)?.is_a(Kind::Import) {
                        sites.push(Site::Filter(condition, import));
                    }
                }
            }
        } else if kind.is_a(Kind::ResultExpressionMembership) {
            if let (Some(result), Some(calculation)) = (owned_expression(batch, element)?, owner) {
                if let Some(target) = owning_type(batch, calculation)? {
                    sites.push(Site::Expression("result", result, Some(target)));
                }
            }
        }
        todo.extend(batch.children(element)?.iter().rev());
    }
    Ok(sites)
}

fn owned_expression(batch: &Batch, membership: Handle) -> Result<Option<Handle>> {
    for &child in batch.children(membership)? {
        if batch.kind(child)?.is_a(Kind::Expression) {
            return Ok(Some(child));
        }
    }
    Ok(None)
}

fn owning_type(batch: &Batch, feature: Handle) -> Result<Option<Handle>> {
    match batch.parent(feature)? {
        Some(m) if batch.kind(m)?.is_a(Kind::FeatureMembership) => batch.parent(m),
        _ => Ok(None),
    }
}

fn row(batch: &Batch, element: Describe<'_>, source: &Source, site: Site) -> Result<String> {
    let (kind, expression) = match site {
        Site::Expression(kind, expression, _) => (kind, expression),
        Site::Filter(condition, _) => ("filter-condition", condition),
    };
    let evaluable = match batch.is_model_level_evaluable(expression) {
        Ok(answer) => Value::Bool(answer),
        Err(Error::Pending) => Value::Null,
        Err(e) => return Err(e),
    };
    let (target, answer) = match site {
        Site::Filter(_, import) => (
            Value::Null,
            format!(
                "\"targets\":\"unsupported\",\"import\":{}",
                element(import)?
            ),
        ),
        Site::Expression(kind, _, target) => {
            let mut text = answer(element, batch.evaluate(expression, target))?;
            // The library declares its calculations and calls few of them.
            if source.role == SourceRole::Model && kind != "multiplicity-bound" {
                let extra = calculated(batch, element, expression)?;
                if let Some(extra) = extra.filter(|v| text != format!("\"values\":[{v}]")) {
                    text.push_str(&format!(",\"calculated\":[{extra}]"));
                }
            }
            (target.map_or(Ok(Value::Null), element)?, text)
        }
    };
    Ok(format!(
        "{{\"file\":{},\"kind\":\"{kind}\",\"expression\":{},\"text\":null,\
         \"target\":{target},\"model_level_evaluable\":{evaluable},{answer}}}",
        json!(crate::display_path(&source.path)),
        element(expression)?,
    ))
}

/// The result of running calculations, or a quantity in its reference units,
/// where the model-level answer has no such value.
fn calculated(batch: &Batch, element: Describe<'_>, expression: Handle) -> Result<Option<String>> {
    match batch.evaluate_calculation(expression) {
        Ok(Evaluation::Values(values)) if !values.is_empty() && values.iter().all(is_data) => {
            let values = values.iter().map(|v| value(element, v));
            return Ok(Some(values.collect::<Result<Vec<_>>>()?.join(",")));
        }
        Ok(_) | Err(Error::Pending | Error::Cycle | Error::Limit | Error::Unsupported) => (),
        Err(e) => return Err(e),
    }
    match batch.evaluate_quantity(expression) {
        Ok(q) if !q.units.is_empty() => Ok(Some(quantity(
            element,
            &EvaluatedValue::Real(q.number),
            &q.units,
        )?)),
        _ => Ok(None),
    }
}

/// Whether a value is a number, text or quantity and not a model element.
fn is_data(value: &EvaluatedValue) -> bool {
    use EvaluatedValue::*;
    matches!(
        value,
        Boolean(_)
            | Integer(_)
            | BigInteger(_)
            | Real(_)
            | Complex(_)
            | String(_)
            | Infinity
            | Quantity(_)
    )
}

fn complex(element: Describe<'_>, number: &EvaluatedComplex) -> Result<String> {
    let (re, im) = (value(element, &number.re)?, value(element, &number.im)?);
    Ok(format!("{{\"complex\":[{re},{im}]}}"))
}

fn quantity(
    element: Describe<'_>,
    number: &EvaluatedValue,
    units: &[(Handle, UnitPower)],
) -> Result<String> {
    let mut rows = Vec::with_capacity(units.len());
    for &(unit, power) in units {
        let power = match power {
            UnitPower::Integer(n) => n.to_string(),
            UnitPower::Real(n) => json!(n).to_string(),
        };
        rows.push(format!("{{\"unit\":{},\"power\":{power}}}", element(unit)?));
    }
    let number = value(element, number)?;
    Ok(format!(
        "{{\"quantity\":{{\"number\":{number},\"units\":[{}]}}}}",
        rows.join(",")
    ))
}

fn answer(element: Describe<'_>, result: Result<Evaluation>) -> Result<String> {
    let unsupported = |reason: &str| {
        let reason = json!(reason);
        Ok(format!("\"failure\":\"unsupported\",\"reason\":{reason}"))
    };
    match result {
        Ok(Evaluation::Values(values)) => {
            let values = values.iter().map(|v| value(element, v));
            let values = values.collect::<Result<Vec<_>>>()?;
            Ok(format!("\"values\":[{}]", values.join(",")))
        }
        Ok(Evaluation::NotEvaluable) => Ok("\"failure\":\"not_evaluable\"".into()),
        Ok(Evaluation::Unbounded) => Ok("\"failure\":\"unbounded\"".into()),
        Ok(Evaluation::Unresolved(_)) => unsupported("unresolved reference"),
        Ok(Evaluation::Unsupported) => unsupported("construct not evaluated"),
        Ok(Evaluation::TooClose) => unsupported(&QuantityError::Close.to_string()),
        Err(e @ (Error::Pending | Error::Cycle | Error::Limit | Error::Unsupported)) => {
            unsupported(&e.to_string())
        }
        Err(e) => Err(e),
    }
}

fn value(element: Describe<'_>, value: &EvaluatedValue) -> Result<String> {
    Ok(match value {
        EvaluatedValue::Boolean(v) => format!("{{\"boolean\":{v}}}"),
        // Written in full, whatever their size.
        EvaluatedValue::Integer(v) => format!("{{\"integer\":{v}}}"),
        EvaluatedValue::BigInteger(v) => format!("{{\"integer\":{v}}}"),
        EvaluatedValue::Real(v) if v.is_nan() => "{\"real\":\"NaN\"}".into(),
        EvaluatedValue::Real(v) if v.is_infinite() => {
            let sign = if *v < 0.0 { "-" } else { "" };
            format!("{{\"real\":\"{sign}Infinity\"}}")
        }
        EvaluatedValue::Real(v) => format!("{{\"real\":{}}}", json!(v)),
        EvaluatedValue::Complex(z) => complex(element, z)?,
        EvaluatedValue::String(v) => format!("{{\"string\":{}}}", json!(v)),
        EvaluatedValue::Infinity => "{\"infinity\":true}".into(),
        EvaluatedValue::Quantity(q) => quantity(element, &q.number, &q.units)?,
        other => format!("{{\"element\":{}}}", reference(element, other)?),
    })
}

/// A model element, or what a feature made by the evaluation stands for.
fn reference(element: Describe<'_>, value: &EvaluatedValue) -> Result<Value> {
    let transient = |metaclass: &str| json!({"metaclass": metaclass, "transient": true});
    Ok(match value {
        EvaluatedValue::Element(h) => element(*h)?,
        EvaluatedValue::Metaclass(h) => json!({
            "metaclass": "MetadataFeature",
            "annotated": [element(*h)?],
        }),
        EvaluatedValue::Transient(feature) => match feature.as_ref() {
            TransientFeature::Chain(links) => {
                let links = links.iter().map(|link| reference(element, link));
                let links = links.collect::<Result<Vec<_>>>()?;
                json!({"metaclass": "Feature", "chain": links})
            }
            TransientFeature::Invocation { .. } => transient("InvocationExpression"),
            _ => transient("Feature"),
        },
        _ => transient("Feature"),
    })
}
