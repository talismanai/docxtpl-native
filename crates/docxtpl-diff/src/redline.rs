//! The comparison as a DOCX: the later version with its changes marked in
//! place, for reading in Word or as a PDF.
//!
//! Text that entered gets a green background, text that left comes back in
//! red with a strikethrough, and text that moved is amber (struck through
//! where it left). Paragraphs are rewritten run by run: a run that holds a
//! change is split where the change starts and ends, and every child that
//! is not text (pictures, fields, references, bookmarks) is kept as it was,
//! in its place. Removed paragraphs are rebuilt from the earlier version's
//! text and formatting, without its pictures, notes or list numbers.
//!
//! What is not marked: changes in headers, footers, notes and text boxes,
//! formatting-only changes and comment changes; the HTML view and the
//! changeset carry those.

use crate::align::PairOp;
use crate::diff::DocDiff;
use crate::model::{Block, Piece};
use crate::moves::SegOp;
use crate::render::pair_segments;
use crate::xml::{self, Node, W, ln};
use docxtplrs::package::Package;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Insert,
    Delete,
    MovedIn,
    MovedOut,
}

/// The order of `w:rPr` children in the schema (CT_RPr).
const RPR_ORDER: &[&str] = &[
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
];
const OVERRIDDEN: &[&str] = &["strike", "dstrike", "shd", "highlight"];

const GREEN: &str = "C6F6D5";
const RED: &str = "FED7D7";
const AMBER: &str = "FDECC8";

struct Writer<'s> {
    src: &'s str,
    prefix: String,
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl Writer<'_> {
    fn tag(&self, name: &str) -> String {
        if self.prefix.is_empty() {
            name.to_string()
        } else {
            format!("{}:{name}", self.prefix)
        }
    }

    fn el(&self, name: &str, attrs: &[(&str, &str)]) -> String {
        let a: String = attrs
            .iter()
            .map(|(k, v)| format!(r#" {}="{v}""#, self.tag(k)))
            .collect();
        format!("<{}{a}/>", self.tag(name))
    }

    /// A run's properties with a mark applied, children kept in schema order.
    fn rpr(&self, src: &str, rpr: Option<Node>, mark: Option<Mark>) -> String {
        let Some(mark) = mark else {
            return rpr.map(|n| src[n.range()].to_string()).unwrap_or_default();
        };
        let mut kids: Vec<(usize, String)> = Vec::new();
        if let Some(rpr) = rpr {
            for c in xml::kids(rpr) {
                let name = ln(c);
                if OVERRIDDEN.contains(&name) {
                    continue;
                }
                let order = if name == "rPrChange" {
                    1000
                } else {
                    RPR_ORDER.iter().position(|n| *n == name).unwrap_or(500)
                };
                kids.push((order, src[c.range()].to_string()));
            }
        }
        let pos = |n: &str| RPR_ORDER.iter().position(|x| *x == n).unwrap_or(500);
        let (fill, strike) = match mark {
            Mark::Insert => (GREEN, None),
            Mark::Delete => (RED, Some("strike")),
            Mark::MovedIn => (AMBER, None),
            Mark::MovedOut => (AMBER, Some("dstrike")),
        };
        if let Some(s) = strike {
            kids.push((pos(s), self.el(s, &[])));
        }
        kids.push((
            pos("shd"),
            self.el(
                "shd",
                &[("val", "clear"), ("color", "auto"), ("fill", fill)],
            ),
        ));
        kids.sort_by_key(|k| k.0);
        let inner: String = kids.into_iter().map(|k| k.1).collect();
        format!("<{0}>{inner}</{0}>", self.tag("rPr"))
    }

    /// Text as run children: `w:t`, with tabs and breaks as elements.
    fn text(&self, chars: &[char]) -> String {
        let mut out = String::new();
        let mut buf = String::new();
        let flush = |buf: &mut String, out: &mut String| {
            if !buf.is_empty() {
                out.push_str(&format!(
                    r#"<{0} xml:space="preserve">{1}</{0}>"#,
                    self.tag("t"),
                    escape(buf)
                ));
                buf.clear();
            }
        };
        for &c in chars {
            match c {
                '\t' => {
                    flush(&mut buf, &mut out);
                    out.push_str(&self.el("tab", &[]));
                }
                '\n' => {
                    flush(&mut buf, &mut out);
                    out.push_str(&self.el("br", &[]));
                }
                c => buf.push(c),
            }
        }
        flush(&mut buf, &mut out);
        out
    }

    fn run(&self, rpr: &str, body: &str) -> String {
        format!("<{0}>{rpr}{body}</{0}>", self.tag("r"))
    }
}

/// Nodes of a parsed part by their byte range.
fn by_range<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> HashMap<(usize, usize), Node<'a, 'i>> {
    doc.descendants()
        .filter(|n| n.is_element())
        .map(|n| ((n.range().start, n.range().end), n))
        .collect()
}

/// A deletion shown in the later version: text from the earlier one,
/// anchored at a character offset.
struct Deleted {
    at: usize,
    text: Vec<char>,
    mark: Mark,
}

/// Rewrite one paragraph of the later version: marks on character ranges
/// and deletions anchored at offsets. Returns edits on the source.
fn rewrite_paragraph(
    w: &Writer,
    nodes: &HashMap<(usize, usize), Node>,
    blk: &Block,
    marks: &[(usize, usize, Mark)],
    deleted: &[Deleted],
    edits: &mut Vec<(usize, usize, usize, String)>,
) {
    let src = w.src;
    let mark_at = |x: usize| marks.iter().find(|m| m.0 <= x && x < m.1).map(|m| m.2);
    // Each deletion goes to the first editable piece that touches its offset.
    let editable: Vec<&Piece> = blk.pieces.iter().filter(|p| p.editable).collect();
    let mut placed: HashMap<usize, Vec<&Deleted>> = HashMap::new();
    let mut orphans: Vec<&Deleted> = Vec::new();
    for d in deleted {
        match editable
            .iter()
            .position(|p| p.start <= d.at && d.at <= p.start + p.len)
        {
            Some(i) => placed.entry(i).or_default().push(d),
            None => orphans.push(d),
        }
    }
    // Runs to rewrite: those with a marked character or a placed deletion.
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (i, p) in editable.iter().enumerate() {
        let touched =
            placed.contains_key(&i) || (p.start..p.start + p.len).any(|x| mark_at(x).is_some());
        if touched && !runs.contains(&p.run) {
            runs.push(p.run.clone());
        }
    }
    for run_range in runs {
        let Some(run) = nodes.get(&(run_range.start, run_range.end)) else {
            continue;
        };
        let rpr_node = xml::find_w(*run, "rPr");
        let mut out = String::new();
        let mut group = String::new();
        let mut group_mark: Option<Mark> = None;
        let flush = |out: &mut String, group: &mut String, mark: Option<Mark>| {
            if !group.is_empty() {
                out.push_str(&w.run(&w.rpr(src, rpr_node, mark), group));
                group.clear();
            }
        };
        let emit_deleted = |out: &mut String, d: &Deleted| {
            out.push_str(&w.run(&w.rpr(src, rpr_node, Some(d.mark)), &w.text(&d.text)));
        };
        for child in xml::kids(*run) {
            if ln(child) == "rPr" {
                continue;
            }
            let piece = editable
                .iter()
                .position(|p| p.child == child.range() && p.run == run_range);
            let Some(pi) = piece else {
                // Not text: kept whole, with the run's own formatting.
                if group_mark.is_some() {
                    flush(&mut out, &mut group, group_mark);
                    group_mark = None;
                }
                group.push_str(&src[child.range()]);
                continue;
            };
            let p = editable[pi];
            let dels: Vec<&&Deleted> = placed
                .get(&pi)
                .map(|v| v.iter().collect())
                .unwrap_or_default();
            if ln(child) == "t" {
                let text: Vec<char> = xml::itertext(child).chars().collect();
                let mut k = 0;
                while k <= text.len() {
                    let x = p.start + k;
                    for d in dels.iter().filter(|d| d.at == x) {
                        flush(&mut out, &mut group, group_mark);
                        emit_deleted(&mut out, d);
                    }
                    if k == text.len() {
                        break;
                    }
                    let m = mark_at(x);
                    let mut e = k + 1;
                    while e < text.len()
                        && mark_at(p.start + e) == m
                        && !dels.iter().any(|d| d.at == p.start + e)
                    {
                        e += 1;
                    }
                    if m != group_mark {
                        flush(&mut out, &mut group, group_mark);
                        group_mark = m;
                    }
                    group.push_str(&w.text(&text[k..e]));
                    k = e;
                }
            } else {
                for d in dels.iter().filter(|d| d.at == p.start) {
                    flush(&mut out, &mut group, group_mark);
                    emit_deleted(&mut out, d);
                }
                let m = mark_at(p.start);
                if m != group_mark {
                    flush(&mut out, &mut group, group_mark);
                    group_mark = m;
                }
                group.push_str(&src[child.range()]);
                for d in dels.iter().filter(|d| d.at == p.start + p.len && p.len > 0) {
                    flush(&mut out, &mut group, group_mark);
                    emit_deleted(&mut out, d);
                }
            }
        }
        flush(&mut out, &mut group, group_mark);
        edits.push((run_range.start, run_range.end, 1, out));
    }
    // Deletions with nowhere to go (an empty paragraph): at its end.
    if !orphans.is_empty()
        && let Some(range) = &blk.xml
    {
        let body: String = orphans
            .iter()
            .map(|d| w.run(&w.rpr(src, None, Some(d.mark)), &w.text(&d.text)))
            .collect();
        let close = format!("</{}>", w.tag("p"));
        if src[range.clone()].ends_with(&close) {
            edits.push((range.end - close.len(), range.end - close.len(), 2, body));
        } else if src[range.clone()].ends_with("/>") {
            let head = &src[range.start..range.end - 2];
            edits.push((range.start, range.end, 1, format!("{head}>{body}{close}")));
        }
    }
}

/// A paragraph of the earlier version rebuilt as removed text.
fn removed_paragraph(
    wb: &Writer,
    a_src: &str,
    a_nodes: &HashMap<(usize, usize), Node>,
    blk: &Block,
    mark_of: &dyn Fn(usize) -> Mark,
) -> String {
    let mut ppr = String::new();
    if let Some(p) = blk
        .xml
        .as_ref()
        .and_then(|r| a_nodes.get(&(r.start, r.end)))
        && let Some(pr) = xml::find_w(*p, "pPr")
    {
        let inner: String = xml::kids(pr)
            .filter(|c| !matches!(ln(*c), "sectPr" | "numPr" | "pPrChange"))
            .map(|c| &a_src[c.range()])
            .collect();
        ppr = format!("<{0}>{inner}</{0}>", wb.tag("pPr"));
    }
    let mut body = String::new();
    for p in &blk.pieces {
        let run = if p.editable {
            a_nodes.get(&(p.run.start, p.run.end)).copied()
        } else {
            None
        };
        let rpr = run.and_then(|r| xml::find_w(r, "rPr"));
        let text: Vec<char> = blk.chars[p.start..(p.start + p.len).min(blk.len())].to_vec();
        // One run per mark change inside the piece.
        let mut k = 0;
        while k < text.len() {
            let m = mark_of(p.start + k);
            let mut e = k + 1;
            while e < text.len() && mark_of(p.start + e) == m {
                e += 1;
            }
            body.push_str(&wb.run(&wb.rpr(a_src, rpr, Some(m)), &wb.text(&text[k..e])));
            k = e;
        }
    }
    format!("<{0}>{ppr}{body}</{0}>", wb.tag("p"))
}

/// Build the marked DOCX from the two packages that were compared.
pub fn redline(d: &DocDiff, before: &[u8], after: &[u8]) -> Result<Vec<u8>, String> {
    let a_pkg = Package::from_bytes(before)?;
    let mut b_pkg = Package::from_bytes(after)?;
    let a_src = a_pkg
        .get(&d.a.main_part)
        .map(xml::source)
        .ok_or("the earlier version has no main part")?;
    let b_src = b_pkg
        .get(&d.b.main_part)
        .map(xml::source)
        .ok_or("the later version has no main part")?;
    let a_tree = xml::parse(&a_src)?;
    let b_tree = xml::parse(&b_src)?;
    let a_nodes = by_range(&a_tree);
    let b_nodes = by_range(&b_tree);
    let prefix = b_tree
        .root_element()
        .lookup_prefix(W)
        .unwrap_or("")
        .to_string();
    let wb = Writer {
        src: &b_src,
        prefix,
    };

    let mut edits: Vec<(usize, usize, usize, String)> = Vec::new();
    // Removed paragraphs wait for the next paragraph of the later version.
    let mut pending: Vec<String> = Vec::new();
    let mut last_end: Option<usize> = None;
    for pair in &d.alignment.pairs {
        let (a, b, segs) = pair_segments(d, pair);
        match (b, pair.op) {
            (Some(b), _) => {
                let Some(range) = b.xml.clone() else { continue };
                if !pending.is_empty() {
                    edits.push((range.start, range.start, 0, pending.concat()));
                    pending.clear();
                }
                last_end = Some(range.end);
                let mut marks = Vec::new();
                let mut deleted = Vec::new();
                for s in &segs {
                    match s.op {
                        SegOp::Insert if s.b1 > s.b0 => marks.push((s.b0, s.b1, Mark::Insert)),
                        SegOp::MovedIn if s.b1 > s.b0 => marks.push((s.b0, s.b1, Mark::MovedIn)),
                        SegOp::Delete | SegOp::MovedOut if s.a1 > s.a0 => {
                            if let Some(a) = a {
                                let text = a.chars[s.a0..s.a1.min(a.len())].to_vec();
                                let mark = if s.op == SegOp::Delete {
                                    Mark::Delete
                                } else {
                                    Mark::MovedOut
                                };
                                deleted.push(Deleted {
                                    at: s.b0.min(b.len()),
                                    text,
                                    mark,
                                });
                            }
                        }
                        _ => {}
                    }
                }
                if !marks.is_empty() || !deleted.is_empty() {
                    rewrite_paragraph(&wb, &b_nodes, b, &marks, &deleted, &mut edits);
                }
            }
            (None, op) => {
                let Some(a) = a else { continue };
                if a.blank() {
                    continue;
                }
                let moved = op == PairOp::Move;
                let ranges: Vec<(usize, usize, Mark)> = segs
                    .iter()
                    .filter(|s| s.a1 > s.a0)
                    .map(|s| {
                        (
                            s.a0,
                            s.a1,
                            if s.op == SegOp::MovedOut || moved {
                                Mark::MovedOut
                            } else {
                                Mark::Delete
                            },
                        )
                    })
                    .collect();
                let mark_of = |x: usize| {
                    ranges
                        .iter()
                        .find(|r| r.0 <= x && x < r.1)
                        .map(|r| r.2)
                        .unwrap_or(Mark::Delete)
                };
                pending.push(removed_paragraph(&wb, &a_src, &a_nodes, a, &mark_of));
            }
        }
    }
    if !pending.is_empty() {
        if let Some(end) = last_end {
            edits.push((end, end, 3, pending.concat()));
        } else if let Some(body) = b_tree
            .root_element()
            .children()
            .find(|n| xml::is(*n, W, "body"))
        {
            let close = format!("</{}>", wb.tag("body"));
            let at = if b_src[body.range()].ends_with(&close) {
                body.range().end - close.len()
            } else {
                body.range().end
            };
            edits.push((at, at, 3, pending.concat()));
        }
    }
    edits.sort_by_key(|e| (e.0, e.2));
    let mut out =
        String::with_capacity(b_src.len() + edits.iter().map(|e| e.3.len()).sum::<usize>());
    let mut cursor = 0;
    for (start, end, _, text) in edits {
        if start < cursor {
            continue;
        }
        out.push_str(&b_src[cursor..start]);
        out.push_str(&text);
        cursor = end;
    }
    out.push_str(&b_src[cursor..]);
    xml::parse(&out).map_err(|e| format!("the marked document is not well-formed XML: {e}"))?;
    b_pkg.set(&d.b.main_part, out.into_bytes());
    b_pkg.to_bytes()
}
