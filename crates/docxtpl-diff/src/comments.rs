//! Matching comments between two versions.
//!
//! First by `durableId` (`word/commentsIds.xml`), the identity Word keeps
//! across versions; then by content and anchor, from the most specific key
//! to the loosest, for the rest (a tool that recreates a comment gives it a
//! new durableId and the same content). `w:id` is never a key: Word
//! renumbers it on every save.

use crate::align::Alignment;
use crate::inline::{Op, diff_offsets};
use crate::model::{Comment, Document};
use crate::seqmatch;
use crate::shortlist;
use crate::text::{collapse, count_before, norm};
use std::collections::{HashMap, HashSet};

pub const CH_TEXT: &str = "text";
pub const CH_AUTHOR: &str = "author";
pub const CH_ANCHOR: &str = "anchor";
pub const CH_MOVED: &str = "moved";
pub const CH_DATE: &str = "date";
pub const CH_ORPHAN: &str = "orphan";
pub const CH_DONE: &str = "resolved";
pub const CH_REPLY: &str = "reply";

const FUZZY_MIN: f64 = 0.80;
const FUZZY_SHARE: f64 = 0.30;

/// Indices into `Document::comments` of each side.
#[derive(Debug, Clone)]
pub struct CommentPair {
    pub a: Option<usize>,
    pub b: Option<usize>,
    pub level: &'static str,
    pub changes: Vec<&'static str>,
}

impl CommentPair {
    pub fn added(&self) -> bool {
        self.a.is_none()
    }
    pub fn removed(&self) -> bool {
        self.b.is_none()
    }
    pub fn matched(&self) -> bool {
        self.a.is_some() && self.b.is_some()
    }
    pub fn meta_only(&self) -> bool {
        !self.changes.is_empty()
            && self
                .changes
                .iter()
                .all(|c| *c == CH_AUTHOR || *c == CH_DATE)
    }
    pub fn substantive(&self) -> bool {
        self.changes
            .iter()
            .any(|c| *c != CH_AUTHOR && *c != CH_DATE)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CommentDiff {
    pub pairs: Vec<CommentPair>,
}

impl CommentDiff {
    pub fn unchanged(&self) -> usize {
        self.pairs
            .iter()
            .filter(|p| p.matched() && p.changes.is_empty())
            .count()
    }
}

fn ident(c: &Comment) -> String {
    c.identity.clone().unwrap_or_else(|| collapse(&c.text()))
}

fn map_point(
    al: &Alignment,
    a: &Document,
    b: &Document,
    block: i64,
    ch: usize,
) -> Option<(i64, usize)> {
    if block < 0 {
        return None;
    }
    let p = &al.pairs[*al.pair_by_a.get(&(block as usize))?];
    let (pa, pb) = (&a.blocks[p.a?], &b.blocks[p.b?]);
    if pa.text == pb.text {
        return Some((pb.index as i64, ch));
    }
    for &(op, a0, a1, b0, _) in diff_offsets(&pa.chars, &pb.chars, true).iter() {
        if op == Op::Insert {
            continue;
        }
        if a0 <= ch && ch <= a1 {
            return Some((
                pb.index as i64,
                if op == Op::Equal { b0 + (ch - a0) } else { b0 },
            ));
        }
    }
    Some((pb.index as i64, pb.len()))
}

fn anchor_moved(ca: &Comment, cb: &Comment, al: &Alignment, a: &Document, b: &Document) -> bool {
    let lo = map_point(al, a, b, ca.start_block, ca.start_char);
    let hi = map_point(al, a, b, ca.end_block, ca.end_char);
    match (lo, hi) {
        (Some(lo), Some(hi)) => {
            (lo, hi) != ((cb.start_block, cb.start_char), (cb.end_block, cb.end_char))
        }
        _ => true,
    }
}

/// With the same anchored text, is it the same occurrence of it?
fn same_spot(ca: &Comment, cb: &Comment, al: &Alignment, a: &Document, b: &Document) -> bool {
    if crate::text::is_blank(&ca.anchor_text)
        || ca.start_block != ca.end_block
        || cb.start_block != cb.end_block
        || ca.start_block < 0
    {
        return true;
    }
    let Some(&n) = al.pair_by_a.get(&(ca.start_block as usize)) else {
        return true;
    };
    let p = &al.pairs[n];
    let (Some(x), Some(y)) = (p.a, p.b) else {
        return true;
    };
    if y as i64 != cb.start_block {
        return true;
    }
    let (na, nb): (Vec<char>, Vec<char>) = (
        ca.anchor_text.chars().collect(),
        cb.anchor_text.chars().collect(),
    );
    count_before(&a.blocks[x].chars, &na, ca.start_char)
        == count_before(&b.blocks[y].chars, &nb, cb.start_char)
}

fn classify(
    ca: &Comment,
    cb: &Comment,
    al: &Alignment,
    a: &Document,
    b: &Document,
    twin: &HashMap<String, String>,
) -> Vec<&'static str> {
    let mut ch = Vec::new();
    if collapse(&ca.text()) != collapse(&cb.text()) {
        ch.push(CH_TEXT);
    }
    if ca.author != cb.author || ca.initials != cb.initials {
        ch.push(CH_AUTHOR);
    }
    if ca.start_block >= 0 && cb.start_block < 0 {
        ch.push(CH_ORPHAN);
    } else if norm(&ca.anchor_text) != norm(&cb.anchor_text) {
        if anchor_moved(ca, cb, al, a, b) {
            ch.push(CH_ANCHOR);
        }
    } else if ca.start_block >= 0 && !same_spot(ca, cb, al, a, b) {
        ch.push(CH_ANCHOR);
    }
    if ca.start_block >= 0
        && let Some(&mapped) = al.a_to_b.get(&(ca.start_block as usize))
        && mapped as i64 != cb.start_block
    {
        ch.push(CH_MOVED);
    }
    if ca.done != cb.done {
        ch.push(CH_DONE);
    }
    let was = ca.reply_to.as_ref().and_then(|r| twin.get(r)).cloned();
    if was != cb.reply_to {
        ch.push(CH_REPLY);
    }
    if ca.date != cb.date && !ch.contains(&CH_TEXT) {
        ch.push(CH_DATE);
    }
    ch
}

type KeyFn = fn(&Comment, Option<i64>) -> String;

pub fn matching(a: &Document, b: &Document, al: &Alignment) -> CommentDiff {
    let a_block = |c: &Comment| -> Option<i64> {
        if c.start_block < 0 {
            None
        } else {
            al.a_to_b.get(&(c.start_block as usize)).map(|&x| x as i64)
        }
    };
    let b_block = |c: &Comment| -> Option<i64> { Some(c.start_block) };
    let layers: [(&'static str, KeyFn); 6] = [
        ("block+identity+anchor+author", |c, blk| {
            format!(
                "{blk:?}\u{1}{}\u{1}{}\u{1}{}",
                ident(c),
                norm(&c.anchor_text),
                c.author
            )
        }),
        ("block+identity+anchor", |c, blk| {
            format!("{blk:?}\u{1}{}\u{1}{}", ident(c), norm(&c.anchor_text))
        }),
        ("identity+anchor+author", |c, _| {
            format!("{}\u{1}{}\u{1}{}", ident(c), norm(&c.anchor_text), c.author)
        }),
        ("identity+anchor", |c, _| {
            format!("{}\u{1}{}", ident(c), norm(&c.anchor_text))
        }),
        ("block+identity", |c, blk| {
            format!("{blk:?}\u{1}{}", ident(c))
        }),
        ("identity", |c, _| ident(c)),
    ];
    let order = |d: &Document| {
        let mut v: Vec<usize> = (0..d.comments.len()).collect();
        v.sort_by_key(|&i| (d.comments[i].start_block, d.comments[i].start_char));
        v
    };
    let mut open_a = order(a);
    let mut open_b = order(b);
    let mut pairs: Vec<CommentPair> = Vec::new();

    let mut by_durable: HashMap<&str, usize> = HashMap::new();
    for &j in &open_b {
        if let Some(d) = b.comments[j].durable_id.as_deref() {
            by_durable.entry(d).or_insert(j);
        }
    }
    if !by_durable.is_empty() {
        let mut still = Vec::new();
        let mut taken = HashSet::new();
        for &i in &open_a {
            let hit = a.comments[i]
                .durable_id
                .as_deref()
                .and_then(|d| by_durable.get(d))
                .copied();
            match hit {
                Some(j) if !taken.contains(&j) => {
                    taken.insert(j);
                    pairs.push(CommentPair {
                        a: Some(i),
                        b: Some(j),
                        level: "durableId",
                        changes: Vec::new(),
                    });
                }
                _ => still.push(i),
            }
        }
        open_a = still;
        open_b.retain(|j| !taken.contains(j));
    }
    for (name, keyfn) in layers {
        if open_a.is_empty() || open_b.is_empty() {
            break;
        }
        let mut buckets: HashMap<String, std::collections::VecDeque<usize>> = HashMap::new();
        for &j in &open_b {
            buckets
                .entry(keyfn(&b.comments[j], b_block(&b.comments[j])))
                .or_default()
                .push_back(j);
        }
        let mut still = Vec::new();
        let mut taken = HashSet::new();
        for &i in &open_a {
            let mut hit = None;
            if let Some(bucket) = buckets.get_mut(&keyfn(&a.comments[i], a_block(&a.comments[i]))) {
                while let Some(j) = bucket.pop_front() {
                    if !taken.contains(&j) {
                        hit = Some(j);
                        break;
                    }
                }
            }
            match hit {
                Some(j) => {
                    taken.insert(j);
                    pairs.push(CommentPair {
                        a: Some(i),
                        b: Some(j),
                        level: name,
                        changes: Vec::new(),
                    });
                }
                None => still.push(i),
            }
        }
        open_a = still;
        open_b.retain(|j| !taken.contains(j));
    }
    if !open_a.is_empty() && !open_b.is_empty() {
        let ta: Vec<String> = open_a
            .iter()
            .map(|&i| norm(&a.comments[i].text()))
            .collect();
        let tb: Vec<String> = open_b
            .iter()
            .map(|&j| norm(&b.comments[j].text()))
            .collect();
        let mut in_block: HashMap<Option<i64>, Vec<usize>> = HashMap::new();
        for (j, &cj) in open_b.iter().enumerate() {
            in_block
                .entry(b_block(&b.comments[cj]))
                .or_default()
                .push(j);
        }
        let loose: Vec<usize> = (0..open_a.len())
            .filter(|&i| a_block(&a.comments[open_a[i]]).is_none())
            .collect();
        let mut cand: Vec<(usize, usize)> = Vec::new();
        for (i, &ci) in open_a.iter().enumerate() {
            if let Some(blk) = a_block(&a.comments[ci]) {
                for &j in in_block
                    .get(&Some(blk))
                    .map(|v| v.as_slice())
                    .unwrap_or(&[])
                {
                    cand.push((i, j));
                }
            }
        }
        let loose_t: Vec<String> = loose.iter().map(|&i| ta[i].clone()).collect();
        cand.extend(
            shortlist::pairs(&loose_t, &tb, FUZZY_SHARE)
                .into_iter()
                .map(|(x, j)| (loose[x], j)),
        );
        cand.sort();
        let mut scored = Vec::new();
        for (i, j) in cand {
            let (x, y): (Vec<char>, Vec<char>) = (ta[i].chars().collect(), tb[j].chars().collect());
            let r = seqmatch::ratio_floor(&x, &y, FUZZY_MIN);
            if r >= FUZZY_MIN {
                scored.push((r, open_a[i], open_b[j]));
            }
        }
        scored.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut used_a = HashSet::new();
        let mut used_b = HashSet::new();
        for (_, i, j) in scored {
            if used_a.contains(&i) || used_b.contains(&j) {
                continue;
            }
            used_a.insert(i);
            used_b.insert(j);
            pairs.push(CommentPair {
                a: Some(i),
                b: Some(j),
                level: "similarity",
                changes: Vec::new(),
            });
        }
        open_a.retain(|i| !used_a.contains(i));
        open_b.retain(|j| !used_b.contains(j));
    }
    let twin: HashMap<String, String> = pairs
        .iter()
        .filter_map(|p| Some((a.comments[p.a?].cid.clone(), b.comments[p.b?].cid.clone())))
        .collect();
    for p in &mut pairs {
        if let (Some(i), Some(j)) = (p.a, p.b) {
            p.changes = classify(&a.comments[i], &b.comments[j], al, a, b, &twin);
        }
    }
    pairs.extend(open_a.into_iter().map(|i| CommentPair {
        a: Some(i),
        b: None,
        level: "unmatched",
        changes: Vec::new(),
    }));
    pairs.extend(open_b.into_iter().map(|j| CommentPair {
        a: None,
        b: Some(j),
        level: "unmatched",
        changes: Vec::new(),
    }));
    pairs.sort_by_key(|p| {
        let c = match p.b {
            Some(j) => &b.comments[j],
            None => &a.comments[p.a.unwrap_or(0)],
        };
        (c.start_block, c.start_char)
    });
    CommentDiff { pairs }
}
