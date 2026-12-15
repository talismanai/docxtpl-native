//! Inferring the data a template reads: `docxtpl_native.schema`.
//!
//! The inference runs in `docxtpl-schema`; this module only moves the bytes
//! in and the result out, as JSON.
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// The schema, sample context, fields and functions of a DOCX template, as
/// JSON. A template whose Jinja does not parse raises `ValueError`.
#[pyfunction]
pub(crate) fn infer_template_schema(docx: &[u8]) -> PyResult<String> {
    docxtpl_schema::infer_docx(docx).map(|inference| inference.to_json().to_string()).map_err(PyValueError::new_err)
}
