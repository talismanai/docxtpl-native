//! Sentences that moved: text that left one place and arrived in another.
//!
//! The alignment already sees a whole paragraph that moved. A sentence taken
//! from one paragraph and pasted into another would otherwise be two
//! unrelated changes. The unit is the whole sentence (not the stretch the word
//! diff marked, whose edges shift with neighbouring words), with a minimum of
//! words: a short phrase that disappears here and appears there is usually a
//! coincidence. A sentence edited in place is paired as an edit before any
//! search elsewhere.

use crate::align::{MOVE_SHARE, Pair, PairOp};
use crate::focus::Sentences;
use crate::inline::{self, Op};
use crate::model::Block;
use crate::seqmatch::{self, Tag};
use crate::text::{is_space, string, words};
use crate::{jinja, shortlist};
use std::collections::{HashMap, HashSet};

const MOVE_MIN: f64 = 0.90;
const EDIT_MIN: f64 = 0.50;
const MIN_WORDS: usize = 4;
const MIN_CHARS: usize = 25;
const EDGE: &str = " \t\u{a0}.;:,";

#[derive(Debug, Clone)]
pub struct SentenceMove {
    pub a_block: usize,
    pub a0: usize,
    pub a1: usize,
    pub b_block: usize,
    pub b0: usize,
    pub b1: usize,
    pub similarity: f64,
    pub sentences: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SentenceMoves {
    pub moves: Vec<SentenceMove>,
    /// Alignment pairs whose whole text the moves explain.
    pub consumed: HashSet<usize>,
}

impl SentenceMoves {
    pub fn outs(&self, a_block: usize) -> Vec<(usize, usize, usize)> {
        self.moves
            .iter()
            .enumerate()
            .filter(|(_, m)| m.a_block == a_block)
            .map(|(n, m)| (m.a0, m.a1, n))
            .collect()
    }
    pub fn ins(&self, b_block: usize) -> Vec<(usize, usize, usize)> {
        self.moves
            .iter()
            .enumerate()
            .filter(|(_, m)| m.b_block == b_block)
            .map(|(n, m)| (m.b0, m.b1, n))
            .collect()
    }
}

fn norm(c: &[char]) -> String {
    crate::text::strip_set(&crate::text::norm(&string(c)), EDGE).to_string()
}

fn units(s: &Sentences, c: &[char]) -> Vec<(usize, usize)> {
    if c.is_empty() { Vec::new() } else { s.spans(c) }
}

fn trim(c: &[char], mut s: usize, mut e: usize) -> (usize, usize) {
    while s < e && is_space(c[s]) {
        s += 1;
    }
    while e > s && is_space(c[e - 1]) {
        e -= 1;
    }
    (s, e)
}

fn eligible(c: &[char]) -> bool {
    let prose = jinja::strip(&string(c));
    let prose = crate::text::strip(&prose);
    prose.chars().count() >= MIN_CHARS && words(prose).len() >= MIN_WORDS
}

fn ratio(x: &str, y: &str, floor: f64) -> f64 {
    if x == y {
        return 1.0;
    }
    let (cx, cy): (Vec<char>, Vec<char>) = (x.chars().collect(), y.chars().collect());
    seqmatch::ratio_floor(&cx, &cy, floor)
}

struct Cand {
    block: usize,
    unit: usize,
    s: usize,
    e: usize,
    key: String,
}

fn changed_units(sent: &Sentences, a: &[char], b: &[char]) -> (Vec<usize>, Vec<usize>) {
    let (ua, ub) = (units(sent, a), units(sent, b));
    let ka: Vec<String> = ua.iter().map(|&(s, e)| norm(&a[s..e])).collect();
    let kb: Vec<String> = ub.iter().map(|&(s, e)| norm(&b[s..e])).collect();
    let mut lost = Vec::new();
    let mut gained = Vec::new();
    for o in seqmatch::opcodes(&ka, &kb) {
        if o.tag == Tag::Equal {
            continue;
        }
        let mut la: Vec<usize> = (o.i1..o.i2).collect();
        let mut lb: Vec<usize> = (o.j1..o.j2).collect();
        if o.tag == Tag::Replace {
            let mut scored: Vec<(f64, usize, usize)> = la
                .iter()
                .flat_map(|&i| lb.iter().map(move |&j| (i, j)))
                .map(|(i, j)| (ratio(&ka[i], &kb[j], EDIT_MIN), i, j))
                .collect();
            scored.sort_by(|x, y| {
                y.0.partial_cmp(&x.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(x.1.cmp(&y.1))
                    .then(x.2.cmp(&y.2))
            });
            for (r, i, j) in scored {
                if r < EDIT_MIN {
                    break;
                }
                if la.contains(&i) && lb.contains(&j) {
                    la.retain(|&x| x != i);
                    lb.retain(|&x| x != j);
                }
            }
        }
        lost.extend(la);
        gained.extend(lb);
    }
    (lost, gained)
}

fn candidates(
    sent: &Sentences,
    pairs: &[Pair],
    a: &[Block],
    b: &[Block],
) -> (Vec<Cand>, Vec<Cand>) {
    let mut lost = Vec::new();
    let mut gained = Vec::new();
    let add = |bucket: &mut Vec<Cand>, blk: &Block, us: &[(usize, usize)], idx: &[usize]| {
        for &u in idx {
            let (s, e) = trim(&blk.chars, us[u].0, us[u].1);
            if s < e && eligible(&blk.chars[s..e]) {
                bucket.push(Cand {
                    block: blk.index,
                    unit: u,
                    s,
                    e,
                    key: norm(&blk.chars[s..e]),
                });
            }
        }
    };
    for p in pairs {
        match p.op {
            PairOp::Changed => {
                let (x, y) = (&a[p.a.unwrap_or(0)], &b[p.b.unwrap_or(0)]);
                let (la, lb) = changed_units(sent, &x.chars, &y.chars);
                add(&mut lost, x, &units(sent, &x.chars), &la);
                add(&mut gained, y, &units(sent, &y.chars), &lb);
            }
            PairOp::Delete => {
                let x = &a[p.a.unwrap_or(0)];
                if !x.blank() {
                    let ua = units(sent, &x.chars);
                    add(&mut lost, x, &ua, &(0..ua.len()).collect::<Vec<_>>());
                }
            }
            PairOp::Insert => {
                let y = &b[p.b.unwrap_or(0)];
                if !y.blank() {
                    let ub = units(sent, &y.chars);
                    add(&mut gained, y, &ub, &(0..ub.len()).collect::<Vec<_>>());
                }
            }
            _ => {}
        }
    }
    (lost, gained)
}

fn matches(lost: &[Cand], gained: &[Cand]) -> Vec<(usize, usize, f64)> {
    let mut out = Vec::new();
    let mut used_l = HashSet::new();
    let mut used_g = HashSet::new();
    let mut by_key: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, g) in gained.iter().enumerate() {
        by_key.entry(g.key.as_str()).or_default().push(j);
    }
    for (i, c) in lost.iter().enumerate() {
        if let Some(js) = by_key.get(c.key.as_str())
            && let Some(&j) = js.iter().find(|j| !used_g.contains(*j))
        {
            used_l.insert(i);
            used_g.insert(j);
            out.push((i, j, 1.0));
        }
    }
    let rest_l: Vec<usize> = (0..lost.len()).filter(|i| !used_l.contains(i)).collect();
    let rest_g: Vec<usize> = (0..gained.len()).filter(|j| !used_g.contains(j)).collect();
    let kl: Vec<String> = rest_l.iter().map(|&i| lost[i].key.clone()).collect();
    let kg: Vec<String> = rest_g.iter().map(|&j| gained[j].key.clone()).collect();
    let mut scored = Vec::new();
    for (x, y) in shortlist::pairs(&kl, &kg, MOVE_SHARE) {
        let (i, j) = (rest_l[x], rest_g[y]);
        let r = ratio(&lost[i].key, &gained[j].key, MOVE_MIN);
        if r >= MOVE_MIN {
            scored.push((r, i, j));
        }
    }
    scored.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(x.1.cmp(&y.1))
            .then(x.2.cmp(&y.2))
    });
    for (r, i, j) in scored {
        if used_l.contains(&i) || used_g.contains(&j) {
            continue;
        }
        used_l.insert(i);
        used_g.insert(j);
        out.push((i, j, r));
    }
    out
}

fn merge(lost: &[Cand], gained: &[Cand], mut found: Vec<(usize, usize, f64)>) -> Vec<SentenceMove> {
    found.sort_by_key(|&(i, _, _)| (lost[i].block, lost[i].unit));
    let mut out: Vec<SentenceMove> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    for (i, j, r) in found {
        let (c, g) = (&lost[i], &gained[j]);
        let adjacent = last.is_some_and(|(li, lj)| {
            c.block == lost[li].block
                && c.unit == lost[li].unit + 1
                && g.block == gained[lj].block
                && g.unit == gained[lj].unit + 1
        });
        if adjacent {
            if let Some(m) = out.last_mut() {
                m.a1 = c.e;
                m.b1 = g.e;
                m.similarity = m.similarity.min(r);
                m.sentences += 1;
            }
        } else {
            out.push(SentenceMove {
                a_block: c.block,
                a0: c.s,
                a1: c.e,
                b_block: g.block,
                b0: g.s,
                b1: g.e,
                similarity: r,
                sentences: 1,
            });
        }
        last = Some((i, j));
    }
    out
}

/// Does the paragraph carry something besides the text that moved?
fn carries(blk: &Block) -> bool {
    !blk.images.is_empty() || !blk.extras.is_empty() || blk.runs.iter().any(|r| r.fmt.hidden)
}

pub fn detect(sent: &Sentences, pairs: &[Pair], a: &[Block], b: &[Block]) -> SentenceMoves {
    let (lost, gained) = candidates(sent, pairs, a, b);
    if lost.is_empty() || gained.is_empty() {
        return SentenceMoves::default();
    }
    let found = matches(&lost, &gained);
    let mut result = SentenceMoves {
        moves: merge(&lost, &gained, found),
        consumed: HashSet::new(),
    };
    if result.moves.is_empty() {
        return result;
    }
    // Only a paragraph a sentence left (or reached), and that carried
    // nothing else, can be consumed by the move.
    for (n, p) in pairs.iter().enumerate() {
        let (blk, spans) = match p.op {
            PairOp::Delete => {
                let x = &a[p.a.unwrap_or(0)];
                (x, result.outs(x.index))
            }
            PairOp::Insert => {
                let y = &b[p.b.unwrap_or(0)];
                (y, result.ins(y.index))
            }
            _ => continue,
        };
        if !spans.is_empty()
            && !carries(blk)
            && !crate::text::has_word(&residual(sent, &blk.chars, &spans))
        {
            result.consumed.insert(n);
        }
    }
    result
}

fn covered(
    us: &[(usize, usize)],
    c: &[char],
    spans: &[(usize, usize, usize)],
) -> Vec<Option<usize>> {
    us.iter()
        .map(|&(s, e)| {
            let (ts, te) = trim(c, s, e);
            spans
                .iter()
                .find(|&&(m0, m1, _)| ts < te && m0 <= ts && te <= m1)
                .map(|&(_, _, n)| n)
        })
        .collect()
}

/// The text without the sentences that left (or arrived) by moving.
pub fn residual(sent: &Sentences, c: &[char], spans: &[(usize, usize, usize)]) -> String {
    if spans.is_empty() {
        return string(c);
    }
    let us = units(sent, c);
    let moved = covered(&us, c, spans);
    us.iter()
        .zip(moved)
        .filter(|(_, n)| n.is_none())
        .map(|(&(s, e), _)| string(&c[s..e]))
        .collect()
}

/// With what moved taken out, is the same text left (ignoring spacing)?
pub fn same_prose(x: &str, y: &str) -> bool {
    crate::text::collapse(x) == crate::text::collapse(y)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegOp {
    Equal,
    Insert,
    Delete,
    MovedOut,
    MovedIn,
}

impl From<Op> for SegOp {
    fn from(op: Op) -> SegOp {
        match op {
            Op::Equal => SegOp::Equal,
            Op::Insert => SegOp::Insert,
            Op::Delete => SegOp::Delete,
        }
    }
}

/// A diff segment, with the move number for moved text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seg {
    pub op: SegOp,
    pub a0: usize,
    pub a1: usize,
    pub b0: usize,
    pub b1: usize,
    pub n: Option<usize>,
}

/// The diff of a paragraph that lost or gained sentences by moving: the
/// moved sentences as `MovedOut`/`MovedIn`, the rest compared sentence by
/// sentence and, inside edited sentences, word by word.
pub fn segments(
    sent: &Sentences,
    a: &[char],
    b: &[char],
    outs: &[(usize, usize, usize)],
    ins: &[(usize, usize, usize)],
) -> Vec<Seg> {
    let (ua, ub) = (units(sent, a), units(sent, b));
    let (ma, mb) = (covered(&ua, a, outs), covered(&ub, b, ins));
    let ka: Vec<String> = ua
        .iter()
        .zip(&ma)
        .map(|(&(s, e), n)| {
            n.map(|n| format!("\0out{n}"))
                .unwrap_or_else(|| norm(&a[s..e]))
        })
        .collect();
    let kb: Vec<String> = ub
        .iter()
        .zip(&mb)
        .map(|(&(s, e), n)| {
            n.map(|n| format!("\0in{n}"))
                .unwrap_or_else(|| norm(&b[s..e]))
        })
        .collect();

    struct St<'x> {
        out: Vec<Seg>,
        cur: (usize, usize),
        a: &'x [char],
        b: &'x [char],
    }
    impl St<'_> {
        fn emit(
            &mut self,
            op: SegOp,
            a0: usize,
            a1: usize,
            b0: usize,
            b1: usize,
            n: Option<usize>,
        ) {
            self.out.push(Seg {
                op,
                a0,
                a1,
                b0,
                b1,
                n,
            });
            self.cur = (a1, b1);
        }
    }
    let mut st = St {
        out: Vec::new(),
        cur: (0, 0),
        a,
        b,
    };
    let moved_a = |st: &mut St, i: usize| {
        let (s, e) = ua[i];
        let c1 = st.cur.1;
        st.emit(SegOp::MovedOut, s, e, c1, c1, ma[i]);
    };
    let moved_b = |st: &mut St, j: usize| {
        let (s, e) = ub[j];
        let c0 = st.cur.0;
        st.emit(SegOp::MovedIn, c0, c0, s, e, mb[j]);
    };
    let pair_text = |st: &mut St, ia: &[usize], jb: &[usize]| {
        let (a0, a1) = if ia.is_empty() {
            (st.cur.0, st.cur.0)
        } else {
            (ua[ia[0]].0, ua[ia[ia.len() - 1]].1)
        };
        let (b0, b1) = if jb.is_empty() {
            (st.cur.1, st.cur.1)
        } else {
            (ub[jb[0]].0, ub[jb[jb.len() - 1]].1)
        };
        let (xa, xb) = (string(&st.a[a0..a1]), string(&st.b[b0..b1]));
        if crate::text::strip(&xa) == crate::text::strip(&xb) {
            if a1 > a0 || b1 > b0 {
                st.emit(SegOp::Equal, a0, a1, b0, b1, None);
            }
            return;
        }
        for &(op, p0, p1, q0, q1) in inline::diff_offsets(&st.a[a0..a1], &st.b[b0..b1], true).iter()
        {
            st.emit(op.into(), a0 + p0, a0 + p1, b0 + q0, b0 + q1, None);
        }
    };
    let groups =
        |idx: std::ops::Range<usize>, moved: &[Option<usize>]| -> Vec<(bool, Vec<usize>)> {
            let mut gs: Vec<(bool, Vec<usize>)> = Vec::new();
            for k in idx {
                let is_moved = moved[k].is_some();
                match gs.last_mut() {
                    Some(last) if !is_moved && !last.0 => last.1.push(k),
                    _ => gs.push((is_moved, vec![k])),
                }
            }
            gs
        };
    for o in seqmatch::opcodes(&ka, &kb) {
        if o.tag == Tag::Equal {
            for k in 0..(o.i2 - o.i1) {
                pair_text(&mut st, &[o.i1 + k], &[o.j1 + k]);
            }
            continue;
        }
        let ga = groups(o.i1..o.i2, &ma);
        let gb = groups(o.j1..o.j2, &mb);
        let na: Vec<&Vec<usize>> = ga.iter().filter(|g| !g.0).map(|g| &g.1).collect();
        let nb: Vec<&Vec<usize>> = gb.iter().filter(|g| !g.0).map(|g| &g.1).collect();
        let (mut ia, mut ib) = (0, 0);
        for k in 0..na.len().max(nb.len()) {
            while ia < ga.len() && ga[ia].0 {
                moved_a(&mut st, ga[ia].1[0]);
                ia += 1;
            }
            while ib < gb.len() && gb[ib].0 {
                moved_b(&mut st, gb[ib].1[0]);
                ib += 1;
            }
            let left: &[usize] = na.get(k).map(|v| v.as_slice()).unwrap_or(&[]);
            let right: &[usize] = nb.get(k).map(|v| v.as_slice()).unwrap_or(&[]);
            pair_text(&mut st, left, right);
            if !left.is_empty() {
                ia += 1;
            }
            if !right.is_empty() {
                ib += 1;
            }
        }
        for g in &ga[ia.min(ga.len())..] {
            moved_a(&mut st, g.1[0]);
        }
        for g in &gb[ib.min(gb.len())..] {
            moved_b(&mut st, g.1[0]);
        }
    }
    let mut merged: Vec<Seg> = Vec::new();
    for s in st.out {
        if s.a0 == s.a1 && s.b0 == s.b1 {
            continue;
        }
        if let Some(p) = merged.last_mut()
            && s.n.is_some()
            && p.n.is_some()
            && p.op == s.op
            && p.n == s.n
        {
            *p = Seg {
                op: s.op,
                a0: p.a0,
                a1: s.a1,
                b0: p.b0,
                b1: s.b1,
                n: s.n,
            };
            continue;
        }
        merged.push(s);
    }
    merged
}
