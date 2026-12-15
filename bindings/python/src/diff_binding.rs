//! Comparing two versions of a template: `docxtpl_native.diff`.
//!
//! The comparison runs in `docxtpl-diff`; this module only moves bytes and
//! results across the boundary. A caller's `comment_identity` callback is
//! called with the GIL held, and the first exception it raises is raised
//! from `compare_documents` instead of being swallowed.
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The result of a comparison, kept native until a view is asked for.
#[pyclass(unsendable, name = "DocumentComparison", module = "docxtpl_native._native")]
pub(crate) struct DocumentComparison {
    inner: docxtpl_diff::Comparison,
}

fn mode(name: &str) -> PyResult<docxtpl_diff::Mode> {
    docxtpl_diff::Mode::parse(name).ok_or_else(|| PyValueError::new_err(format!("unknown view mode {name:?}; use 'unified' or 'side'")))
}

#[pymethods]
impl DocumentComparison {
    /// Names, counts, stats, Jinja inventory and changes, as JSON.
    fn json(&self) -> String {
        self.inner.to_json().to_string()
    }

    /// The comparison as compact text.
    fn text(&self) -> String {
        self.inner.text()
    }

    /// The document view as an HTML fragment, and the comment tree as JSON.
    fn html(&self, view: &str) -> PyResult<(String, String)> {
        let rendered = self.inner.render(mode(view)?);
        Ok((rendered.html, serde_json::to_string(&rendered.tree).unwrap_or_else(|_| "[]".into())))
    }

    /// The later version as DOCX bytes, with the changes marked in place.
    fn redline<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, pyo3::types::PyBytes>> {
        let bytes = self.inner.redline().map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(pyo3::types::PyBytes::new(py, &bytes))
    }

    /// The comparison as a self-contained HTML page.
    fn page(&self, view: &str) -> PyResult<String> {
        Ok(self.inner.html_page(mode(view)?))
    }

    /// A picture's media type and bytes, by side ("a" or "b") and part name.
    fn media<'py>(&self, py: Python<'py>, side: &str, part: &str) -> Option<(String, Bound<'py, pyo3::types::PyBytes>)> {
        self.inner.media(side, part).map(|(ty, data)| (ty.to_string(), pyo3::types::PyBytes::new(py, &data)))
    }
}

/// Compare two DOCX packages given as bytes.
#[pyfunction]
#[pyo3(signature = (before, after, names, sentence_abbreviations, heading_style_prefixes, ignored_properties, comment_identity))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn compare_documents(
    before: &[u8],
    after: &[u8],
    names: (String, String),
    sentence_abbreviations: Option<Vec<String>>,
    heading_style_prefixes: Vec<String>,
    ignored_properties: Vec<String>,
    comment_identity: Option<Py<PyAny>>,
) -> PyResult<DocumentComparison> {
    let failure: Rc<RefCell<Option<PyErr>>> = Rc::new(RefCell::new(None));
    let identity: Option<Box<docxtpl_diff::CommentIdentity>> = comment_identity.map(|callback| {
        let failure = failure.clone();
        Box::new(move |text: &str| -> Option<String> {
            if failure.borrow().is_some() {
                return None;
            }
            Python::attach(|py| {
                let result = callback.bind(py).call1((text,)).and_then(|value| value.extract::<Option<String>>().map_err(PyErr::from));
                match result {
                    Ok(value) => value,
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        None
                    }
                }
            })
        }) as Box<docxtpl_diff::CommentIdentity>
    });
    let options = docxtpl_diff::Options {
        names,
        sentence_abbreviations,
        heading_style_prefixes,
        ignored_properties,
        comment_identity: identity,
    };
    let result = docxtpl_diff::compare(before, after, &options);
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error);
    }
    result.map(|inner| DocumentComparison { inner }).map_err(|error| PyValueError::new_err(error.to_string()))
}
