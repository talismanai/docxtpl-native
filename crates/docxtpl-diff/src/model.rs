//! What is left of a DOCX once the XML is out of the way.
//!
//! Two identities come from Word itself and make a change addressable across
//! versions: `w14:paraId` for paragraphs and `w16cid:durableId` for comments
//! (unlike `w:id`, which Word renumbers on every save).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

/// A property without a field of its own: (axis, XML name, canonical value).
pub type Prop = (String, String, String);

pub fn prop(axis: &str, key: &str, value: impl Into<String>) -> Prop {
    (axis.to_string(), key.to_string(), value.into())
}

/// Readable names of properties the model has no field for. Anything not
/// listed shows with its XML name: unpolished, but visible.
pub fn detail_name(key: &str) -> &str {
    match key {
        "dstrike" => "double strikethrough",
        "shd" => "shading",
        "bdr" | "pBdr" => "border",
        "spacing" => "character spacing",
        "position" => "vertical position",
        "w" => "horizontal scale",
        "kern" => "kerning",
        "outline" => "outline",
        "shadow" => "shadow",
        "emboss" => "emboss",
        "imprint" => "engrave",
        "em" => "emphasis mark",
        "effect" => "text effect",
        "keepNext" => "keep with next",
        "keepLines" => "keep lines together",
        "pageBreakBefore" => "page break before",
        "widowControl" => "widow control",
        "contextualSpacing" => "contextual spacing",
        "outlineLvl" => "outline level",
        "textAlignment" => "vertical alignment",
        "suppressAutoHyphens" => "no hyphenation",
        "bidi" => "text direction",
        "tblPr" => "table properties",
        "tblGrid" => "column widths",
        "trPr" => "row properties",
        "tcPr" => "cell properties",
        other => other,
    }
}

/// A run switching off what a style may switch on (`<w:b w:val="0"/>`).
pub const OFF: &str = "off";

fn off_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "b" => "bold off",
        "i" => "italic off",
        "strike" => "strikethrough off",
        "vanish" => "hiding off",
        "caps" => "all caps off",
        "smallCaps" => "small caps off",
        "u" => "underline off",
        _ => return None,
    })
}

/// "shading fill=FFFF00", "font (hAnsi) Courier New".
pub fn detail_text(axis: &str, key: &str, value: &str) -> String {
    if value == OFF
        && let Some(name) = off_name(key)
    {
        return name.to_string();
    }
    if matches!(axis, "font" | "color" | "underline") {
        return format!("{axis} ({key}) {value}");
    }
    let name = if let Some(rest) = key.strip_prefix("mark.") {
        // The paragraph mark's formatting is the number's, in a list item.
        format!("list number ({})", detail_name(rest))
    } else {
        detail_name(key).to_string()
    };
    if value.is_empty() {
        name
    } else {
        format!("{name} {value}")
    }
}

/// What changed between two property lists, one line per property.
pub fn detail_changes(before: &[Prop], after: &[Prop]) -> Vec<String> {
    let a: BTreeMap<(&str, &str), &str> = before
        .iter()
        .map(|(x, k, v)| ((x.as_str(), k.as_str()), v.as_str()))
        .collect();
    let b: BTreeMap<(&str, &str), &str> = after
        .iter()
        .map(|(x, k, v)| ((x.as_str(), k.as_str()), v.as_str()))
        .collect();
    let keys: BTreeSet<(&str, &str)> = a.keys().chain(b.keys()).copied().collect();
    let mut out = Vec::new();
    for key in keys {
        match (a.get(&key), b.get(&key)) {
            (x, y) if x == y => {}
            (None, Some(v)) => out.push(format!("+ {}", detail_text(key.0, key.1, v))),
            (Some(v), None) => out.push(format!("- {}", detail_text(key.0, key.1, v))),
            (Some(x), Some(y)) => {
                let name = detail_text(key.0, key.1, "");
                let shown = |v: &str| {
                    if v.is_empty() {
                        "yes".to_string()
                    } else {
                        v.to_string()
                    }
                };
                out.push(format!("{name}: {} → {}", shown(x), shown(y)));
            }
            (None, None) => {}
        }
    }
    out
}

pub fn detail_axes(before: &[Prop], after: &[Prop]) -> BTreeSet<String> {
    let a: BTreeSet<&Prop> = before.iter().collect();
    let b: BTreeSet<&Prop> = after.iter().collect();
    a.symmetric_difference(&b).map(|p| p.0.clone()).collect()
}

/// The formatting of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RunFmt {
    pub bold: bool,
    pub italic: bool,
    pub underline: Option<String>,
    pub strike: bool,
    /// "small caps" (`w:smallCaps`) or "all caps" (`w:caps`).
    pub caps: Option<String>,
    pub color: Option<String>,
    pub size: Option<String>,
    pub font: Option<String>,
    pub highlight: Option<String>,
    pub vert: Option<String>,
    pub style: Option<String>,
    /// `w:vanish`: the text stays in the file and leaves the page.
    pub hidden: bool,
    /// Everything else the `w:rPr` holds, sorted.
    pub detail: Vec<Prop>,
}

impl RunFmt {
    pub fn describe(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.bold {
            out.push("bold".to_string());
        }
        if self.italic {
            out.push("italic".into());
        }
        if self.underline.as_deref().is_some_and(|u| u != "none") {
            out.push("underline".into());
        }
        if self.strike {
            out.push("strikethrough".into());
        }
        if let Some(c) = &self.caps {
            out.push(c.clone());
        }
        if self.hidden {
            out.push("hidden text".into());
        }
        if let Some(c) = &self.color
            && c != "auto"
            && c != "000000"
        {
            out.push(format!("color #{c}"));
        }
        if let Some(h) = &self.highlight {
            out.push(format!("highlight {h}"));
        }
        if let Some(s) = &self.size {
            match s.parse::<i64>() {
                Ok(n) => out.push(format!("{}pt", crate::text::fmt_g(n as f64 / 2.0, 6))),
                Err(_) => out.push(s.clone()),
            }
        }
        if let Some(f) = &self.font {
            out.push(f.clone());
        }
        if let Some(v) = &self.vert {
            out.push(v.clone());
        }
        out.extend(self.detail.iter().map(|(x, k, v)| detail_text(x, k, v)));
        out
    }

    /// The axes on which `self` differs from `other`.
    pub fn axes_vs(&self, other: &RunFmt) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut add = |differs: bool, axis: &str| {
            if differs {
                out.insert(axis.to_string());
            }
        };
        add(self.bold != other.bold, "bold");
        add(self.italic != other.italic, "italic");
        add(self.underline != other.underline, "underline");
        add(self.strike != other.strike, "strike");
        add(self.caps != other.caps, "caps");
        add(self.vert != other.vert, "vertical_align");
        add(self.color != other.color, "color");
        add(self.highlight != other.highlight, "highlight");
        add(self.size != other.size, "size");
        add(self.font != other.font, "font");
        add(self.style != other.style, "style");
        add(self.hidden != other.hidden, "hidden");
        out.extend(detail_axes(&other.detail, &self.detail));
        out
    }
}

/// A tab stop: (alignment, position in twips or as written, leader).
pub type TabStop = (String, String, String);

/// Paragraph formatting, from `w:pPr`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ParaFmt {
    pub style: Option<String>,
    pub align: Option<String>,
    pub ind_left: Option<i64>,
    pub ind_right: Option<i64>,
    pub ind_first: Option<i64>,
    pub ind_hanging: Option<i64>,
    pub sp_before: Option<i64>,
    pub sp_after: Option<i64>,
    pub sp_line: Option<i64>,
    pub sp_rule: Option<String>,
    pub tabs: Vec<TabStop>,
    pub num_id: Option<String>,
    pub num_level: Option<i64>,
    pub detail: Vec<Prop>,
}

fn twips(v: Option<i64>) -> String {
    match v {
        None => "default".into(),
        Some(v) if v.abs() >= 57 => format!("{}cm", crate::text::fmt_g(v as f64 / 567.0, 2)),
        Some(v) => format!("{v}tw"),
    }
}

fn num_label(num_id: &Option<String>, level: Option<i64>) -> String {
    match num_id.as_deref() {
        None | Some("") => "none".into(),
        Some(id) => format!("list {id} level {}", level.unwrap_or(0) + 1),
    }
}

impl ParaFmt {
    pub fn axes_vs(&self, other: &ParaFmt) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut add = |differs: bool, axis: &str| {
            if differs {
                out.insert(axis.to_string());
            }
        };
        add(self.style != other.style, "style");
        add(self.align != other.align, "alignment");
        add(
            self.ind_left != other.ind_left
                || self.ind_right != other.ind_right
                || self.ind_first != other.ind_first
                || self.ind_hanging != other.ind_hanging,
            "indentation",
        );
        add(
            self.sp_before != other.sp_before
                || self.sp_after != other.sp_after
                || self.sp_line != other.sp_line
                || self.sp_rule != other.sp_rule,
            "spacing",
        );
        add(self.tabs != other.tabs, "tabs");
        add(
            self.num_id != other.num_id || self.num_level != other.num_level,
            "numbering",
        );
        out.extend(detail_axes(&other.detail, &self.detail));
        out
    }

    /// What changed from `other` (before) to `self`.
    pub fn describe_vs(&self, other: &ParaFmt, styles: &HashMap<String, String>) -> Vec<String> {
        let mut out = Vec::new();
        for (label, a, b) in [
            ("left indent", other.ind_left, self.ind_left),
            ("right indent", other.ind_right, self.ind_right),
            ("first line indent", other.ind_first, self.ind_first),
            ("hanging indent", other.ind_hanging, self.ind_hanging),
            ("space before", other.sp_before, self.sp_before),
            ("space after", other.sp_after, self.sp_after),
            ("line spacing", other.sp_line, self.sp_line),
        ] {
            if a != b {
                out.push(format!("{label} {} → {}", twips(a), twips(b)));
            }
        }
        if other.align != self.align {
            out.push(format!(
                "alignment {} → {}",
                other.align.as_deref().unwrap_or("default"),
                self.align.as_deref().unwrap_or("default")
            ));
        }
        if other.style != self.style {
            let name = |s: &Option<String>| -> String {
                let id = s.clone().unwrap_or_default();
                let n = styles.get(&id).cloned().unwrap_or(id);
                if n.is_empty() { "default".into() } else { n }
            };
            out.push(format!(
                "style {} → {}",
                name(&other.style),
                name(&self.style)
            ));
        }
        if other.sp_rule != self.sp_rule {
            out.push(format!(
                "line spacing rule {} → {}",
                other.sp_rule.as_deref().unwrap_or("default"),
                self.sp_rule.as_deref().unwrap_or("default")
            ));
        }
        if other.tabs != self.tabs {
            out.push(format!(
                "tab stops {} → {}",
                other.tabs.len(),
                self.tabs.len()
            ));
        }
        if (&other.num_id, other.num_level) != (&self.num_id, self.num_level) {
            out.push(format!(
                "numbering {} → {}",
                num_label(&other.num_id, other.num_level),
                num_label(&self.num_id, self.num_level)
            ));
        }
        out.extend(detail_changes(&other.detail, &self.detail));
        out
    }
}

#[derive(Debug, Clone)]
pub struct Run {
    pub text: String,
    pub len: usize,
    pub fmt: Rc<RunFmt>,
}

/// A tracked-change mark (`w:ins`/`w:del`): who changed what, and when.
#[derive(Debug, Clone)]
pub struct Revision {
    pub kind: &'static str,
    pub author: String,
    pub date: String,
    pub text: String,
}

/// An embedded picture, matched by the SHA-1 of its bytes (or of its address
/// when linked). `group` is the drawing of the paragraph it belongs to.
#[derive(Debug, Clone)]
pub struct Image {
    pub rel_id: String,
    pub digest: String,
    pub part: String,
    pub group: usize,
}

/// Kinds of things a paragraph carries besides text and pictures.
pub mod kind {
    pub const FOOTNOTE: &str = "footnote";
    pub const ENDNOTE: &str = "endnote";
    pub const TEXT_BOX: &str = "text box";
    pub const LINK: &str = "link";
    pub const LINK_ATTRIBUTE: &str = "link attribute";
    pub const FIELD: &str = "field";
    pub const FORM_FIELD: &str = "form field";
    pub const SYMBOL: &str = "symbol";
    pub const EQUATION: &str = "equation";
    pub const CONTENT_CONTROL: &str = "content control";
    pub const EMBEDDED_OBJECT: &str = "embedded object";
    pub const BREAK: &str = "break";
    pub const ELEMENT: &str = "element";
    pub const BOOKMARK: &str = "bookmark";
    pub const IMAGE: &str = "image";
    pub const DRAWING_CONTENT: &str = "drawing content";
    pub const IMAGE_SIZE: &str = "image size";
    pub const IMAGE_ALT_TEXT: &str = "image alt text";
    pub const IMAGE_TITLE: &str = "image title";
    pub const DRAWING: &str = "drawing";
    pub const HEADER: &str = "header";
    pub const FOOTER: &str = "footer";
}

/// What a paragraph carries besides text and pictures: link target, field
/// code, footnote text, text box text, picture size, symbol, page break.
/// `at`, `end` and `group` (where in the text, which drawing) stay out of
/// equality: editing text before a footnote moves the footnote without
/// changing it.
#[derive(Debug, Clone)]
pub struct Extra {
    pub kind: &'static str,
    pub value: String,
    pub sig: String,
    pub parts: Vec<Extra>,
    pub at: i64,
    pub end: i64,
    pub group: usize,
}

impl Extra {
    pub fn new(kind: &'static str, value: impl Into<String>) -> Extra {
        Extra {
            kind,
            value: value.into(),
            sig: String::new(),
            parts: Vec::new(),
            at: -1,
            end: -1,
            group: 0,
        }
    }
    pub fn at(mut self, at: usize) -> Extra {
        self.at = at as i64;
        self
    }
}

impl PartialEq for Extra {
    fn eq(&self, o: &Extra) -> bool {
        self.kind == o.kind && self.value == o.value && self.sig == o.sig && self.parts == o.parts
    }
}
impl Eq for Extra {}
impl std::hash::Hash for Extra {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.kind.hash(h);
        self.value.hash(h);
        self.sig.hash(h);
        self.parts.hash(h);
    }
}

/// Table, row and cell properties, apart from the paragraphs in the table.
#[derive(Debug, Clone, Default)]
pub struct Table {
    pub props: Vec<Prop>,
    pub rows: BTreeMap<usize, Vec<Prop>>,
    pub cells: BTreeMap<(usize, usize), Vec<Prop>>,
    pub hidden_rows: BTreeSet<usize>,
    pub n_rows: usize,
    pub n_cols: BTreeMap<usize, usize>,
}

/// One paragraph. Table cells are paragraphs with a `table_path`.
#[derive(Debug, Clone, Default)]
pub struct Block {
    pub index: usize,
    pub para_id: Option<String>,
    pub runs: Vec<Run>,
    pub text: String,
    pub chars: Vec<char>,
    pub images: Vec<Image>,
    pub extras: Vec<Extra>,
    pub style: Option<String>,
    pub style_name: Option<String>,
    pub outline_level: Option<i64>,
    pub num_id: Option<String>,
    pub num_level: Option<i64>,
    /// The list that actually numbers the paragraph: its own, or its style's.
    pub num_eff: Option<String>,
    pub align: Option<String>,
    pub pfmt: ParaFmt,
    pub table_path: Option<Vec<usize>>,
    /// Content controls and loose elements that wrap the paragraph.
    pub container: Vec<Prop>,
    /// Text that is the result of a field Word recomputes by itself.
    pub volatile: Vec<(usize, usize)>,
    pub has_revisions: bool,
    pub revisions: Vec<Revision>,
    pub is_heading: bool,
    /// Byte range of the paragraph element in the main part's text, for a
    /// body paragraph.
    pub xml: Option<std::ops::Range<usize>>,
    /// Where each piece of the text comes from in the main part.
    pub pieces: Vec<Piece>,
}

/// A piece of a paragraph's text and the XML that holds it: a `w:t`,
/// `w:tab`, `w:br`, `w:cr` or `w:noBreakHyphen` inside a run.
#[derive(Debug, Clone)]
pub struct Piece {
    /// Character offset in the paragraph text, and length.
    pub start: usize,
    pub len: usize,
    /// Byte ranges of the run and of the child element.
    pub run: std::ops::Range<usize>,
    pub child: std::ops::Range<usize>,
    /// Whether the run is a WordprocessingML run (`w:r`) that can be rewritten.
    pub editable: bool,
}

impl Block {
    pub fn len(&self) -> usize {
        self.chars.len()
    }
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }
    pub fn in_table(&self) -> bool {
        self.table_path.is_some()
    }
    pub fn norm(&self) -> String {
        crate::text::norm(&self.text)
    }
    pub fn blank(&self) -> bool {
        crate::text::is_blank(&self.text)
    }
    /// (text, formatting) of each non-empty run.
    pub fn fmt_signature(&self) -> Vec<(&str, &RunFmt)> {
        self.runs
            .iter()
            .filter(|r| !r.text.is_empty())
            .map(|r| (r.text.as_str(), &*r.fmt))
            .collect()
    }
    pub fn add_text(&mut self, text: &str, fmt: &Rc<RunFmt>) {
        let n = text.chars().count();
        match self.runs.last_mut() {
            Some(last) if *last.fmt == **fmt => {
                last.text.push_str(text);
                last.len += n;
            }
            _ => self.runs.push(Run {
                text: text.to_string(),
                len: n,
                fmt: fmt.clone(),
            }),
        }
        self.text.push_str(text);
        self.chars.extend(text.chars());
    }
}

#[derive(Debug, Clone, Default)]
pub struct Comment {
    pub cid: String,
    pub author: String,
    pub initials: String,
    pub date: String,
    pub paras: Vec<String>,
    pub para_id: Option<String>,
    pub durable_id: Option<String>,
    pub parent_para_id: Option<String>,
    /// The `cid` of the comment this one replies to.
    pub reply_to: Option<String>,
    pub done: bool,
    pub anchor_text: String,
    pub start_block: i64,
    pub end_block: i64,
    pub start_char: usize,
    pub end_char: usize,
    pub parent: Option<String>,
    pub children: Vec<String>,
    /// Anchored at a point (no range in the body).
    pub orphan: bool,
    /// The caller's identity for this comment's content, when it gives one.
    pub identity: Option<String>,
}

impl Comment {
    pub fn text(&self) -> String {
        self.paras.join("\n")
    }
    /// Stable address: durableId when there is one.
    pub fn key(&self) -> String {
        self.durable_id
            .clone()
            .unwrap_or_else(|| format!("cid:{}", self.cid))
    }
}

#[derive(Debug, Clone, Default)]
pub struct StyleDef {
    pub name: String,
    pub based: String,
    pub sig: String,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub name: String,
    /// The main part (usually `word/document.xml`).
    pub main_part: String,
    pub blocks: Vec<Block>,
    pub comments: Vec<Comment>,
    pub comment_index: HashMap<String, usize>,
    pub styles: HashMap<String, String>,
    pub has_revisions: bool,
    pub custom_props: BTreeMap<String, String>,
    /// Block index -> list number ("4.3").
    pub numbers: HashMap<usize, String>,
    /// Headers and footers, in reading order: label -> content.
    pub regions: Vec<(String, Extra)>,
    /// One entry per document section: size, margins, columns.
    pub pages: Vec<Vec<Prop>>,
    pub settings: Vec<Prop>,
    pub tables: BTreeMap<usize, Table>,
    pub style_defs: HashMap<String, StyleDef>,
    /// numId -> (definition signature, signature of what makes the number).
    pub num_defs: HashMap<String, (String, String)>,
    pub nums_used: BTreeSet<String>,
    pub theme_sig: String,
    pub styles_used: BTreeSet<String>,
    /// Every part of the package: name -> fingerprint.
    pub parts: BTreeMap<String, String>,
    pub parts_read: BTreeSet<String>,
    pub parts_fallback: BTreeSet<String>,
    pub links_unread: BTreeMap<String, Vec<(String, String)>>,
}

impl Document {
    /// How to cite a block: by its list number when it has one.
    pub fn label_of(&self, index: usize) -> String {
        match self.numbers.get(&index) {
            Some(n) => format!("item {n}"),
            None => format!("paragraph {}", index + 1),
        }
    }
    pub fn comment(&self, cid: &str) -> Option<&Comment> {
        self.comment_index.get(cid).map(|&i| &self.comments[i])
    }
    /// Comments in document order.
    pub fn ordered_comments(&self) -> Vec<&Comment> {
        let mut v: Vec<&Comment> = self.comments.iter().collect();
        v.sort_by_key(|c| {
            (
                if c.start_block >= 0 {
                    c.start_block
                } else {
                    i64::MAX
                },
                c.start_char,
            )
        });
        v
    }
}
