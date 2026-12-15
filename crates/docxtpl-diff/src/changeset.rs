//! The changeset: the single source of truth about what changed.
//!
//! Every change has a stable id (from the paragraph's `w14:paraId` or the
//! comment's `durableId`, not from a position), a class, a subclass (the
//! exact axis) and a severity. The HTML view, the text summary and the
//! bindings all read this; nothing else decides what a change is.

use crate::align::{Pair, PairOp};
use crate::diff::{DocDiff, para_fmt_pair};
use crate::inline;
use crate::jinja;
use crate::model::{Block, Comment, Document, kind};
use crate::moves;
use crate::outside::{COMMENT, COSMETIC, FORMAT, LOGIC, METADATA, STRUCTURE, SUBSTANTIVE, TEXT};
use crate::seqmatch::{self, Tag};
use crate::text::{clip, collapse, is_blank};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

pub const CLASSES: &[&str] = &[
    TEXT,
    LOGIC,
    FORMAT,
    STRUCTURE,
    COMMENT,
    crate::outside::PROPERTY,
];
pub const SEVERITIES: &[&str] = &[SUBSTANTIVE, COSMETIC, METADATA];

pub fn subclass_label(s: &str) -> String {
    match s {
        "word" => "word changed",
        "whitespace" => "whitespace",
        "case" => "upper/lower case",
        "punctuation" => "punctuation",
        "accents" => "accents",
        "condition" => "condition",
        "variable" => "variable",
        "block" => "block",
        "expression" => "expression",
        "font" => "font",
        "bold" => "bold",
        "italic" => "italic",
        "underline" => "underline",
        "strike" => "strikethrough",
        "caps" => "capitals",
        "vertical_align" => "superscript/subscript",
        "color" => "color",
        "highlight" => "highlight",
        "size" => "size",
        "style" => "style",
        "alignment" => "alignment",
        "indentation" => "indentation",
        "spacing" => "spacing",
        "tabs" => "tab stops",
        "numbering" => "numbering",
        "paragraph" => "paragraph",
        "move" => "move",
        "image" => "image",
        "text" => "comment text",
        "anchor" => "anchor",
        "reply" => "reply thread",
        "resolved" => "resolved",
        "author" => "author",
        "date" => "date",
        "orphan" => "orphaned",
        "note" => "footnote",
        "text_box" => "text box",
        "link" => "link",
        "field" => "field",
        "element" => "element",
        "header" => "header",
        "footer" => "footer",
        "page" => "page",
        "table" => "table",
        "image_format" => "image size and position",
        "theme" => "theme",
        "property" => "file property",
        "part" => "file part",
        "hidden" => "hidden text",
        "other_format" => "other formatting",
        "paragraph_format" => "paragraph formatting",
        "settings" => "document settings",
        "control" => "content control",
        "unclassified" => "unclassified",
        other => other,
    }
    .to_string()
}

fn enumerate(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        n => format!("{} and {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

const PUNCT: &[char] = &[
    '.', ',', ';', ':', '!', '?', '…', '"', '\'', '“', '”', '‘', '’', '«', '»', '(', ')', '[', ']',
    '—', '–', '-',
];

fn numbers(s: &str) -> Vec<String> {
    // `[-+]?\d[\d.,:/-]*\d|[-+]?\d`
    let c: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let sign = matches!(c[i], '-' | '+') && i + 1 < c.len() && is_digit(c[i + 1]);
        let start = i;
        let d = if sign { i + 1 } else { i };
        if d < c.len() && is_digit(c[d]) {
            let mut e = d + 1;
            let mut last_digit = d;
            while e < c.len() && (is_digit(c[e]) || matches!(c[e], '.' | ',' | ':' | '/' | '-')) {
                if is_digit(c[e]) {
                    last_digit = e;
                }
                e += 1;
            }
            out.push(c[start..=last_digit].iter().collect());
            i = last_digit + 1;
        } else {
            i += 1;
        }
    }
    out
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

fn deaccent(s: &str) -> String {
    s.nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect()
}

/// Which axis separates two texts, and how much that matters. Whitespace and
/// case change looks; punctuation and accents keep a name of their own but
/// change meaning; a sign that changes a number is a word change.
pub fn text_axis(a: &str, b: &str) -> (&'static str, &'static str) {
    let (ca, cb) = (collapse(a), collapse(b));
    if ca == cb {
        return ("whitespace", COSMETIC);
    }
    if ca.to_lowercase() == cb.to_lowercase() {
        return ("case", COSMETIC);
    }
    let strip = |s: &str| s.chars().filter(|c| !PUNCT.contains(c)).collect::<String>();
    if strip(&ca) == strip(&cb) && numbers(&ca) == numbers(&cb) {
        return ("punctuation", SUBSTANTIVE);
    }
    if deaccent(&ca).to_lowercase() == deaccent(&cb).to_lowercase() {
        return ("accents", SUBSTANTIVE);
    }
    ("word", SUBSTANTIVE)
}

fn short(tag: &str, width: usize) -> String {
    clip(tag, width)
}

pub struct LogicChange {
    pub subclass: &'static str,
    pub label: String,
    pub detail: String,
}

fn block_label(tags: &[String], added: bool) -> String {
    let verb = if added { "added" } else { "removed" };
    if tags.len() > 1 {
        return format!("{} tags {verb}", tags.len());
    }
    let tag = &tags[0];
    match jinja::kind_of(tag) {
        jinja::Kind::Output => format!("Variable {} {verb}", short(tag, 28)),
        jinja::Kind::Note => format!("Note {} {verb}", short(tag, 28)),
        jinja::Kind::Logic => format!("Block {} {verb}", short(tag, 28)),
    }
}

/// Did the Jinja logic of this paragraph change, and how?
pub fn logic_axis(a: &str, b: &str) -> Option<LogicChange> {
    let (la, lb) = (jinja::logic_of(a), jinja::logic_of(b));
    if la == lb {
        return None;
    }
    let (mut added, mut removed, mut pairs) = (Vec::new(), Vec::new(), Vec::new());
    for o in seqmatch::opcodes(&la, &lb) {
        match o.tag {
            Tag::Equal => {}
            Tag::Insert => added.extend(lb[o.j1..o.j2].iter().cloned()),
            Tag::Delete => removed.extend(la[o.i1..o.i2].iter().cloned()),
            Tag::Replace => {
                let matched = inline::pair_tags(&la, &lb, o.i1, o.i2, o.j1, o.j2);
                pairs.extend(matched.iter().map(|&(i, j)| (la[i].clone(), lb[j].clone())));
                let done_a: HashSet<usize> = matched.iter().map(|p| p.0).collect();
                let done_b: HashSet<usize> = matched.iter().map(|p| p.1).collect();
                removed.extend(
                    (o.i1..o.i2)
                        .filter(|i| !done_a.contains(i))
                        .map(|i| la[i].clone()),
                );
                added.extend(
                    (o.j1..o.j2)
                        .filter(|j| !done_b.contains(j))
                        .map(|j| lb[j].clone()),
                );
            }
        }
    }
    let mut bits: Vec<String> = pairs
        .iter()
        .take(2)
        .map(|(x, y)| inline::summarize(x, y, 90))
        .collect();
    bits.extend(
        added
            .iter()
            .take(2)
            .map(|t| format!("[+{}+]", short(t, 54))),
    );
    bits.extend(
        removed
            .iter()
            .take(2)
            .map(|t| format!("[-{}-]", short(t, 54))),
    );
    let detail = bits.join(" · ");
    if !pairs.is_empty() && added.is_empty() && removed.is_empty() {
        let (old_tag, new_tag) = &pairs[0];
        let (va, vb) = (jinja::names(old_tag).0, jinja::names(new_tag).0);
        let st = jinja::statement(new_tag);
        let gone: Vec<String> = va.difference(&vb).cloned().collect();
        let came: Vec<String> = vb.difference(&va).cloned().collect();
        if !gone.is_empty() && !came.is_empty() {
            return Some(LogicChange {
                subclass: "variable",
                label: format!("Variable: {} → {}", gone.join(", "), came.join(", ")),
                detail,
            });
        }
        if st == "if" || st == "elif" {
            return Some(LogicChange {
                subclass: "condition",
                label: "Condition changed".into(),
                detail,
            });
        }
        if jinja::kind_of(new_tag) == jinja::Kind::Output {
            return Some(LogicChange {
                subclass: "variable",
                label: "Displayed variable changed".into(),
                detail,
            });
        }
        return Some(LogicChange {
            subclass: "expression",
            label: "Expression changed".into(),
            detail,
        });
    }
    if !added.is_empty() && removed.is_empty() && pairs.is_empty() {
        return Some(LogicChange {
            subclass: "block",
            label: block_label(&added, true),
            detail,
        });
    }
    if !removed.is_empty() && added.is_empty() && pairs.is_empty() {
        return Some(LogicChange {
            subclass: "block",
            label: block_label(&removed, false),
            detail,
        });
    }
    Some(LogicChange {
        subclass: "expression",
        label: "Logic changed".into(),
        detail,
    })
}

/// The title of the nearest heading above a block: the hunk header.
pub fn section_of(doc: &Document, index: usize) -> String {
    if doc.blocks.is_empty() {
        return String::new();
    }
    for i in (0..=index.min(doc.blocks.len() - 1)).rev() {
        let b = &doc.blocks[i];
        if b.is_heading && !b.blank() {
            return collapse(&b.text).chars().take(70).collect();
        }
    }
    String::new()
}

#[derive(Debug, Clone, Serialize)]
pub struct Where {
    pub side: &'static str,
    pub block: i64,
    pub para_id: Option<String>,
    /// The list number of the paragraph, when it has one.
    pub number: String,
    pub label: String,
    pub section: String,
    pub in_table: bool,
}

impl Default for Where {
    fn default() -> Where {
        Where {
            side: "b",
            block: -1,
            para_id: None,
            number: String::new(),
            label: String::new(),
            section: String::new(),
            in_table: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Ref {
    pub label: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Move {
    /// "sentence" or "paragraph".
    pub kind: &'static str,
    pub from: Ref,
    pub to: Ref,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParagraphRef {
    pub label: String,
    pub quote: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CommentInfo {
    pub key: String,
    pub cid: String,
    pub durable_id: Option<String>,
    pub identity: Option<String>,
    pub author: String,
    pub date: String,
    pub done: bool,
    pub anchor: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_before: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub id: String,
    #[serde(rename = "class")]
    pub cls: &'static str,
    pub subclass: String,
    pub axes: Vec<String>,
    pub severity: &'static str,
    /// add, del, mod or move.
    pub action: &'static str,
    pub label: String,
    /// Tool vocabulary describing the change.
    pub detail: String,
    /// Text copied from the document, word for word.
    pub quote: String,
    #[serde(rename = "where")]
    pub location: Where,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub before: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub after: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<CommentInfo>,
    /// The view node the change points at.
    pub target: String,
    /// Other view nodes the change covers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paragraphs: Vec<ParagraphRef>,
    #[serde(rename = "move", skip_serializing_if = "Option::is_none")]
    pub moved: Option<Move>,
    #[serde(skip)]
    pub order: (usize, usize),
}

impl Change {
    fn new(
        id: String,
        cls: &'static str,
        subclass: &str,
        severity: &'static str,
        action: &'static str,
        label: String,
    ) -> Change {
        Change {
            id,
            cls,
            subclass: subclass.into(),
            axes: vec![subclass.into()],
            severity,
            action,
            label,
            detail: String::new(),
            quote: String::new(),
            location: Where::default(),
            before: String::new(),
            after: String::new(),
            author: String::new(),
            date: String::new(),
            comment: None,
            target: String::new(),
            nodes: Vec::new(),
            paragraphs: Vec::new(),
            moved: None,
            order: (0, 0),
        }
    }
    pub fn subclass_label(&self) -> String {
        enumerate(
            &self
                .axes
                .iter()
                .map(|a| subclass_label(a))
                .collect::<Vec<_>>(),
        )
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Stats {
    pub paragraphs_before: usize,
    pub paragraphs_after: usize,
    pub comments_before: usize,
    pub comments_after: usize,
    pub body_identical: bool,
    pub tracked_changes: bool,
    pub name_before: String,
    pub name_after: String,
    pub comments_unchanged: usize,
    /// Parts that differ and stay out of the comparison on purpose.
    pub ignored_parts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Counts {
    pub total: usize,
    pub by_class: BTreeMap<String, usize>,
    pub by_subclass: BTreeMap<String, usize>,
    pub by_severity: BTreeMap<String, usize>,
    pub by_action: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Default)]
pub struct ChangeSet {
    pub changes: Vec<Change>,
    pub stats: Stats,
    /// Sentence move number -> change id.
    pub sentence_move_ids: HashMap<usize, String>,
}

impl ChangeSet {
    pub fn by_id(&self, id: &str) -> Option<&Change> {
        self.changes.iter().find(|c| c.id == id)
    }
    pub fn counts(&self) -> Counts {
        let mut c = Counts {
            total: self.changes.len(),
            ..Counts::default()
        };
        for ch in &self.changes {
            *c.by_class.entry(ch.cls.into()).or_default() += 1;
            *c.by_subclass.entry(ch.subclass.clone()).or_default() += 1;
            *c.by_severity.entry(ch.severity.into()).or_default() += 1;
            *c.by_action.entry(ch.action.into()).or_default() += 1;
        }
        c
    }
    /// View node -> ids of the changes on it.
    pub fn targets(&self) -> HashMap<String, Vec<String>> {
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for c in &self.changes {
            if !c.target.is_empty() {
                out.entry(c.target.clone()).or_default().push(c.id.clone());
            }
            for n in &c.nodes {
                out.entry(n.clone()).or_default().push(c.id.clone());
            }
        }
        out
    }
}

fn node(side: &str, index: usize) -> String {
    format!("u-{side}-{index}")
}

fn snip(text: &str, n: usize) -> String {
    clip(text, n)
}

fn span_label(first: &str, last: &str) -> String {
    for (one, many) in [("paragraph ", "paragraphs "), ("item ", "items ")] {
        if let (Some(x), Some(y)) = (first.strip_prefix(one), last.strip_prefix(one)) {
            return format!("{many}{x}–{y}");
        }
    }
    format!("{first} – {last}")
}

fn adjacent(doc: &Document, i: usize, j: usize) -> bool {
    i < j && (i + 1..j).all(|k| doc.blocks[k].blank())
}

/// What paragraphs carry besides text, and the text that carries.
fn carried(blocks: &[&Block]) -> (String, String) {
    let mut bits = Vec::new();
    let mut texts = Vec::new();
    let n: usize = blocks.iter().map(|b| b.images.len()).sum();
    if n > 0 {
        bits.push(if n == 1 {
            "1 image".to_string()
        } else {
            format!("{n} images")
        });
    }
    for (k, one, many) in [
        (kind::FOOTNOTE, "footnote", "footnotes"),
        (kind::ENDNOTE, "endnote", "endnotes"),
        (kind::TEXT_BOX, "text box", "text boxes"),
        (kind::LINK, "link", "links"),
        (kind::FIELD, "field", "fields"),
        (kind::EMBEDDED_OBJECT, "embedded object", "embedded objects"),
    ] {
        let found: Vec<&crate::model::Extra> = blocks
            .iter()
            .flat_map(|b| b.extras.iter())
            .filter(|e| e.kind == k)
            .collect();
        if found.is_empty() {
            continue;
        }
        bits.push(format!(
            "{} {}",
            found.len(),
            if found.len() == 1 { one } else { many }
        ));
        if matches!(k, kind::FOOTNOTE | kind::ENDNOTE | kind::TEXT_BOX) {
            texts.extend(
                found
                    .iter()
                    .filter(|e| !is_blank(&e.value))
                    .map(|e| format!("[{k}] {}", e.value)),
            );
        }
    }
    if blocks.iter().any(|b| b.runs.iter().any(|r| r.fmt.hidden)) {
        bits.push("hidden text".into());
    }
    (
        if bits.is_empty() {
            String::new()
        } else {
            format!("with {}", enumerate(&bits))
        },
        texts.join("\n"),
    )
}

/// The paragraph text without what Word recomputes by itself.
fn steady(blk: &Block) -> String {
    let mut out = String::new();
    let mut pos = 0;
    for &(s, e) in &blk.volatile {
        out.extend(&blk.chars[pos.min(s)..s]);
        pos = e;
    }
    out.extend(&blk.chars[pos.min(blk.len())..]);
    out
}

struct Builder<'d> {
    d: &'d DocDiff,
    changes: Vec<Change>,
    seen: HashMap<String, usize>,
    pos_a: HashMap<usize, usize>,
    pos_b: HashMap<usize, usize>,
    sentence_move_ids: HashMap<usize, String>,
}

impl<'d> Builder<'d> {
    fn uid(&mut self, base: String) -> String {
        let n = self.seen.entry(base.clone()).or_insert(0);
        *n += 1;
        if *n == 1 { base } else { format!("{base}#{n}") }
    }
    fn doc(&self, side: &str) -> &'d Document {
        let d: &'d DocDiff = self.d;
        if side == "b" { &d.b } else { &d.a }
    }
    fn block_key(blk: &Block, side: &str) -> String {
        match &blk.para_id {
            Some(p) => format!("p:{p}"),
            None => format!("p:{side}{}", blk.index),
        }
    }
    fn location(&self, blk: &Block, side: &'static str) -> Where {
        let doc = self.doc(side);
        Where {
            side,
            block: blk.index as i64,
            para_id: blk.para_id.clone(),
            number: doc.numbers.get(&blk.index).cloned().unwrap_or_default(),
            label: doc.label_of(blk.index),
            section: section_of(doc, blk.index),
            in_table: blk.in_table(),
        }
    }
    fn order_for(&self, blk: Option<&Block>, side: &str) -> (usize, usize) {
        match blk {
            None => (1_000_000, self.changes.len()),
            Some(b) => (
                *(if side == "b" {
                    &self.pos_b
                } else {
                    &self.pos_a
                })
                .get(&b.index)
                .unwrap_or(&1_000_000),
                self.changes.len(),
            ),
        }
    }
    fn a(&self, p: &Pair) -> &'d Block {
        let d: &'d DocDiff = self.d;
        &d.a.blocks[p.a.unwrap_or(0)]
    }
    fn b(&self, p: &Pair) -> &'d Block {
        let d: &'d DocDiff = self.d;
        &d.b.blocks[p.b.unwrap_or(0)]
    }

    fn body(&mut self) {
        let d: &'d DocDiff = self.d;
        let pairs = &d.alignment.pairs;
        let consumed = &d.sentence_moves.consumed;
        let mut i = 0;
        while i < pairs.len() {
            if consumed.contains(&i) {
                i += 1;
            } else if matches!(pairs[i].op, PairOp::Insert | PairOp::Delete) {
                i = self.run(i);
            } else {
                self.pair(&pairs[i]);
                i += 1;
            }
        }
        self.paragraph_moves();
        self.sentence_moves();
    }

    fn pair(&mut self, p: &Pair) {
        match p.op {
            PairOp::Equal => {
                if p.a.is_some() && p.b.is_some() && self.a(p).text != self.b(p).text {
                    self.changed(self.a(p), self.b(p));
                }
            }
            PairOp::Changed => self.changed(self.a(p), self.b(p)),
            PairOp::Insert => self.whole(self.b(p), "b", "add", "Paragraph added"),
            PairOp::Delete => self.whole(self.a(p), "a", "del", "Paragraph removed"),
            PairOp::Move => {}
        }
    }

    /// Consecutive paragraphs that arrived (or left) are one change.
    fn run(&mut self, start: usize) -> usize {
        let d: &'d DocDiff = self.d;
        let pairs = &d.alignment.pairs;
        let consumed = &d.sentence_moves.consumed;
        let op = pairs[start].op;
        let side = if op == PairOp::Insert { "b" } else { "a" };
        let mut blocks: Vec<&Block> = Vec::new();
        let mut blanks: Vec<usize> = Vec::new();
        let mut i = start;
        while i < pairs.len() {
            let p = &pairs[i];
            if p.op == op && !consumed.contains(&i) {
                let blk = if side == "b" { self.b(p) } else { self.a(p) };
                if blk.is_heading && !blk.blank() && blocks.iter().any(|b| !b.blank()) {
                    break;
                }
                blocks.push(blk);
                i += 1;
                continue;
            }
            let mut j = i;
            while j < pairs.len()
                && pairs[j].op == PairOp::Equal
                && self.a(&pairs[j]).blank()
                && self.b(&pairs[j]).blank()
            {
                j += 1;
            }
            if j == i || j >= pairs.len() || pairs[j].op != op || consumed.contains(&j) {
                break;
            }
            blanks.extend(i..j);
            i = j;
        }
        if blocks.iter().filter(|b| !b.blank()).count() < 2 {
            for p in &pairs[start..i] {
                self.pair(p);
            }
            return i;
        }
        self.block(&blocks, side);
        for k in blanks {
            self.pair(&pairs[k]);
        }
        i
    }

    fn prose(&self, blk: &Block, side: &str) -> String {
        let d: &'d DocDiff = self.d;
        let sm = &d.sentence_moves;
        let spans = if side == "a" {
            sm.outs(blk.index)
        } else {
            sm.ins(blk.index)
        };
        moves::residual(&d.sentences, &blk.chars, &spans)
    }

    fn revision(blk: &Block, kind_: Option<&str>) -> (String, String) {
        blk.revisions
            .iter()
            .find(|r| kind_.is_none_or(|k| r.kind == k))
            .map(|r| (r.author.clone(), r.date.clone()))
            .unwrap_or_default()
    }

    fn block(&mut self, blocks: &[&'d Block], side: &'static str) {
        let action = if side == "b" { "add" } else { "del" };
        let doc = self.doc(side);
        let (first, last) = (blocks[0], blocks[blocks.len() - 1]);
        let texts: Vec<&Block> = blocks
            .iter()
            .copied()
            .filter(|b| !is_blank(&self.prose(b, side)))
            .collect();
        let (author, date) =
            Self::revision(first, Some(if action == "add" { "ins" } else { "del" }));
        let mut location = self.location(first, side);
        location.label = span_label(&doc.label_of(first.index), &doc.label_of(last.index));
        let mut full = texts
            .iter()
            .map(|b| self.prose(b, side))
            .collect::<Vec<_>>()
            .join("\n");
        let with_jinja = texts.iter().filter(|b| jinja::has_tag(&b.text)).count();
        let mut detail = format!("{} paragraphs", texts.len());
        if with_jinja > 0 {
            detail.push_str(&format!(" · {with_jinja} with Jinja"));
        }
        let (car, car_text) = carried(blocks);
        if !car.is_empty() {
            detail.push_str(&format!(" · {car}"));
            full = [full, car_text]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
        }
        let id = self.uid(format!("{}:paragraph", Self::block_key(first, side)));
        let mut c = Change::new(
            id,
            STRUCTURE,
            "paragraph",
            SUBSTANTIVE,
            action,
            format!(
                "Text block {}",
                if action == "add" { "added" } else { "removed" }
            ),
        );
        c.detail = detail;
        c.quote = snip(
            texts
                .first()
                .map(|b| b.text.as_str())
                .unwrap_or(&first.text),
            160,
        );
        c.location = location;
        if action == "del" {
            c.before = full
        } else {
            c.after = full
        }
        c.author = author;
        c.date = date;
        c.target = node(side, first.index);
        c.nodes = blocks[1..].iter().map(|b| node(side, b.index)).collect();
        c.paragraphs = texts
            .iter()
            .map(|b| ParagraphRef {
                label: doc.label_of(b.index),
                quote: snip(&b.text, 160),
                target: node(side, b.index),
            })
            .collect();
        c.order = self.order_for(Some(first), side);
        self.changes.push(c);
    }

    /// A changed paragraph gives up to two changes: its logic and its text.
    fn changed(&mut self, a: &'d Block, b: &'d Block) {
        let d: &'d DocDiff = self.d;
        let (author, date) = Self::revision(b, None);
        let base = |me: &Self, mut c: Change| -> Change {
            c.location = me.location(b, "b");
            c.before = a.text.clone();
            c.after = b.text.clone();
            c.author = author.clone();
            c.date = date.clone();
            c.target = node("b", b.index);
            c.order = me.order_for(Some(b), "b");
            c
        };
        if (!a.volatile.is_empty() || !b.volatile.is_empty()) && steady(a) == steady(b) {
            let id = self.uid(format!("{}:field", Self::block_key(b, "b")));
            let mut c = Change::new(
                id,
                STRUCTURE,
                "field",
                METADATA,
                "mod",
                "Field updated".into(),
            );
            c.detail = format!(
                "Word recomputes it · {}",
                inline::summarize(&a.text, &b.text, 100)
            );
            let c = base(self, c);
            self.changes.push(c);
            return;
        }
        let (mut a_text, mut b_text) = (a.text.clone(), b.text.clone());
        let sm = &d.sentence_moves;
        let (outs, ins) = (sm.outs(a.index), sm.ins(b.index));
        if !outs.is_empty() || !ins.is_empty() {
            a_text = moves::residual(&d.sentences, &a.chars, &outs);
            b_text = moves::residual(&d.sentences, &b.chars, &ins);
            if moves::same_prose(&a_text, &b_text) {
                return;
            }
        }
        let logic = logic_axis(&a_text, &b_text);
        if let Some(l) = &logic {
            let id = self.uid(format!("{}:{}", Self::block_key(b, "b"), l.subclass));
            let mut c = Change::new(id, LOGIC, l.subclass, SUBSTANTIVE, "mod", l.label.clone());
            c.detail = l.detail.clone();
            let c = base(self, c);
            self.changes.push(c);
            a_text = jinja::strip(&a_text);
            b_text = jinja::strip(&b_text);
            if a_text == b_text {
                return;
            }
        }
        let (sub, sev) = text_axis(&a_text, &b_text);
        let id = self.uid(format!("{}:{sub}", Self::block_key(b, "b")));
        let label = if sub == "word" {
            "Text changed".to_string()
        } else {
            format!("Text: {}", subclass_label(sub))
        };
        let mut c = Change::new(id, TEXT, sub, sev, "mod", label);
        c.detail = inline::summarize(&a_text, &b_text, 120);
        let c = base(self, c);
        self.changes.push(c);
    }

    fn whole(&mut self, blk: &'d Block, side: &'static str, action: &'static str, label: &str) {
        let (author, date) = Self::revision(blk, Some(if action == "add" { "ins" } else { "del" }));
        let text = self.prose(blk, side);
        let pure = jinja::has_tag(&text) && is_blank(&jinja::strip(&text));
        let (cls, sub) = if pure {
            (LOGIC, "block")
        } else {
            (STRUCTURE, "paragraph")
        };
        let label = if pure {
            block_label(&jinja::tags(&text), action == "add")
        } else {
            label.to_string()
        };
        let (car, car_text) = carried(&[blk]);
        let full = [text.clone(), car_text.clone()]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let id = self.uid(format!("{}:{sub}", Self::block_key(blk, side)));
        let mut c = Change::new(id, cls, sub, SUBSTANTIVE, action, label);
        c.detail = car;
        c.quote = snip(if is_blank(&text) { &car_text } else { &text }, 160);
        c.location = self.location(blk, side);
        if action == "del" {
            c.before = full
        } else {
            c.after = full
        }
        c.author = author;
        c.date = date;
        c.target = node(side, blk.index);
        c.order = self.order_for(Some(blk), side);
        self.changes.push(c);
    }

    fn paragraph_moves(&mut self) {
        let d: &'d DocDiff = self.d;
        let pairs = &d.alignment.pairs;
        let mut groups: Vec<Vec<(&Block, &Block, f64)>> = Vec::new();
        for p in pairs {
            if p.op != PairOp::Move || p.a.is_none() || p.partner.is_none() {
                continue;
            }
            let Some(dest) = p.partner.and_then(|k| pairs[k].b) else {
                continue;
            };
            let (src, dst) = (&d.a.blocks[p.a.unwrap_or(0)], &d.b.blocks[dest]);
            let extend = groups.last().and_then(|g| g.last()).is_some_and(|last| {
                adjacent(&d.a, last.0.index, src.index) && adjacent(&d.b, last.1.index, dst.index)
            });
            if extend {
                if let Some(g) = groups.last_mut() {
                    g.push((src, dst, p.similarity));
                }
            } else {
                groups.push(vec![(src, dst, p.similarity)]);
            }
        }
        for g in groups {
            let src: Vec<&Block> = g.iter().map(|x| x.0).collect();
            let dst: Vec<&Block> = g.iter().map(|x| x.1).collect();
            let n = g.len();
            let (a, b) = (&d.a, &d.b);
            let frm = if n > 1 {
                span_label(&a.label_of(src[0].index), &a.label_of(src[n - 1].index))
            } else {
                a.label_of(src[0].index)
            };
            let to = if n > 1 {
                span_label(&b.label_of(dst[0].index), &b.label_of(dst[n - 1].index))
            } else {
                b.label_of(dst[0].index)
            };
            let mut detail = format!("{frm} → {to}");
            if n > 1 {
                detail = format!("{n} paragraphs · {detail}");
            }
            if g.iter().any(|x| x.2 < 1.0) {
                detail.push_str(" · with changes");
            }
            let mut location = self.location(dst[0], "b");
            if n > 1 {
                location.label = to.clone();
            }
            let origin: Vec<String> = src.iter().map(|x| node("a", x.index)).collect();
            let target: Vec<String> = dst.iter().map(|x| node("b", x.index)).collect();
            let id = self.uid(format!("{}:move", Self::block_key(src[0], "a")));
            let mut c = Change::new(
                id,
                STRUCTURE,
                "move",
                SUBSTANTIVE,
                "move",
                if n > 1 {
                    "Text block moved"
                } else {
                    "Paragraph moved"
                }
                .into(),
            );
            c.detail = detail;
            c.quote = snip(&dst[0].text, 160);
            c.location = location;
            c.before = src
                .iter()
                .map(|x| x.text.clone())
                .collect::<Vec<_>>()
                .join("\n");
            c.after = dst
                .iter()
                .map(|x| x.text.clone())
                .collect::<Vec<_>>()
                .join("\n");
            c.target = target[0].clone();
            c.nodes = target[1..]
                .iter()
                .cloned()
                .chain(origin.iter().cloned())
                .collect();
            if n > 1 {
                c.paragraphs = dst
                    .iter()
                    .map(|x| ParagraphRef {
                        label: b.label_of(x.index),
                        quote: snip(&x.text, 160),
                        target: node("b", x.index),
                    })
                    .collect();
            }
            c.moved = Some(Move {
                kind: "paragraph",
                from: Ref {
                    label: frm,
                    target: origin[0].clone(),
                },
                to: Ref {
                    label: to,
                    target: target[0].clone(),
                },
            });
            c.order = self.order_for(Some(dst[0]), "b");
            self.changes.push(c);
            for (x, y, _) in g {
                if x.text != y.text {
                    self.changed(x, y);
                }
            }
        }
    }

    fn sentence_moves(&mut self) {
        let d: &'d DocDiff = self.d;
        let al = &d.alignment;
        for (n, m) in d.sentence_moves.moves.iter().enumerate() {
            let (src, dst) = (&d.a.blocks[m.a_block], &d.b.blocks[m.b_block]);
            let origin = match al.a_to_b.get(&m.a_block) {
                Some(&kept) => node("b", kept),
                None => node("a", m.a_block),
            };
            let target = node("b", m.b_block);
            let (frm, to) = (d.a.label_of(m.a_block), d.b.label_of(m.b_block));
            let mut detail = if origin == target {
                format!("within {to}")
            } else {
                format!("{frm} → {to}")
            };
            if m.sentences > 1 {
                detail = format!("{} sentences · {detail}", m.sentences);
            }
            if m.similarity < 1.0 {
                detail.push_str(" · with changes");
            }
            let id = self.uid(format!("{}:move", Self::block_key(src, "a")));
            self.sentence_move_ids.insert(n, id.clone());
            let mut c = Change::new(
                id,
                STRUCTURE,
                "move",
                SUBSTANTIVE,
                "move",
                if m.sentences == 1 {
                    "Sentence moved"
                } else {
                    "Sentences moved"
                }
                .into(),
            );
            let arrived: String = dst.chars[m.b0..m.b1].iter().collect();
            c.detail = detail;
            c.quote = snip(&arrived, 160);
            c.location = self.location(dst, "b");
            c.before = src.chars[m.a0..m.a1].iter().collect();
            c.after = arrived;
            c.nodes = if origin != target {
                vec![origin.clone()]
            } else {
                Vec::new()
            };
            c.target = target.clone();
            c.moved = Some(Move {
                kind: "sentence",
                from: Ref {
                    label: frm,
                    target: origin,
                },
                to: Ref { label: to, target },
            });
            c.order = self.order_for(Some(dst), "b");
            self.changes.push(c);
        }
    }

    /// One formatting change per stretch, not one per axis.
    fn formats(&mut self) {
        let d: &'d DocDiff = self.d;
        for f in &d.format_changes {
            let blk = &d.b.blocks[f.b];
            let axes = if f.axes.is_empty() {
                vec!["format".to_string()]
            } else {
                f.axes.clone()
            };
            let id = self.uid(format!("{}:{}", Self::block_key(blk, "b"), axes[0]));
            let sev = if axes.iter().any(|a| a == "hidden") {
                SUBSTANTIVE
            } else {
                COSMETIC
            };
            let label = format!(
                "Format: {}",
                enumerate(&axes.iter().map(|a| subclass_label(a)).collect::<Vec<_>>())
            );
            let mut c = Change::new(id, FORMAT, &axes[0], sev, "mod", label);
            c.axes = axes;
            c.detail = f.detail.clone();
            c.location = self.location(blk, "b");
            c.target = node("b", blk.index);
            c.order = self.order_for(Some(blk), "b");
            self.changes.push(c);
        }
    }

    fn images(&mut self) {
        let d: &'d DocDiff = self.d;
        for im in &d.image_changes {
            let blk = &d.b.blocks[im.b];
            let (label, action) = match im.kind {
                "added" => ("Image added", "add"),
                "removed" => ("Image removed", "del"),
                _ => ("Image replaced", "mod"),
            };
            let id = self.uid(format!("{}:image", Self::block_key(blk, "b")));
            let mut c = Change::new(id, STRUCTURE, "image", SUBSTANTIVE, action, label.into());
            c.location = self.location(blk, "b");
            c.target = node("b", blk.index);
            c.order = self.order_for(Some(blk), "b");
            self.changes.push(c);
        }
    }

    fn comment_info(c: &Comment, other: Option<&Comment>) -> CommentInfo {
        CommentInfo {
            key: c.key(),
            cid: c.cid.clone(),
            durable_id: c.durable_id.clone(),
            identity: c.identity.clone(),
            author: c.author.clone(),
            date: c.date.clone(),
            done: c.done,
            anchor: collapse(&c.anchor_text),
            text: c.text(),
            anchor_before: other.map(|o| collapse(&o.anchor_text)),
            text_before: other.map(Comment::text),
        }
    }

    fn comment_where(&self, c: &Comment, side: &'static str) -> Where {
        let doc = self.doc(side);
        if c.start_block >= 0 && (c.start_block as usize) < doc.blocks.len() {
            self.location(&doc.blocks[c.start_block as usize], side)
        } else {
            Where {
                side,
                ..Where::default()
            }
        }
    }

    fn comment_order(&self, c: &Comment, side: &str) -> (usize, usize) {
        let pos = if c.start_block < 0 {
            None
        } else {
            (if side == "b" {
                &self.pos_b
            } else {
                &self.pos_a
            })
            .get(&(c.start_block as usize))
        };
        (pos.copied().unwrap_or(1_000_000), self.changes.len())
    }

    fn comments(&mut self) {
        let d: &'d DocDiff = self.d;
        for p in &d.comments.pairs {
            match (p.a, p.b) {
                (None, Some(j)) => {
                    self.comment_whole(&d.b.comments[j], "b", "add", "Comment added")
                }
                (Some(i), None) => {
                    self.comment_whole(&d.a.comments[i], "a", "del", "Comment removed")
                }
                (Some(i), Some(j)) if !p.changes.is_empty() => {
                    self.comment_changed(&d.a.comments[i], &d.b.comments[j], &p.changes)
                }
                _ => {}
            }
        }
    }

    fn comment_whole(
        &mut self,
        c: &Comment,
        side: &'static str,
        action: &'static str,
        label: &str,
    ) {
        let id = self.uid(format!("c:{}:comment", c.key()));
        let mut ch = Change::new(id, COMMENT, "text", SUBSTANTIVE, action, label.into());
        ch.detail = c.identity.clone().unwrap_or_default();
        ch.quote = snip(&c.text(), 120);
        ch.location = self.comment_where(c, side);
        if action == "del" {
            ch.before = c.text()
        } else {
            ch.after = c.text()
        }
        ch.author = c.author.clone();
        ch.date = c.date.clone();
        ch.comment = Some(Self::comment_info(c, None));
        ch.target = format!("cmt-{side}-{}", c.cid);
        ch.order = self.comment_order(c, side);
        self.changes.push(ch);
    }

    fn comment_changed(&mut self, a: &Comment, b: &Comment, changes: &[&'static str]) {
        for &ch in changes {
            let (sub, sev, label) = match ch {
                "text" => ("text", SUBSTANTIVE, "Comment: text changed"),
                "anchor" => ("anchor", SUBSTANTIVE, "Comment: anchor changed"),
                "orphan" => ("orphan", SUBSTANTIVE, "Comment: anchor deleted"),
                "moved" => ("move", SUBSTANTIVE, "Comment: moved to another paragraph"),
                "resolved" => ("resolved", SUBSTANTIVE, "Comment: resolved state changed"),
                "author" => ("author", METADATA, "Comment: author"),
                "date" => ("date", METADATA, "Comment: date"),
                "reply" => ("reply", SUBSTANTIVE, "Comment: reply thread changed"),
                other => (other, SUBSTANTIVE, "Comment changed"),
            };
            let (detail, before, after) = match ch {
                "text" => (
                    inline::summarize(&a.text(), &b.text(), 120),
                    a.text(),
                    b.text(),
                ),
                "anchor" => (
                    inline::summarize(&a.anchor_text, &b.anchor_text, 120),
                    a.anchor_text.clone(),
                    b.anchor_text.clone(),
                ),
                "author" if a.author != b.author => (
                    format!("{} → {}", or_dash(&a.author), or_dash(&b.author)),
                    a.author.clone(),
                    b.author.clone(),
                ),
                "author" => (
                    format!(
                        "initials {} → {}",
                        or_dash(&a.initials),
                        or_dash(&b.initials)
                    ),
                    a.initials.clone(),
                    b.initials.clone(),
                ),
                "reply" => (
                    if a.reply_to.is_none() {
                        "became a reply to another comment"
                    } else if b.reply_to.is_none() {
                        "is no longer a reply"
                    } else {
                        "now replies to another comment"
                    }
                    .into(),
                    String::new(),
                    String::new(),
                ),
                "resolved" => (
                    format!(
                        "{} → {}",
                        if a.done { "resolved" } else { "open" },
                        if b.done { "resolved" } else { "open" }
                    ),
                    if a.done { "True" } else { "False" }.into(),
                    if b.done { "True" } else { "False" }.into(),
                ),
                "orphan" => (
                    "the anchored text no longer exists".into(),
                    collapse(&a.anchor_text),
                    String::new(),
                ),
                "date" => (
                    format!("{} → {}", or_dash(&a.date), or_dash(&b.date)),
                    a.date.clone(),
                    b.date.clone(),
                ),
                "moved" => (
                    "now covers another paragraph".into(),
                    String::new(),
                    String::new(),
                ),
                _ => (String::new(), String::new(), String::new()),
            };
            let id = self.uid(format!("c:{}:{sub}", b.key()));
            let mut c = Change::new(id, COMMENT, sub, sev, "mod", label.into());
            c.detail = detail;
            c.quote = b.identity.clone().unwrap_or_default();
            c.location = self.comment_where(b, "b");
            c.before = before;
            c.after = after;
            c.author = b.author.clone();
            c.date = b.date.clone();
            c.comment = Some(Self::comment_info(b, Some(a)));
            c.target = format!("cmt-b-{}", b.cid);
            c.order = self.comment_order(b, "b");
            self.changes.push(c);
        }
    }

    fn outside(&mut self) {
        let d: &'d DocDiff = self.d;
        for o in &d.outside {
            let (blk, side): (Option<&Block>, &'static str) = match (o.b, o.a) {
                (Some(j), _) => (Some(&d.b.blocks[j]), "b"),
                (None, Some(i)) => (Some(&d.a.blocks[i]), "a"),
                _ => (None, "b"),
            };
            let (location, target, base) = match blk {
                Some(blk) => (
                    self.location(blk, side),
                    node(side, blk.index),
                    format!("{}:{}", Self::block_key(blk, side), o.key),
                ),
                None => (
                    Where {
                        side: "b",
                        label: o.location.clone(),
                        ..Where::default()
                    },
                    String::new(),
                    format!("d:{}", o.key),
                ),
            };
            let id = self.uid(base);
            let mut c = Change::new(id, o.cls, &o.key, o.severity, o.action, o.label.clone());
            c.detail = o.detail.clone();
            c.quote = o.quote.clone();
            c.location = location;
            c.before = o.before.clone();
            c.after = o.after.clone();
            c.target = target;
            c.order = self.order_for(blk, side);
            self.changes.push(c);
        }
    }

    fn differs(&self, a: &Block, b: &Block) -> bool {
        let d: &'d DocDiff = self.d;
        if a.text != b.text {
            return true;
        }
        let (fa, fb) = para_fmt_pair(a, b, &d.renumbered);
        fa != fb
            || a.fmt_signature() != b.fmt_signature()
            || a.extras != b.extras
            || a.container != b.container
            || a.images
                .iter()
                .map(|i| &i.digest)
                .ne(b.images.iter().map(|i| &i.digest))
    }

    /// No paragraph stays different without a change that points at it: the
    /// rules above decide how to name a difference, never whether it shows.
    fn audit(&mut self) {
        let d: &'d DocDiff = self.d;
        let mut covered: HashSet<String> = HashSet::new();
        for c in &self.changes {
            covered.insert(c.target.clone());
            covered.extend(c.nodes.iter().cloned());
        }
        let mut todo: Vec<(&Block, &'static str, &'static str, Option<&Block>)> = Vec::new();
        for p in &d.alignment.pairs {
            match (p.a, p.b) {
                (Some(_), Some(_)) => {}
                (_, Some(j)) => todo.push((&d.b.blocks[j], "b", "add", None)),
                (Some(i), None) => todo.push((&d.a.blocks[i], "a", "del", None)),
                (None, None) => {}
            }
        }
        for (x, y) in d.alignment.matched() {
            let (a, b) = (&d.a.blocks[x], &d.b.blocks[y]);
            if self.differs(a, b) {
                todo.push((b, "b", "mod", Some(a)));
            }
        }
        for (blk, side, action, other) in todo {
            let n = node(side, blk.index);
            if covered.contains(&n) {
                continue;
            }
            let old = other.or(if side == "a" { Some(blk) } else { None });
            let new = if side == "b" { Some(blk) } else { None };
            let id = self.uid(format!("{}:unclassified", Self::block_key(blk, side)));
            let mut c = Change::new(
                id,
                TEXT,
                "unclassified",
                SUBSTANTIVE,
                action,
                "Unclassified difference".into(),
            );
            c.detail = "the paragraph differs between the versions and no rule explained it".into();
            c.location = self.location(blk, side);
            c.before = old.map(|o| o.text.clone()).unwrap_or_default();
            c.after = new.map(|o| o.text.clone()).unwrap_or_default();
            c.target = n;
            c.order = self.order_for(Some(blk), side);
            self.changes.push(c);
        }
    }
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() { "—" } else { s }
}

pub fn build(d: &DocDiff) -> ChangeSet {
    let mut b = Builder {
        d,
        changes: Vec::new(),
        seen: HashMap::new(),
        pos_a: HashMap::new(),
        pos_b: HashMap::new(),
        sentence_move_ids: HashMap::new(),
    };
    for (n, p) in d.alignment.pairs.iter().enumerate() {
        if let Some(x) = p.b {
            b.pos_b.insert(x, n);
        }
        if let Some(x) = p.a {
            b.pos_a.insert(x, n);
        }
    }
    b.body();
    b.formats();
    b.images();
    b.comments();
    b.outside();
    b.audit();
    b.changes.sort_by_key(|c| c.order);
    ChangeSet {
        stats: Stats {
            paragraphs_before: d.a.blocks.len(),
            paragraphs_after: d.b.blocks.len(),
            comments_before: d.a.comments.len(),
            comments_after: d.b.comments.len(),
            body_identical: d.body_identical(),
            tracked_changes: d.a.has_revisions || d.b.has_revisions,
            name_before: d.a.name.clone(),
            name_after: d.b.name.clone(),
            comments_unchanged: d.comments.unchanged(),
            ignored_parts: d.ignored_parts.clone(),
        },
        changes: b.changes,
        sentence_move_ids: b.sentence_move_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_of_text() {
        assert_eq!(text_axis("a  b", "a b").0, "whitespace");
        assert_eq!(text_axis("Abc", "abc").0, "case");
        assert_eq!(text_axis("não, pague", "não pague").0, "punctuation");
        assert_eq!(text_axis("R$ 1.000,00", "R$ 100.000").0, "word");
        assert_eq!(text_axis("está", "esta").0, "accents");
        assert_eq!(text_axis("10%", "10").0, "word");
    }

    #[test]
    fn logic_axes() {
        assert_eq!(
            logic_axis("{% if a %}x", "{% if a and b %}x")
                .unwrap()
                .subclass,
            "condition"
        );
        assert_eq!(
            logic_axis("{{ a }}", "{{ b }}").unwrap().label,
            "Variable: a → b"
        );
        assert_eq!(
            logic_axis("x", "x{% set y = 1 %}").unwrap().label,
            "Block {% set y = 1 %} added"
        );
        assert!(logic_axis("{{ a }}", "{{  a }}").is_none());
    }
}
