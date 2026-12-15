//! Compare two versions of a DOCX template.
//!
//! [`compare`] reads both packages and returns a [`Comparison`]: a changeset
//! where every change has a stable id (from Word's own `w14:paraId` and
//! `w16cid:durableId`), a class, a subclass, a severity and an action, plus
//! the Jinja inventory of both versions. The comparison covers paragraph
//! text, Jinja logic, comments and their anchors, run and paragraph
//! formatting, pictures, footnotes, headers and footers, links, fields,
//! tables, page setup, styles, lists, the theme, document settings, custom
//! properties, and any package part that differs without being read.
//!
//! | Class | What changed |
//! |-------|--------------|
//! | `text` | Paragraph text (`word`, `whitespace`, `case`, `punctuation`, `accents`), notes, text boxes, headers and footers |
//! | `logic` | Jinja tags (`condition`, `variable`, `block`, `expression`) |
//! | `format` | Run and paragraph formatting, tables, pictures' size, page, styles, lists, theme, settings |
//! | `structure` | Paragraphs added, removed or moved, sentences moved, pictures, links, fields, other elements, package parts |
//! | `comment` | Comments added or removed, their text, anchor, thread, resolved state, author and date |
//! | `property` | Custom document properties |
//!
//! Severities are `substantive` (changes what the document says),
//! `cosmetic` (changes how it looks) and `metadata` (changes neither).
//!
//! ```no_run
//! let before = std::fs::read("v1.docx").unwrap();
//! let after = std::fs::read("v2.docx").unwrap();
//! let cmp = docxtpl_diff::compare(&before, &after, &docxtpl_diff::Options::default()).unwrap();
//! for change in cmp.changes() {
//!     println!("{} {} {}", change.id, change.label, change.detail);
//! }
//! ```

pub mod align;
pub mod changeset;
pub mod comments;
pub mod compact;
pub mod diff;
pub mod docx;
pub mod focus;
pub mod inline;
pub mod inventory;
pub mod jinja;
pub mod model;
pub mod moves;
pub mod numbering;
pub mod outside;
pub mod redline;
pub mod render;
pub mod seqmatch;
pub mod shortlist;
pub mod text;
pub mod xml;

pub use changeset::{Change, ChangeSet, Counts, Stats};
pub use inventory::Inventory;
pub use render::Mode;

use base64::Engine;
use docxtplrs::package::Package;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// An error reading one of the documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// A caller-supplied identity for a comment, from its text: comments with
/// the same identity are the same comment, even when the rest of the text
/// changed. Returning `None` falls back to the whole text.
pub type CommentIdentity = dyn Fn(&str) -> Option<String>;

/// What the comparison reads, beyond the files.
pub struct Options {
    /// Display names of the two files.
    pub names: (String, String),
    /// Abbreviations whose period does not end a sentence (`"Art."`).
    /// `None` uses a default English list.
    pub sentence_abbreviations: Option<Vec<String>>,
    /// Paragraph style names that mark a heading, as lowercase prefixes, in
    /// addition to an outline level.
    pub heading_style_prefixes: Vec<String>,
    /// Custom properties (`docProps/custom.xml`) left out of the comparison;
    /// when they differ they are listed in `Stats::ignored_parts`.
    pub ignored_properties: Vec<String>,
    pub comment_identity: Option<Box<CommentIdentity>>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            names: ("before.docx".into(), "after.docx".into()),
            sentence_abbreviations: None,
            heading_style_prefixes: vec!["heading".into()],
            ignored_properties: Vec::new(),
            comment_identity: None,
        }
    }
}

/// The result of comparing two DOCX packages.
pub struct Comparison {
    diff: diff::DocDiff,
    changeset: ChangeSet,
    sources: [Arc<[u8]>; 2],
    packages: RefCell<HashMap<&'static str, Package>>,
}

/// Compare two DOCX packages.
pub fn compare(before: &[u8], after: &[u8], options: &Options) -> Result<Comparison, Error> {
    let read = docx::ReadOptions {
        heading_prefixes: &options.heading_style_prefixes,
        comment_identity: options.comment_identity.as_deref(),
    };
    let a = docx::load(before, &options.names.0, &read).map_err(Error)?;
    let b = docx::load(after, &options.names.1, &read).map_err(Error)?;
    let sentences = match &options.sentence_abbreviations {
        Some(list) => focus::Sentences::new(list.iter().cloned()),
        None => focus::Sentences::default(),
    };
    let d = diff::compare_docs(
        a,
        b,
        diff::CompareSettings {
            sentences,
            ignored_properties: &options.ignored_properties,
        },
    );
    let changeset = changeset::build(&d);
    inline::forget();
    Ok(Comparison {
        diff: d,
        changeset,
        sources: [Arc::from(before), Arc::from(after)],
        packages: RefCell::new(HashMap::new()),
    })
}

fn content_type(part: &str) -> &'static str {
    let ext = part.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "tif" | "tiff" => "image/tiff",
        "emf" => "image/emf",
        "wmf" => "image/wmf",
        _ => "application/octet-stream",
    }
}

impl Comparison {
    pub fn changes(&self) -> &[Change] {
        &self.changeset.changes
    }
    pub fn changeset(&self) -> &ChangeSet {
        &self.changeset
    }
    pub fn stats(&self) -> &Stats {
        &self.changeset.stats
    }
    pub fn inventory(&self) -> &Inventory {
        &self.diff.inventory
    }
    pub fn counts(&self) -> Counts {
        self.changeset.counts()
    }
    pub fn diff(&self) -> &diff::DocDiff {
        &self.diff
    }

    /// The whole result as JSON: names, counts, stats, Jinja inventory and
    /// changes.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "before": self.changeset.stats.name_before,
            "after": self.changeset.stats.name_after,
            "counts": self.counts(),
            "stats": self.changeset.stats,
            "inventory": self.diff.inventory,
            "changes": self.changeset.changes,
        })
    }

    /// A picture's bytes and media type, from the side ("a" or "b") and
    /// package part where it lives.
    pub fn media(&self, side: &str, part: &str) -> Option<(&'static str, Vec<u8>)> {
        let key: &'static str = if side == "a" { "a" } else { "b" };
        let mut packages = self.packages.borrow_mut();
        if !packages.contains_key(key) {
            let src = &self.sources[if key == "a" { 0 } else { 1 }];
            packages.insert(key, Package::from_bytes_arc(src.clone()).ok()?);
        }
        let data = packages.get(key)?.get(part)?.to_vec();
        Some((content_type(part), data))
    }

    /// The document view as an HTML fragment (wrap it in an element with the
    /// `docx-diff` class and [`render::STYLE`]), and the comment tree.
    /// Pictures are embedded as data URIs.
    pub fn render(&self, mode: Mode) -> render::Rendered {
        let src = |_digest: &str, side: &str, part: &str| -> Option<String> {
            let (ty, data) = self.media(side, part)?;
            Some(format!(
                "data:{ty};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(data)
            ))
        };
        let out = render::Renderer::new(&self.diff, &self.changeset, &src).render(mode);
        inline::forget();
        out
    }

    /// The comparison as a self-contained HTML page: an index of changes
    /// that links into the document view.
    pub fn html_page(&self, mode: Mode) -> String {
        use render::esc;
        let view = self.render(mode);
        let st = &self.changeset.stats;
        let counts = self.counts();
        let mut index = String::new();
        for c in &self.changeset.changes {
            let target = if c.target.is_empty() {
                String::new()
            } else {
                format!(r##" href="#{}""##, esc(&c.target))
            };
            index.push_str(&format!(
                r#"<li class="dd-item dd-{cls}"><a{target}><span class="dd-mark">{mark}</span> <strong>{label}</strong> <span class="dd-where">{place}</span></a>{detail}{quote}</li>"#,
                cls = c.cls, mark = compact::mark(c.action), label = esc(&c.label), place = esc(&compact::ref_of(c)),
                detail = if c.detail.is_empty() { String::new() } else { format!(r#"<div class="dd-detail">{}</div>"#, esc(&c.detail)) },
                quote = if c.quote.is_empty() { String::new() } else { format!(r#"<blockquote>{}</blockquote>"#, esc(&c.quote)) },
            ));
        }
        let no_comments = if st.comments_before + st.comments_after == 0 {
            " no-comments"
        } else {
            ""
        };
        let side_heads = if mode == Mode::Side {
            format!(
                r#"<div class="heads"><span>{}</span><span>{}</span></div>"#,
                esc(&st.name_before),
                esc(&st.name_after)
            )
        } else {
            String::new()
        };
        format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>DOCX comparison</title><style>{style}
body {{ margin: 0; background: var(--dd-surface); }}
.dd-page {{ display: grid; grid-template-columns: 320px minmax(0, 1fr); min-height: 100vh; }}
.dd-index {{ border-right: 1px solid var(--dd-line); padding: 16px; position: sticky; top: 0; height: 100vh; overflow: auto; box-sizing: border-box; }}
.dd-index h1 {{ font-size: 15px; margin: 0 0 4px; }}
.dd-index p {{ color: var(--dd-muted); font-size: 12px; margin: 0 0 12px; }}
.dd-index ol {{ list-style: none; padding: 0; margin: 0; }}
.dd-item {{ padding: 8px 0; border-bottom: 1px solid var(--dd-line); font-size: 12.5px; line-height: 1.45; }}
.dd-item a {{ color: inherit; text-decoration: none; }}
.dd-where, .dd-detail {{ color: var(--dd-muted); }}
.dd-item blockquote {{ margin: 4px 0 0; padding-left: 8px; border-left: 2px solid var(--dd-line); color: var(--dd-muted); }}
.dd-doc {{ padding: 16px 24px 64px; min-width: 0; }}
@media (max-width: 760px) {{ .dd-page {{ grid-template-columns: minmax(0, 1fr); }} .dd-index {{ position: static; height: auto; border-right: 0; }} .dd-doc {{ padding: 16px; }} }}
</style></head><body class="docx-diff{no_comments}"><div class="dd-page"><nav class="dd-index"><h1>{a} → {b}</h1><p>{total} changes</p><ol>{index}</ol></nav><main class="dd-doc">{side_heads}{html}</main></div></body></html>"#,
            style = render::STYLE,
            a = esc(&st.name_before),
            b = esc(&st.name_after),
            total = counts.total,
            html = view.html,
        )
    }

    /// The later version as a DOCX with the changes marked in place: text
    /// that entered on green, text that left in red struck through, moved
    /// text in amber. See [`redline`] for what is not marked.
    pub fn redline(&self) -> Result<Vec<u8>, Error> {
        redline::redline(&self.diff, &self.sources[0], &self.sources[1]).map_err(Error)
    }

    /// The comparison as compact text.
    pub fn text(&self) -> String {
        compact::text(&self.diff, &self.changeset)
    }
}
