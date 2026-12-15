//! The changeset as HTML: the new version of the document with the changes
//! marked in place, in one column (`unified`) or two (`side`).
//!
//! Every node carries the ids of the changes that touch it (`data-chg`) and
//! their classes and severities (`data-cls`, `data-sev`), so a viewer can
//! filter without another diff. Fidelity is for reading, not for pages: bold,
//! italic, underline, strikethrough, relative size and super/subscript are
//! reproduced; pagination and margins are not.

use crate::align::{Pair, PairOp};
use crate::changeset::{Change, ChangeSet};
use crate::comments::{
    CH_ANCHOR, CH_AUTHOR, CH_DATE, CH_DONE, CH_MOVED, CH_ORPHAN, CH_TEXT, CommentPair,
};
use crate::diff::DocDiff;
use crate::inline::{self, Op};
use crate::jinja;
use crate::model::{Block, Comment, Document, RunFmt};
use crate::moves::{self, Seg, SegOp};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};

const FOLD_MIN: usize = 6;
const CONTEXT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Unified,
    Side,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "unified" => Some(Mode::Unified),
            "side" | "side-by-side" => Some(Mode::Side),
            _ => None,
        }
    }
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

fn fmt_date(raw: &str) -> String {
    match raw.split_once('T') {
        Some((d, t)) => format!("{d} {}", t.chars().take(5).collect::<String>()),
        None => raw.to_string(),
    }
}

fn node_of(cid: &str, side: &str) -> String {
    format!("{side}-{cid}")
}

/// A comment of the tree in the comment margin.
#[derive(Debug, Clone, Serialize)]
pub struct TreeNode {
    pub cid: String,
    pub key: String,
    pub side: &'static str,
    pub identity: Option<String>,
    pub text: String,
    pub author: String,
    pub status: &'static str,
    pub done: bool,
    #[serde(rename = "where")]
    pub location: String,
    pub target: String,
    pub change_ids: Vec<String>,
    pub children: Vec<TreeNode>,
    pub has_change: bool,
    #[serde(skip)]
    order: (i64, usize),
}

pub struct Rendered {
    pub html: String,
    pub tree: Vec<TreeNode>,
}

struct Unit {
    pairs: Vec<usize>,
    table_id: Option<usize>,
    interesting: bool,
}

type ImageSrc<'r> = &'r dyn Fn(&str, &str, &str) -> Option<String>;

pub struct Renderer<'r> {
    d: &'r DocDiff,
    image_src: ImageSrc<'r>,
    targets: HashMap<String, Vec<String>>,
    node_cls: HashMap<String, BTreeSet<&'static str>>,
    node_sev: HashMap<String, BTreeSet<&'static str>>,
    facet: HashMap<(String, String), Vec<String>>,
    by_b: HashMap<String, &'r CommentPair>,
    by_a: HashMap<String, &'r CommentPair>,
    fmt_b: BTreeSet<usize>,
    img_b: BTreeSet<usize>,
    base_size: f64,
    marks_b: HashMap<usize, Vec<(usize, usize, String)>>,
    marks_a: HashMap<usize, Vec<(usize, usize, String)>>,
    start_b: HashMap<usize, Vec<&'r Comment>>,
    start_a: HashMap<usize, Vec<&'r Comment>>,
    sentence_change: HashMap<usize, &'r Change>,
    move_end: HashMap<String, (&'r Change, &'static str)>,
    pos: HashMap<String, usize>,
}

fn modal_size(doc: &Document) -> Option<f64> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for b in &doc.blocks {
        for r in &b.runs {
            if let Some(s) = r.fmt.size.as_deref()
                && !crate::text::is_blank(&r.text)
            {
                *counts.entry(s).or_insert(0) += r.len;
            }
        }
    }
    let mut best: Option<(&str, usize)> = None;
    for (s, n) in counts {
        if best.is_none_or(|(bs, bn)| n > bn || (n == bn && s < bs)) {
            best = Some((s, n));
        }
    }
    best.and_then(|(s, _)| s.parse().ok())
}

fn by_start(doc: &Document) -> HashMap<usize, Vec<&Comment>> {
    let mut out: HashMap<usize, Vec<&Comment>> = HashMap::new();
    for c in &doc.comments {
        if c.start_block >= 0 {
            out.entry(c.start_block as usize).or_default().push(c);
        }
    }
    for v in out.values_mut() {
        v.sort_by_key(|c| c.start_char);
    }
    out
}

impl<'r> Renderer<'r> {
    pub fn new(d: &'r DocDiff, cs: &'r ChangeSet, image_src: ImageSrc<'r>) -> Renderer<'r> {
        let mut node_cls: HashMap<String, BTreeSet<&'static str>> = HashMap::new();
        let mut node_sev: HashMap<String, BTreeSet<&'static str>> = HashMap::new();
        let mut facet: HashMap<(String, String), Vec<String>> = HashMap::new();
        for c in &cs.changes {
            if c.target.is_empty() {
                continue;
            }
            for n in std::iter::once(&c.target).chain(&c.nodes) {
                node_cls.entry(n.clone()).or_default().insert(c.cls);
                node_sev.entry(n.clone()).or_default().insert(c.severity);
            }
            facet
                .entry((c.target.clone(), c.subclass.clone()))
                .or_default()
                .push(c.id.clone());
        }
        let mut by_b = HashMap::new();
        let mut by_a = HashMap::new();
        for p in &d.comments.pairs {
            if let Some(j) = p.b {
                by_b.insert(d.b.comments[j].cid.clone(), p);
            }
            if let Some(i) = p.a {
                by_a.insert(d.a.comments[i].cid.clone(), p);
            }
        }
        let by_id: HashMap<&str, &Change> = cs.changes.iter().map(|c| (c.id.as_str(), c)).collect();
        let sentence_change = cs
            .sentence_move_ids
            .iter()
            .filter_map(|(n, id)| by_id.get(id.as_str()).map(|c| (*n, *c)))
            .collect();
        let mut move_end = HashMap::new();
        for c in &cs.changes {
            if let Some(m) = &c.moved
                && m.kind == "paragraph"
            {
                move_end.insert(m.from.target.clone(), (c, "from"));
                move_end.insert(m.to.target.clone(), (c, "to"));
            }
        }
        let mut pos = HashMap::new();
        for (n, p) in d.alignment.pairs.iter().enumerate() {
            if let Some(a) = p.a {
                pos.entry(format!("u-a-{a}")).or_insert(n);
            }
            if let Some(b) = p.b {
                pos.insert(format!("u-b-{b}"), n);
            }
        }
        let mut me = Renderer {
            d,
            image_src,
            targets: cs.targets(),
            node_cls,
            node_sev,
            facet,
            by_b,
            by_a,
            fmt_b: d.format_changes.iter().map(|f| f.b).collect(),
            img_b: d.image_changes.iter().map(|i| i.b).collect(),
            base_size: modal_size(&d.b)
                .or_else(|| modal_size(&d.a))
                .unwrap_or(24.0),
            marks_b: HashMap::new(),
            marks_a: HashMap::new(),
            start_b: by_start(&d.b),
            start_a: by_start(&d.a),
            sentence_change,
            move_end,
            pos,
        };
        me.marks_b = me.marks(&d.b, "b", false);
        me.marks_a = me.marks(&d.a, "a", true);
        me
    }

    fn marks(
        &self,
        doc: &Document,
        side: &str,
        only_removed: bool,
    ) -> HashMap<usize, Vec<(usize, usize, String)>> {
        let mut out: HashMap<usize, Vec<(usize, usize, String)>> = HashMap::new();
        for c in &doc.comments {
            if c.start_block < 0 || doc.blocks.is_empty() {
                continue;
            }
            if only_removed && !self.by_a.get(&c.cid).is_some_and(|p| p.removed()) {
                continue;
            }
            let _ = side;
            let lo = c.start_block as usize;
            let hi = (c.end_block.max(0) as usize).min(doc.blocks.len() - 1);
            for i in lo..=hi {
                if i >= doc.blocks.len() {
                    break;
                }
                let n = doc.blocks[i].len();
                let s = if i == lo { c.start_char } else { 0 };
                let e = if i == hi { c.end_char } else { n };
                out.entry(i)
                    .or_default()
                    .push((s.min(n), e.min(n), c.cid.clone()));
            }
        }
        for v in out.values_mut() {
            v.sort_by_key(|t| (t.0, std::cmp::Reverse(t.1 as i64 - t.0 as i64)));
        }
        out
    }

    fn status_of(&self, cid: &str, side: &str) -> &'static str {
        let p = if side == "b" {
            self.by_b.get(cid)
        } else {
            self.by_a.get(cid)
        };
        match p {
            None => "same",
            Some(p) if p.added() => "add",
            Some(p) if p.removed() => "del",
            Some(p) if p.substantive() => "mod",
            Some(p) if p.meta_only() => "meta",
            _ => "same",
        }
    }

    fn chg_attrs(&self, nodes: &[&str]) -> String {
        let mut ids = Vec::new();
        let mut cls = BTreeSet::new();
        let mut sev = BTreeSet::new();
        for n in nodes {
            if n.is_empty() {
                continue;
            }
            ids.extend(self.targets.get(*n).cloned().unwrap_or_default());
            cls.extend(self.node_cls.get(*n).cloned().unwrap_or_default());
            sev.extend(self.node_sev.get(*n).cloned().unwrap_or_default());
        }
        if ids.is_empty() {
            return String::new();
        }
        format!(
            r#" data-chg="{}" data-cls="{}" data-sev="{}""#,
            esc(&ids.join(" ")),
            esc(&cls.into_iter().collect::<Vec<_>>().join(" ")),
            esc(&sev.into_iter().collect::<Vec<_>>().join(" "))
        )
    }

    fn facet_attrs(&self, node: &str, subclass: &str) -> String {
        match self.facet.get(&(node.to_string(), subclass.to_string())) {
            Some(ids) => format!(r#" data-chg="{}""#, esc(&ids.join(" "))),
            None => String::new(),
        }
    }

    fn touched(&self, nodes: &[&str]) -> bool {
        nodes
            .iter()
            .any(|n| !n.is_empty() && self.targets.contains_key(*n))
    }

    fn style(&self, f: &RunFmt) -> String {
        let mut bits: Vec<String> = Vec::new();
        if f.bold {
            bits.push("font-weight:700".into());
        }
        if f.italic {
            bits.push("font-style:italic".into());
        }
        let mut deco = Vec::new();
        if f.underline.as_deref().is_some_and(|u| u != "none") {
            deco.push("underline");
        }
        if f.strike {
            deco.push("line-through");
        }
        if !deco.is_empty() {
            bits.push(format!("text-decoration:{}", deco.join(" ")));
        }
        if f.caps.is_some() {
            bits.push("font-variant:small-caps".into());
        }
        if let Some(Ok(size)) = f.size.as_deref().map(str::parse::<f64>) {
            let ratio = size / self.base_size;
            if (ratio - 1.0).abs() > 0.06 {
                bits.push(format!(
                    "font-size:{}em",
                    crate::text::fmt_g(ratio.clamp(0.6, 2.2), 3)
                ));
            }
        }
        match f.vert.as_deref() {
            Some("superscript") => bits.push("vertical-align:super;font-size:.75em".into()),
            Some("subscript") => bits.push("vertical-align:sub;font-size:.75em".into()),
            _ => {}
        }
        bits.join(";")
    }

    /// Text `[lo, hi)` of a block with its formatting and comment anchors.
    fn emit(&self, blk: &Block, side: &str, lo: usize, hi: usize) -> String {
        if hi <= lo {
            return String::new();
        }
        let empty = Vec::new();
        let marks = (if side == "b" {
            &self.marks_b
        } else {
            &self.marks_a
        })
        .get(&blk.index)
        .unwrap_or(&empty);
        let tags = jinja::spans(&blk.chars);
        let mut runs = Vec::new();
        let mut p = 0;
        for r in &blk.runs {
            runs.push((p, p + r.len, &*r.fmt));
            p += r.len;
        }
        let mut cuts: BTreeSet<usize> = BTreeSet::from([lo, hi]);
        for x in marks
            .iter()
            .flat_map(|m| [m.0, m.1])
            .chain(tags.iter().flat_map(|t| [t.0, t.1]))
            .chain(runs.iter().flat_map(|r| [r.0, r.1]))
        {
            if lo < x && x < hi {
                cuts.insert(x);
            }
        }
        let points: Vec<usize> = cuts.into_iter().collect();
        let mut out = String::new();
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= blk.len() {
                continue;
            }
            let chunk: String = blk.chars[a..b.min(blk.len())].iter().collect();
            if chunk.is_empty() {
                continue;
            }
            let style = runs
                .iter()
                .find(|r| r.0 <= a && a < r.1)
                .map(|r| self.style(r.2))
                .unwrap_or_default();
            let mut piece = esc(&chunk);
            if !style.is_empty() {
                piece = format!(r#"<span style="{style}">{piece}</span>"#);
            }
            if let Some(&(_, _, k)) = tags.iter().find(|t| t.0 <= a && b <= t.1) {
                piece = format!(r#"<span class="jinja jinja-{}">{piece}</span>"#, k.code());
            }
            for (_, _, cid) in marks
                .iter()
                .filter(|m| m.0 <= a && b <= m.1 && m.1 > m.0)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                let st = self.status_of(cid, side);
                piece = format!(
                    r#"<span class="anch anch-{st}" data-c="{}">{piece}</span>"#,
                    esc(&node_of(cid, side))
                );
            }
            out.push_str(&piece);
        }
        out
    }

    fn number(&self, doc: &Document, blk: &Block) -> String {
        match doc.numbers.get(&blk.index) {
            Some(n) => format!(r#"<span class="num">{}</span>"#, esc(n)),
            None => String::new(),
        }
    }

    fn same(&self, blk: &Block, side: &str, lo: usize, hi: usize, cold: bool) -> String {
        let piece = self.emit(blk, side, lo, hi);
        if piece.is_empty() {
            return piece;
        }
        format!(
            r#"<span class="diff-same{}">{piece}</span>"#,
            if cold { " cold" } else { "" }
        )
    }

    fn same_by_sentence(
        &self,
        blk: &Block,
        side: &str,
        lo: usize,
        hi: usize,
        warm: &[(usize, usize)],
    ) -> String {
        let mut out = String::new();
        for (s0, s1, hot) in self.d.sentences.hot(&blk.chars, warm) {
            let (a, b) = (s0.max(lo), s1.min(hi));
            if a < b {
                out.push_str(&self.same(blk, side, a, b, !hot));
            }
        }
        out
    }

    fn warm(segs: &[Seg], side: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for s in segs {
            match (side, s.op) {
                ("b", SegOp::Insert) => out.push((s.b0, s.b1)),
                ("b", SegOp::Delete) => out.push((s.b0, s.b0)),
                ("a", SegOp::Delete) => out.push((s.a0, s.a1)),
                ("a", SegOp::Insert) => out.push((s.a0, s.a0)),
                _ => {}
            }
        }
        out
    }

    fn segments(&self, pair: &Pair) -> (Option<&'r Block>, Option<&'r Block>, Vec<Seg>) {
        pair_segments(self.d, pair)
    }

    /// A changed paragraph's text with its marks. `which` is "u" (unified)
    /// or a side ("a"/"b") of the side-by-side view.
    fn paint(&self, pair: &Pair, which: &str, here: &str) -> String {
        let (a, b, segs) = self.segments(pair);
        let moved_para = pair.op == PairOp::Move;
        let warm = Self::warm(&segs, if which == "a" { "a" } else { "b" });
        let mut out = String::new();
        for s in &segs {
            match s.op {
                SegOp::Equal => {
                    if which == "a" {
                        if let Some(a) = a {
                            out.push_str(&self.same_by_sentence(a, "a", s.a0, s.a1, &warm));
                        }
                    } else if let Some(b) = b {
                        out.push_str(&self.same_by_sentence(b, "b", s.b0, s.b1, &warm));
                    }
                }
                SegOp::Delete if which != "b" => {
                    if let Some(a) = a {
                        let seg = self.emit(a, "a", s.a0, s.a1);
                        if !seg.is_empty() {
                            out.push_str(&format!("<del>{seg}</del>"));
                        }
                    }
                }
                SegOp::Insert if which != "a" => {
                    if let Some(b) = b {
                        let seg = self.emit(b, "b", s.b0, s.b1);
                        if !seg.is_empty() {
                            out.push_str(&format!("<ins>{seg}</ins>"));
                        }
                    }
                }
                SegOp::MovedOut if which != "b" => {
                    if let Some(a) = a {
                        let gap = which == "u"
                            && b.is_some_and(|b| {
                                s.a0 > 0
                                    && s.b0 > 0
                                    && s.b0 <= b.len()
                                    && crate::text::is_space(a.chars[s.a0 - 1])
                                    && !crate::text::is_space(b.chars[s.b0 - 1])
                            });
                        if gap {
                            out.push(' ');
                        }
                        out.push_str(&self.moved(a, "a", s.a0, s.a1, "out", s.n, here, moved_para));
                    }
                }
                SegOp::MovedIn if which != "a" => {
                    if let Some(b) = b {
                        out.push_str(&self.moved(b, "b", s.b0, s.b1, "in", s.n, here, moved_para));
                    }
                }
                _ => {}
            }
        }
        let (blk, side) = if which == "a" || b.is_none() {
            (a, "a")
        } else {
            (b, "b")
        };
        if let Some(blk) = blk {
            out.push_str(&self.images(blk, side));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn moved(
        &self,
        blk: &Block,
        side: &str,
        lo: usize,
        hi: usize,
        way: &str,
        n: Option<usize>,
        here: &str,
        moved_para: bool,
    ) -> String {
        let c = &blk.chars;
        let (mut s, mut e) = (lo, hi);
        while s < e && crate::text::is_space(c[s]) {
            s += 1;
        }
        while e > s && crate::text::is_space(c[e - 1]) {
            e -= 1;
        }
        let seg = self.emit(blk, side, s, e);
        if seg.is_empty() {
            return String::new();
        }
        let change = n.and_then(|n| self.sentence_change.get(&n)).copied();
        let attr = change
            .map(|ch| format!(r#" data-change-id="{}""#, esc(&ch.id)))
            .unwrap_or_default();
        let chip = match change {
            Some(ch) if !moved_para => {
                self.chip(ch, if way == "out" { "from" } else { "to" }, here)
            }
            _ => String::new(),
        };
        let pre: String = c[lo..s].iter().collect();
        let post: String = c[e..hi].iter().collect();
        format!(
            r#"{}<span class="mv-{way}"{attr}>{seg}</span>{chip}{}"#,
            esc(&pre),
            esc(&post)
        )
    }

    fn chip(&self, change: &Change, end: &str, here: &str) -> String {
        let Some(m) = &change.moved else {
            return String::new();
        };
        let other = if end == "from" { &m.to } else { &m.from };
        if other.target == here {
            return String::new();
        }
        let down = self.pos.get(&other.target).copied().unwrap_or(0)
            > self.pos.get(here).copied().unwrap_or(0);
        let arrow = if down {
            r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#
        } else {
            r#"<path d="M12 19V5"/><path d="m5 12 7-7 7 7"/>"#
        };
        let verb = if end == "from" {
            "moved to"
        } else {
            "moved from"
        };
        format!(
            r#"<button type="button" class="mv-chip" data-change-id="{}" data-jump="{}" title="{}"><svg class="i" viewBox="0 0 24 24" aria-hidden="true">{arrow}</svg><span>{verb} {}</span></button>"#,
            esc(&change.id),
            esc(&other.target),
            if end == "from" {
                "Go to the destination"
            } else {
                "Go to the origin"
            },
            esc(&other.label)
        )
    }

    fn para_chip(&self, node: &str) -> String {
        match self.move_end.get(node) {
            Some((c, end)) => self.chip(c, end, node),
            None => String::new(),
        }
    }

    fn equal_text(&self, p: &Pair) -> bool {
        p.op == PairOp::Equal
            && match (p.a, p.b) {
                (Some(a), Some(b)) => self.d.a.blocks[a].text == self.d.b.blocks[b].text,
                _ => false,
            }
    }

    fn body_of(&self, p: &Pair) -> String {
        if self.equal_text(p) {
            let b = &self.d.b.blocks[p.b.unwrap_or(0)];
            return self.same(b, "b", 0, b.len(), true) + &self.images(b, "b");
        }
        let here = match p.b {
            Some(b) => format!("u-b-{b}"),
            None => format!("u-a-{}", p.a.unwrap_or(0)),
        };
        self.paint(p, "u", &here)
    }

    fn side_body(&self, p: &Pair, which: &str) -> String {
        let blk = if which == "a" {
            p.a.map(|i| &self.d.a.blocks[i])
        } else {
            p.b.map(|j| &self.d.b.blocks[j])
        };
        let Some(blk) = blk else { return String::new() };
        if self.equal_text(p) {
            return self.same(blk, which, 0, blk.len(), true) + &self.images(blk, which);
        }
        let here = match p.b {
            Some(b) => format!("u-b-{b}"),
            None => format!("u-a-{}", p.a.unwrap_or(0)),
        };
        self.paint(p, which, &here)
    }

    fn images(&self, blk: &Block, side: &str) -> String {
        let mut out = String::new();
        for im in &blk.images {
            if let Some(src) = (self.image_src)(&im.digest, side, &im.part) {
                out.push_str(&format!(
                    r#"<img class="fig" src="{}" alt="document image" loading="lazy">"#,
                    esc(&src)
                ));
            }
        }
        out
    }

    // ---------- comment balloons ----------

    fn balloons_for(&self, blocks_b: &[usize], blocks_a: &[usize]) -> String {
        let mut items: Vec<(usize, String)> = Vec::new();
        for i in blocks_b {
            for c in self.start_b.get(i).into_iter().flatten() {
                items.push((c.start_char, self.balloon(c, "b")));
            }
        }
        for i in blocks_a {
            for c in self.start_a.get(i).into_iter().flatten() {
                if self.by_a.get(&c.cid).is_some_and(|p| p.removed()) {
                    items.push((c.start_char, self.balloon(c, "a")));
                }
            }
        }
        items.sort_by_key(|t| t.0);
        items.into_iter().map(|t| t.1).collect()
    }

    fn what_changed(p: Option<&&CommentPair>, st: &str, done_now: bool) -> String {
        match st {
            "add" => return "new comment".into(),
            "del" => return "comment removed".into(),
            _ => {}
        }
        let Some(p) = p.filter(|p| p.matched()) else {
            return String::new();
        };
        let names = [
            (CH_TEXT, "text changed"),
            (CH_ANCHOR, "selection changed"),
            (CH_ORPHAN, "anchor deleted"),
            (CH_MOVED, "moved to another paragraph"),
            (CH_DONE, if done_now { "resolved" } else { "reopened" }),
            (CH_AUTHOR, "author"),
            (CH_DATE, "date"),
        ];
        names
            .iter()
            .filter(|(k, _)| p.changes.contains(k))
            .map(|(_, v)| *v)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn balloon(&self, c: &Comment, side: &str) -> String {
        let st = self.status_of(&c.cid, side);
        let p = if side == "b" {
            self.by_b.get(&c.cid)
        } else {
            self.by_a.get(&c.cid)
        };
        let node = format!("cmt-{}", node_of(&c.cid, side));
        let pair_docs = p.filter(|p| p.matched()).map(|p| {
            (
                &self.d.a.comments[p.a.unwrap_or(0)],
                &self.d.b.comments[p.b.unwrap_or(0)],
            )
        });
        let mut head = String::new();
        let what = Self::what_changed(p, st, pair_docs.is_some_and(|(_, b)| b.done));
        if !what.is_empty() {
            head.push_str(&format!(r#"<span class="cmt-what">{}</span>"#, esc(&what)));
        }
        if c.done && st != "add" && st != "del" {
            head.push_str(r#"<span class="pill p-done">resolved</span>"#);
        }
        let has = |k: &str| p.is_some_and(|p| p.matched() && p.changes.contains(&k));
        let mut detail = String::new();
        if let Some((a, b)) = pair_docs {
            if has(CH_TEXT) {
                detail.push_str(&self.delta_text(
                    &node,
                    "text",
                    "comment text",
                    &a.text(),
                    &b.text(),
                ));
            }
            if has(CH_ANCHOR) {
                let dl =
                    b.anchor_text.chars().count() as i64 - a.anchor_text.chars().count() as i64;
                detail.push_str(&self.delta_text(
                    &node,
                    "anchor",
                    &format!("covered text ({dl:+} characters)"),
                    &a.anchor_text,
                    &b.anchor_text,
                ));
            }
            if has(CH_ORPHAN) {
                detail.push_str(&format!(
                    r#"<div class="delta"{}>the anchored text no longer exists</div>"#,
                    self.facet_attrs(&node, "orphan")
                ));
            }
            if has(CH_MOVED) {
                detail.push_str(&format!(
                    r#"<div class="delta"{}>now covers another paragraph</div>"#,
                    self.facet_attrs(&node, "move")
                ));
            }
            if has(CH_DONE) {
                detail.push_str(&format!(
                    r#"<div class="delta" hidden{}></div>"#,
                    self.facet_attrs(&node, "resolved")
                ));
            }
            if has(CH_AUTHOR) {
                detail.push_str(&format!(
                    r#"<div class="delta meta"{}>author: {} → {}</div>"#,
                    self.facet_attrs(&node, "author"),
                    esc(&a.author),
                    esc(&b.author)
                ));
            }
            if has(CH_DATE) {
                detail.push_str(&format!(
                    r#"<div class="delta meta"{}>date: {} → {}</div>"#,
                    self.facet_attrs(&node, "date"),
                    esc(&fmt_date(&a.date)),
                    esc(&fmt_date(&b.date))
                ));
            }
        }
        let whole = match st {
            "add" => "ins",
            "del" => "del",
            _ => "",
        };
        let mut prompt = String::new();
        if !has(CH_TEXT) {
            let content = esc(&c.text());
            let content = if whole.is_empty() {
                format!(r#"<span class="diff-same">{content}</span>"#)
            } else {
                format!("<{whole}>{content}</{whole}>")
            };
            prompt = format!(r#"<div class="cmt-prompt">{content}</div>"#);
        }
        let quote = if !has(CH_ANCHOR)
            && !has(CH_ORPHAN)
            && c.anchor_text.is_empty()
            && c.start_block < 0
        {
            r#"<div class="cmt-note">no anchored text</div>"#.to_string()
        } else {
            String::new()
        };
        let peer = match (side, p) {
            ("b", Some(p)) if p.matched() => format!(
                r#" data-peer="{}""#,
                esc(&node_of(&self.d.a.comments[p.a.unwrap_or(0)].cid, "a"))
            ),
            _ => String::new(),
        };
        let author = if c.author.is_empty() {
            "—".to_string()
        } else {
            c.author.clone()
        };
        format!(
            r#"<aside class="cmt cmt-{st}" id="{node}" data-c="{dc}" data-key="{key}" data-status="{st}" data-author="{au}"{attrs}{peer}><div class="cmt-head">{head}</div><div class="cmt-tag">{tag}</div>{prompt}{quote}{detail}<div class="cmt-foot">{au} · {date}</div></aside>"#,
            node = esc(&node),
            dc = esc(&node_of(&c.cid, side)),
            key = esc(&c.key()),
            au = esc(&author),
            attrs = self.chg_attrs(&[&node]),
            tag = esc(c.identity.as_deref().unwrap_or("")),
            date = esc(&fmt_date(&c.date)),
        )
    }

    fn delta_text(&self, node: &str, subclass: &str, title: &str, a: &str, b: &str) -> String {
        let (ca, cb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut out = String::new();
        for &(op, a0, a1, b0, b1) in inline::diff_offsets(&ca, &cb, true).iter() {
            match op {
                Op::Equal => out.push_str(&format!(
                    r#"<span class="diff-same">{}</span>"#,
                    esc(&cb[b0..b1].iter().collect::<String>())
                )),
                Op::Delete => out.push_str(&format!(
                    "<del>{}</del>",
                    esc(&ca[a0..a1].iter().collect::<String>())
                )),
                Op::Insert => out.push_str(&format!(
                    "<ins>{}</ins>",
                    esc(&cb[b0..b1].iter().collect::<String>())
                )),
            }
        }
        format!(
            r#"<section class="cmt-delta" data-delta="{}"{}><div class="cmt-delta-title">{}</div><div class="cmt-delta-body">{out}</div></section>"#,
            esc(subclass),
            self.facet_attrs(node, subclass),
            esc(title)
        )
    }

    // ---------- units and folds ----------

    fn units(&self) -> Vec<Unit> {
        let mut out: Vec<Unit> = Vec::new();
        for (n, p) in self.d.alignment.pairs.iter().enumerate() {
            let blk =
                p.b.map(|j| &self.d.b.blocks[j])
                    .or(p.a.map(|i| &self.d.a.blocks[i]));
            let tid = blk.and_then(|b| b.table_path.as_ref()).map(|t| t[0]);
            match out.last_mut() {
                Some(u) if tid.is_some() && u.table_id == tid => u.pairs.push(n),
                _ => out.push(Unit {
                    pairs: vec![n],
                    table_id: tid,
                    interesting: false,
                }),
            }
        }
        let flags: Vec<bool> = out.iter().map(|u| self.interesting(u)).collect();
        for (u, f) in out.iter_mut().zip(flags) {
            u.interesting = f;
        }
        out
    }

    fn interesting(&self, u: &Unit) -> bool {
        for &n in &u.pairs {
            let p = &self.d.alignment.pairs[n];
            if p.op != PairOp::Equal {
                return true;
            }
            for (side, blk) in [("b", p.b), ("a", p.a)] {
                let Some(i) = blk else { continue };
                if self.touched(&[&format!("u-{side}-{i}")]) {
                    return true;
                }
                let starts = if side == "b" {
                    &self.start_b
                } else {
                    &self.start_a
                };
                for c in starts.get(&i).into_iter().flatten() {
                    if self.touched(&[&format!("cmt-{}", node_of(&c.cid, side))]) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn fold_plan(units: &[Unit]) -> Vec<bool> {
        let mut keep: Vec<bool> = units.iter().map(|u| u.interesting).collect();
        for (i, u) in units.iter().enumerate() {
            if u.interesting {
                for k in keep
                    .iter_mut()
                    .take((i + CONTEXT + 1).min(units.len()))
                    .skip(i.saturating_sub(CONTEXT))
                {
                    *k = true;
                }
            }
        }
        let mut i = 0;
        while i < keep.len() {
            if keep[i] {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < keep.len() && !keep[j] {
                j += 1;
            }
            if j - i < FOLD_MIN {
                for k in &mut keep[i..j] {
                    *k = true;
                }
            }
            i = j;
        }
        keep
    }

    pub fn render(&self, mode: Mode) -> Rendered {
        let units = self.units();
        let keep = Self::fold_plan(&units);
        let mut rows = String::new();
        let mut i = 0;
        while i < units.len() {
            if keep[i] {
                rows.push_str(&self.render_unit(&units[i], mode));
                i += 1;
                continue;
            }
            let mut j = i;
            while j < units.len() && !keep[j] {
                j += 1;
            }
            let hidden: String = units[i..j]
                .iter()
                .map(|u| self.render_unit(u, mode))
                .collect();
            let n: usize = units[i..j].iter().map(|u| u.pairs.len()).sum();
            rows.push_str(&format!(r#"<details class="fold"><summary class="fold-btn">{n} unchanged paragraphs</summary><div class="fold-body">{hidden}</div></details>"#));
            i = j;
        }
        Rendered {
            html: rows,
            tree: self.tree(),
        }
    }

    fn render_unit(&self, u: &Unit, mode: Mode) -> String {
        if u.table_id.is_some() {
            self.render_table(u, mode)
        } else {
            self.render_paragraph(&self.d.alignment.pairs[u.pairs[0]], mode)
        }
    }

    fn row(
        cls: &str,
        dom_id: &str,
        body: &str,
        balloons: &str,
        attrs: &str,
        body_cls: &str,
    ) -> String {
        format!(
            r#"<div class="row {cls}" id="{dom_id}"{attrs}><div class="body {body_cls}">{body}</div><div class="margin">{balloons}</div></div>"#
        )
    }

    fn tag_for(blk: &Block) -> (String, &'static str) {
        if blk.is_heading {
            let lvl = blk.outline_level.unwrap_or(0) + 2;
            (format!("h{}", lvl.clamp(2, 5)), "heading")
        } else {
            ("p".into(), "")
        }
    }

    fn render_paragraph(&self, p: &Pair, mode: Mode) -> String {
        let d = self.d;
        let (blk, doc, side) = match p.b {
            Some(j) => (&d.b.blocks[j], &d.b, "b"),
            None => (&d.a.blocks[p.a.unwrap_or(0)], &d.a, "a"),
        };
        let (tag, extra) = Self::tag_for(blk);
        let mut cls = match p.op {
            PairOp::Equal => "u-same",
            PairOp::Changed => "u-mod",
            PairOp::Insert => "u-add",
            PairOp::Delete => "u-del",
            PairOp::Move => "u-move",
        }
        .to_string();
        if !extra.is_empty() {
            cls.push(' ');
            cls.push_str(extra);
        }
        let dom_id = format!("u-{side}-{}", blk.index);
        let mut nodes = vec![dom_id.clone()];
        if let (Some(a), Some(_)) = (p.a, p.b) {
            nodes.push(format!("u-a-{a}"));
        }
        if p.op == PairOp::Equal && self.touched(&[&dom_id]) {
            cls = "u-mod".into();
        }
        if p.b.is_some_and(|j| self.fmt_b.contains(&j)) {
            cls.push_str(" u-fmt");
        }
        if p.b.is_some_and(|j| self.img_b.contains(&j)) {
            cls.push_str(" u-img");
        }
        let badge = self.para_chip(&dom_id);
        let bb: Vec<usize> = p.b.into_iter().collect();
        let ba: Vec<usize> = p.a.into_iter().collect();
        let node_refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
        let attrs = self.chg_attrs(&node_refs);
        if mode == Mode::Side {
            let mut cells = String::new();
            for (which, cell, cell_doc) in [
                ("a", p.a.map(|i| &d.a.blocks[i]), &d.a),
                ("b", p.b.map(|j| &d.b.blocks[j]), &d.b),
            ] {
                let inner = match cell {
                    Some(cb) => format!(
                        r#"<{tag} class="para">{}{}{}</{tag}>"#,
                        self.number(cell_doc, cb),
                        if which == side { badge.as_str() } else { "" },
                        self.side_body(p, which)
                    ),
                    None => String::new(),
                };
                cells.push_str(&format!(
                    r#"<div class="scell scell-{which}">{inner}</div>"#
                ));
            }
            return Self::row(
                &format!("{cls} mode-side"),
                &dom_id,
                &cells,
                &self.balloons_for(&bb, &ba),
                &attrs,
                "split",
            );
        }
        let body = format!(
            r#"<{tag} class="para">{}{badge}{}</{tag}>"#,
            self.number(doc, blk),
            self.body_of(p)
        );
        Self::row(
            &cls,
            &dom_id,
            &body,
            &self.balloons_for(&bb, &ba),
            &attrs,
            "",
        )
    }

    fn render_table(&self, u: &Unit, mode: Mode) -> String {
        let pairs: Vec<&Pair> = u
            .pairs
            .iter()
            .map(|&n| &self.d.alignment.pairs[n])
            .collect();
        let bb: Vec<usize> = pairs.iter().filter_map(|p| p.b).collect();
        let ba: Vec<usize> = pairs.iter().filter_map(|p| p.a).collect();
        let nodes: Vec<String> = pairs
            .iter()
            .map(|p| match p.b {
                Some(b) => format!("u-b-{b}"),
                None => format!("u-a-{}", p.a.unwrap_or(0)),
            })
            .collect();
        let refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
        let id = format!("u-t{}", u.table_id.unwrap_or(0));
        if mode == Mode::Side {
            let tables = [self.table_html(&pairs, "a"), self.table_html(&pairs, "b")];
            let changed = tables.iter().any(|t| t.1);
            let body: String = ["a", "b"]
                .iter()
                .zip(&tables)
                .map(|(w, t)| format!(r#"<div class="scell scell-{w}">{}</div>"#, t.0))
                .collect();
            let cls = format!(
                "u-table {} mode-side",
                if changed { "u-mod" } else { "u-same" }
            );
            return Self::row(
                &cls,
                &id,
                &body,
                &self.balloons_for(&bb, &ba),
                &self.chg_attrs(&refs),
                "split",
            );
        }
        let (html, changed) = self.table_html(&pairs, "u");
        Self::row(
            &format!("u-table {}", if changed { "u-mod" } else { "u-same" }),
            &id,
            &html,
            &self.balloons_for(&bb, &ba),
            &self.chg_attrs(&refs),
            "",
        )
    }

    fn table_html(&self, pairs: &[&Pair], which: &str) -> (String, bool) {
        let d = self.d;
        let mut grid: std::collections::BTreeMap<(usize, usize), Vec<String>> =
            std::collections::BTreeMap::new();
        let mut cell_cls: HashMap<(usize, usize), &str> = HashMap::new();
        let mut rows = BTreeSet::new();
        let mut cols = BTreeSet::new();
        for p in pairs {
            let (blk, doc, body) = if which == "u" {
                match p.b {
                    Some(j) => (&d.b.blocks[j], &d.b, self.body_of(p)),
                    None => (&d.a.blocks[p.a.unwrap_or(0)], &d.a, self.body_of(p)),
                }
            } else {
                let blk = if which == "a" {
                    p.a.map(|i| (&d.a.blocks[i], &d.a))
                } else {
                    p.b.map(|j| (&d.b.blocks[j], &d.b))
                };
                let Some((blk, doc)) = blk else { continue };
                (blk, doc, self.side_body(p, which))
            };
            let path = blk.table_path.clone().unwrap_or_default();
            let (r, c) = (
                path.get(1).copied().unwrap_or(0),
                path.get(2).copied().unwrap_or(0),
            );
            rows.insert(r);
            cols.insert(c);
            grid.entry((r, c)).or_default().push(format!(
                r#"<p class="para">{}{body}</p>"#,
                self.number(doc, blk)
            ));
            let own = match p.b {
                Some(b) => format!("u-b-{b}"),
                None => format!("u-a-{}", p.a.unwrap_or(0)),
            };
            if p.op != PairOp::Equal {
                cell_cls.insert(
                    (r, c),
                    match p.op {
                        PairOp::Changed => "c-mod",
                        PairOp::Insert => "c-add",
                        PairOp::Delete => "c-del",
                        _ => "c-move",
                    },
                );
            } else if self.touched(&[&own]) {
                cell_cls.insert((r, c), "c-mod");
            }
        }
        if grid.is_empty() {
            return (String::new(), false);
        }
        let mut out = String::from(r#"<table class="tbl">"#);
        for r in &rows {
            out.push_str("<tr>");
            for c in &cols {
                let cls = cell_cls.get(&(*r, *c)).copied().unwrap_or("");
                out.push_str(&format!(
                    r#"<td class="{cls}">{}</td>"#,
                    grid.get(&(*r, *c)).map(|v| v.concat()).unwrap_or_default()
                ));
            }
            out.push_str("</tr>");
        }
        out.push_str("</table>");
        (out, !cell_cls.is_empty())
    }

    // ---------- comment tree ----------

    fn tree_node(&self, c: &Comment, side: &'static str) -> TreeNode {
        let doc = if side == "b" { &self.d.b } else { &self.d.a };
        let st = self.status_of(&c.cid, side);
        let mut kids: Vec<TreeNode> = c
            .children
            .iter()
            .filter_map(|k| doc.comment(k))
            .map(|k| self.tree_node(k, side))
            .collect();
        kids.sort_by_key(|n| n.order);
        let target = format!("cmt-{}", node_of(&c.cid, side));
        let change_ids = self.targets.get(&target).cloned().unwrap_or_default();
        let has_change =
            st != "same" || !change_ids.is_empty() || kids.iter().any(|k| k.has_change);
        TreeNode {
            cid: c.cid.clone(),
            key: c.key(),
            side,
            identity: c.identity.clone(),
            text: c.text().chars().take(80).collect(),
            author: c.author.clone(),
            status: st,
            done: c.done,
            location: if c.start_block >= 0 {
                doc.label_of(c.start_block as usize)
            } else {
                String::new()
            },
            target,
            change_ids,
            children: kids,
            has_change,
            order: (c.start_block, c.start_char),
        }
    }

    fn tree(&self) -> Vec<TreeNode> {
        let d = self.d;
        let mut roots: Vec<TreeNode> =
            d.b.ordered_comments()
                .into_iter()
                .filter(|c| c.parent.is_none())
                .map(|c| self.tree_node(c, "b"))
                .collect();
        let removed: Vec<&Comment> = d
            .comments
            .pairs
            .iter()
            .filter(|p| p.removed())
            .filter_map(|p| p.a)
            .map(|i| &d.a.comments[i])
            .collect();
        for c in &removed {
            if c.parent.is_none() {
                roots.push(self.tree_node(c, "a"));
            }
        }
        for c in &removed {
            let Some(parent) = c.parent.as_deref() else {
                continue;
            };
            let host =
                d.a.comment(parent)
                    .and_then(|pa| self.by_a.get(&pa.cid))
                    .and_then(|t| t.b)
                    .map(|j| d.b.comments[j].cid.clone());
            let node = self.tree_node(c, "a");
            match host.and_then(|h| find_mut(&mut roots, &h)) {
                Some(h) => {
                    h.children.push(node);
                    h.has_change = true;
                }
                None => roots.push(node),
            }
        }
        roots.sort_by_key(|n| n.order);
        roots
    }
}

fn find_mut<'t>(nodes: &'t mut [TreeNode], cid: &str) -> Option<&'t mut TreeNode> {
    for n in nodes.iter_mut() {
        if n.cid == cid && n.side == "b" {
            return Some(n);
        }
        if let Some(hit) = find_mut(&mut n.children, cid) {
            return Some(hit);
        }
    }
    None
}

fn seg(op: SegOp, a0: usize, a1: usize, b0: usize, b1: usize) -> Seg {
    Seg {
        op,
        a0,
        a1,
        b0,
        b1,
        n: None,
    }
}

/// (A, B, segments) of an alignment pair: the two blocks and the diff
/// between them, moved sentences included. In a moved paragraph, A is the
/// origin, even when the pair is the destination.
pub fn pair_segments<'r>(
    d: &'r DocDiff,
    pair: &Pair,
) -> (Option<&'r Block>, Option<&'r Block>, Vec<Seg>) {
    let a = pair.a.map(|i| &d.a.blocks[i]);
    let b = pair.b.map(|j| &d.b.blocks[j]);
    if pair.op == PairOp::Move {
        let Some(b) = b else {
            let a = a.unwrap_or(&d.a.blocks[0]);
            return (Some(a), None, vec![seg(SegOp::MovedOut, 0, a.len(), 0, 0)]);
        };
        let src = pair
            .partner
            .and_then(|k| d.alignment.pairs[k].a)
            .map(|i| &d.a.blocks[i]);
        match src {
            Some(src) if src.text != b.text => {
                let segs = inline::diff_offsets(&src.chars, &b.chars, true)
                    .iter()
                    .map(|&(op, a0, a1, b0, b1)| {
                        seg(
                            if op == Op::Equal {
                                SegOp::MovedIn
                            } else {
                                op.into()
                            },
                            a0,
                            a1,
                            b0,
                            b1,
                        )
                    })
                    .collect();
                return (Some(src), Some(b), segs);
            }
            _ => {
                return (src, Some(b), vec![seg(SegOp::MovedIn, 0, 0, 0, b.len())]);
            }
        }
    }
    let sm = &d.sentence_moves;
    let outs = a.map(|x| sm.outs(x.index)).unwrap_or_default();
    let ins = b.map(|x| sm.ins(x.index)).unwrap_or_default();
    let empty: Vec<char> = Vec::new();
    let (at, bt) = (
        a.map(|x| &x.chars).unwrap_or(&empty),
        b.map(|x| &x.chars).unwrap_or(&empty),
    );
    if !outs.is_empty() || !ins.is_empty() {
        return (a, b, moves::segments(&d.sentences, at, bt, &outs, &ins));
    }
    match (a, b) {
        (Some(x), None) => (a, b, vec![seg(SegOp::Delete, 0, x.len(), 0, 0)]),
        (None, Some(y)) => (a, b, vec![seg(SegOp::Insert, 0, 0, 0, y.len())]),
        _ => (
            a,
            b,
            inline::diff_offsets(at, bt, true)
                .iter()
                .map(|&(op, a0, a1, b0, b1)| seg(op.into(), a0, a1, b0, b1))
                .collect(),
        ),
    }
}

/// Styles for the rendered view, with light and dark colours.
pub const STYLE: &str = include_str!("view.css");
