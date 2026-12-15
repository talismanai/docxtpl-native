//! Check a DOCX template and the documents it renders for what a reader
//! notices and Jinja does not: spacing and punctuation that values and
//! branches leave behind, headings with nothing under them, lists that stop
//! following their own punctuation, and template constructs that silently
//! drop content.
//!
//! [`check_document`] reads any document, typically one a template rendered:
//!
//! | Code | What it finds |
//! |---|---|
//! | `leftover-jinja` | `{{`, `{%`, `{#` or their ends in the text |
//! | `double-space` | two or more spaces between words |
//! | `space-before-punctuation` | a space before `,` `.` `;` `:` `!` `?` |
//! | `doubled-punctuation` | `,,` `;;` `,;` `..` (not `...`), `,.` `;.` `:.` |
//! | `trailing-comma` | a paragraph that ends with a comma |
//! | `empty-paragraphs` | a run of empty paragraphs ([`Options::empty_paragraphs`]) |
//! | `empty-heading` | a heading followed by a heading of its level or above, or by nothing |
//! | `colon-without-content` | a paragraph ending in `:` followed by a heading or by nothing |
//! | `unbalanced-parenthesis`, `unbalanced-quote` | `(` `)` `“` `”` without a partner before the next heading |
//! | `font-change` | a stretch of a paragraph in another font or size |
//! | `list-punctuation` | a list whose items end with `;` but one item does not, or whose last item does not end with `.` |
//!
//! [`check_rendered`] runs the same checks and says which findings the
//! template's own text already has ([`Finding::in_template`]), so a host can
//! tell what the data caused from what the author wrote.
//!
//! [`check_template`] reads the template's Jinja without rendering it:
//!
//! | Code | What it finds |
//! |---|---|
//! | `element-tag-with-content` | text or tags sharing the paragraph, row or cell of a `{%p %}`, `{%tr %}` or `{%tc %}` tag: the engine replaces the element with the tag, so the rest is lost |
//! | `element-tags-share-element` | two such tags in one paragraph, row or cell: the engine keeps one |
//! | `trim-deletes-text` | text after `-%}` in the tag's own run, which `-%}` deletes up to the next run |
//! | `trim-joins-formatted-paragraph` | `-%}` that joins the next paragraph, which has borders or tab stops, into this one |
//! | `jinja-in-text-box`, `jinja-in-header`, `jinja-in-footnote` | Jinja where it renders but is easy to miss |
//! | `jinja-not-rendered` | Jinja in endnotes, which the engine does not render |
//! | `number-filter-on-text` | the `int` or `float` filter on a value written with locale separators (`1.234,56`), with a context |
//! | `similar-names` | two data names that differ by one or two characters |
//!
//! Every [`Finding`] names its part and paragraph; [`place_markers`] puts
//! bookmarks around those paragraphs in a copy, so a converter that reports
//! bookmark positions (`docxtpl::pdf::docx_to_pdf_marked`) gives each
//! finding's page.

mod document;
mod model;
mod template;

use docxtpl_pycompat::dom::{Attr, Dom, Name, W};
use docxtplrs::package::Package;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// One thing a check found, at one paragraph.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    /// The check, stable across versions (`double-space`, ...).
    pub code: &'static str,
    pub severity: Severity,
    /// What is wrong and, where it is not obvious, what to do.
    pub message: String,
    /// The package part, such as `word/document.xml`.
    pub part: String,
    /// The paragraph's position among the part's paragraphs, in document
    /// order with text boxes after the paragraph that anchors them.
    pub paragraph: usize,
    /// The text around what was found, as the paragraph shows it. Empty when
    /// there is none (a run of empty paragraphs).
    pub excerpt: String,
    /// [`check_rendered`] only: the template's text has the same finding.
    pub in_template: bool,
}

/// What the checks treat as a heading and how many empty paragraphs in a
/// row they accept.
#[derive(Debug, Clone)]
pub struct Options {
    /// Paragraph style names (lowercase prefixes) read as headings besides
    /// Word's `heading 1` to `heading 9` and styles with an outline level,
    /// such as `"título"`.
    pub heading_style_prefixes: Vec<String>,
    /// The shortest run of empty paragraphs reported.
    pub empty_paragraphs: usize,
}

impl Default for Options {
    fn default() -> Options {
        Options { heading_style_prefixes: Vec::new(), empty_paragraphs: 3 }
    }
}

/// Check a document's text: body, headers, footers and notes.
pub fn check_document(docx: &[u8], options: &Options) -> Result<Vec<Finding>, String> {
    let package = Package::from_bytes(docx)?;
    Ok(document::check(&package, options))
}

/// Check a document a template rendered, marking the findings the
/// template's own text has as well.
pub fn check_rendered(rendered: &[u8], template: &[u8], options: &Options) -> Result<Vec<Finding>, String> {
    let mut findings = check_document(rendered, options)?;
    let own = check_document(template, options)?;
    for finding in &mut findings {
        // A finding without an excerpt (a run of empty paragraphs) is told
        // apart by its message, which names the text before it.
        finding.in_template = own.iter().any(|other| other.code == finding.code && other.part == finding.part && other.excerpt == finding.excerpt
            && (!finding.excerpt.is_empty() || other.message == finding.message));
    }
    Ok(findings)
}

/// Check a template's Jinja without rendering it. With a `context` (the
/// data a render would get), values the template converts to numbers are
/// checked too.
pub fn check_template(docx: &[u8], context: Option<&serde_json::Value>, options: &Options) -> Result<Vec<Finding>, String> {
    let package = Package::from_bytes(docx)?;
    template::check(&package, docx, context, options)
}

/// A copy of `docx` with bookmarks around each finding's paragraph:
/// `{prefix}{index}` where it starts and `{prefix}E{index}` where it ends,
/// `index` being the finding's position in `findings`. Bookmark ids start
/// above the ones the document uses. A part no finding names is unchanged.
pub fn place_markers(docx: &[u8], findings: &[Finding], prefix: &str) -> Result<Vec<u8>, String> {
    let mut package = Package::from_bytes(docx)?;
    let mut parts: Vec<&str> = findings.iter().map(|f| f.part.as_str()).collect();
    parts.sort();
    parts.dedup();
    let mut changed = false;
    for part in parts {
        let Some(xml) = package.get_string(part) else { continue };
        let mut dom = Dom::parse(&xml).map_err(|_| format!("Could not read {part}"))?;
        let styles = model::Styles::default();
        let paragraphs = model::paragraphs(&dom, &styles);
        let mut part_changed = false;
        let mut next_id = dom.iter_all_elements()
            .filter(|&node| dom.is(node, W, "bookmarkStart"))
            .filter_map(|node| dom.attr(node, Some(W), "id").and_then(|id| id.parse::<u64>().ok()))
            .max().map_or(0, |id| id + 1);
        for (index, finding) in findings.iter().enumerate().filter(|(_, f)| f.part == part) {
            let Some(paragraph) = paragraphs.get(finding.paragraph) else { continue };
            let node = paragraph.node;
            let prefix_name = dom.prefix_for(node, W).flatten().or_else(|| Some("w".into()));
            let w = |local: &str| Name { prefix: prefix_name.clone(), local: local.into(), ns: Some(W.into()) };
            for name in [format!("{prefix}{index}"), format!("{prefix}E{index}")] {
                let id = next_id.to_string();
                next_id += 1;
                let start = dom.new_element(w("bookmarkStart"), vec![Attr { name: w("id"), value: id.clone() }, Attr { name: w("name"), value: name }]);
                let end = dom.new_element(w("bookmarkEnd"), vec![Attr { name: w("id"), value: id }]);
                let after_properties = usize::from(dom.children(node).first().is_some_and(|&first| dom.is(first, W, "pPr")));
                dom.insert(node, after_properties, start);
                dom.append(node, end);
            }
            part_changed = true;
        }
        if part_changed {
            package.set(part, dom.serialize().into_bytes());
            changed = true;
        }
    }
    if !changed { return Ok(docx.to_vec()); }
    package.to_bytes()
}
