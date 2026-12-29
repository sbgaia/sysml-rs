mod batch;
mod document;
mod evaluation;
mod interchange;
mod syntax;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

pyo3::create_exception!(sysml_rs, InvalidContainmentError, PyValueError);

pyo3::create_exception!(sysml_rs, PendingQueryError, PyRuntimeError);

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add(
        "InvalidContainmentError",
        m.py().get_type::<InvalidContainmentError>(),
    )?;
    let pending = m.py().get_type::<PendingQueryError>();
    pending.setattr("known", m.py().None())?;
    m.add("PendingQueryError", pending)?;
    m.add_class::<batch::Batch>()?;
    m.add_class::<batch::BatchDiagnostic>()?;
    m.add_class::<evaluation::Evaluation>()?;
    m.add_class::<evaluation::EvaluationTarget>()?;
    m.add_class::<evaluation::EvaluatedQuantity>()?;
    m.add_class::<evaluation::MetaclassFeature>()?;
    m.add_class::<evaluation::Infinity>()?;
    m.add("INFINITY", evaluation::Infinity)?;
    m.add_class::<interchange::Interchange>()?;
    m.add_function(wrap_pyfunction!(interchange::read_json, m)?)?;
    m.add_class::<batch::BatchSource>()?;
    m.add_class::<batch::BatchElement>()?;
    m.add_class::<batch::ElementBase>()?;
    m.add_class::<batch::Session>()?;
    m.add_class::<batch::BatchReference>()?;
    m.add_function(wrap_pyfunction!(batch::load_batch, m)?)?;
    m.add_function(wrap_pyfunction!(batch::load_json_batch, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_load_exchange, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_removed_targets, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_reopened, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_direction_of, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_is_cartesian_product, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_multiplicities, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_as_cartesian_product, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_can_access, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_subsets_chain, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_is_featured_within, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_is_featuring_type, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_is_compatible_with, m)?)?;
    m.add_class::<batch::Library>()?;
    m.add_function(wrap_pyfunction!(batch::_library_clear, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_library_status, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_load_library, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_load_model, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_standard_json, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_library_paths, m)?)?;
    m.add_function(wrap_pyfunction!(batch::_readable_paths, m)?)?;
    m.add_class::<document::Document>()?;
    m.add_class::<document::SourceElement>()?;
    m.add_class::<document::ReferenceSite>()?;
    m.add_function(wrap_pyfunction!(document::build_document, m)?)?;
    m.add_class::<syntax::Syntax>()?;
    m.add_class::<syntax::SyntaxDiagnostic>()?;
    m.add_function(wrap_pyfunction!(syntax::syntax_diagnostics, m)?)?;
    m.add_function(wrap_pyfunction!(syntax::parse_syntax, m)?)?;
    m.add_function(wrap_pyfunction!(syntax::line_columns, m)?)?;
    Ok(())
}
