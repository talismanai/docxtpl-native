//! Paragraph alignment between two versions, with move detection.
//!
//! Three passes: the matcher over normalized text resolves most of it; inside
//! each replaced region, similar paragraphs pair up so that a two-word edit
//! is not a wall of removal plus insertion; what is left removed and inserted
//! is crossed for paragraphs that moved.

use crate::model::Block;
use crate::seqmatch::{self, Tag};
use crate::shortlist;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairOp {
    Equal,
    Changed,
    Delete,
    Insert,
    Move,
}

pub const PAIR_MIN: f64 = 0.50;
pub const MOVE_MIN: f64 = 0.85;
pub const PAIR_SHARE: f64 = 0.15;
pub const MOVE_SHARE: f64 = 0.30;

/// One row of the alignment. `a` and `b` are block indices.
#[derive(Debug, Clone)]
pub struct Pair {
    pub op: PairOp,
    pub a: Option<usize>,
    pub b: Option<usize>,
    pub similarity: f64,
    /// The other side's pair index, for a move.
    pub partner: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Alignment {
    pub pairs: Vec<Pair>,
    pub a_to_b: HashMap<usize, usize>,
    pub b_to_a: HashMap<usize, usize>,
    pub pair_by_a: HashMap<usize, usize>,
}

impl Alignment {
    /// The pairs that are the same paragraph in both versions, moved ones included.
    pub fn matched(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for p in &self.pairs {
            if let (Some(a), Some(b)) = (p.a, p.b) {
                out.push((a, b));
            } else if p.op == PairOp::Move
                && let (Some(a), Some(partner)) = (p.a, p.partner)
                && let Some(b) = self.pairs[partner].b
            {
                out.push((a, b));
            }
        }
        out
    }
}

fn pair_region(
    a: &[usize],
    b: &[usize],
    an: &[String],
    bn: &[String],
) -> Vec<(Option<usize>, Option<usize>, f64)> {
    let ra: Vec<String> = a.iter().map(|&i| an[i].clone()).collect();
    let rb: Vec<String> = b.iter().map(|&j| bn[j].clone()).collect();
    let ca: Vec<Vec<char>> = ra.iter().map(|s| s.chars().collect()).collect();
    let cb: Vec<Vec<char>> = rb.iter().map(|s| s.chars().collect()).collect();
    let mut scored = Vec::new();
    for (i, j) in shortlist::pairs(&ra, &rb, PAIR_SHARE) {
        if ca[i].is_empty() || cb[j].is_empty() {
            continue;
        }
        let r = seqmatch::ratio_floor(&ca[i], &cb[j], PAIR_MIN);
        if r >= PAIR_MIN {
            scored.push((r, i, j));
        }
    }
    scored.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(x.1.cmp(&y.1))
            .then(x.2.cmp(&y.2))
    });
    let mut used_a = std::collections::HashSet::new();
    let mut used_b = std::collections::HashSet::new();
    let mut matched: HashMap<usize, (usize, f64)> = HashMap::new();
    for (r, i, j) in scored {
        if used_a.contains(&i) || used_b.contains(&j) {
            continue;
        }
        used_a.insert(i);
        used_b.insert(j);
        matched.insert(i, (j, r));
    }
    // Back in document order; crossing matches become removal plus insertion.
    let mut out = Vec::new();
    let mut next_b = 0;
    for (i, &ba) in a.iter().enumerate() {
        match matched.get(&i) {
            Some(&(j, r)) if j >= next_b => {
                for &k in &b[next_b..j] {
                    out.push((None, Some(k), 0.0));
                }
                out.push((Some(ba), Some(b[j]), r));
                next_b = j + 1;
            }
            _ => out.push((Some(ba), None, 0.0)),
        }
    }
    for &k in &b[next_b..] {
        out.push((None, Some(k), 0.0));
    }
    out
}

pub fn align(a_blocks: &[Block], b_blocks: &[Block]) -> Alignment {
    let an: Vec<String> = a_blocks.iter().map(Block::norm).collect();
    let bn: Vec<String> = b_blocks.iter().map(Block::norm).collect();
    let mut pairs = Vec::new();
    let pair = |op, a, b, similarity| Pair {
        op,
        a,
        b,
        similarity,
        partner: None,
    };
    for o in seqmatch::opcodes(&an, &bn) {
        match o.tag {
            Tag::Equal => {
                for k in 0..(o.i2 - o.i1) {
                    pairs.push(pair(PairOp::Equal, Some(o.i1 + k), Some(o.j1 + k), 1.0));
                }
            }
            Tag::Delete => {
                pairs.extend((o.i1..o.i2).map(|i| pair(PairOp::Delete, Some(i), None, 1.0)))
            }
            Tag::Insert => {
                pairs.extend((o.j1..o.j2).map(|j| pair(PairOp::Insert, None, Some(j), 1.0)))
            }
            Tag::Replace => {
                let ra: Vec<usize> = (o.i1..o.i2).collect();
                let rb: Vec<usize> = (o.j1..o.j2).collect();
                for (x, y, r) in pair_region(&ra, &rb, &an, &bn) {
                    pairs.push(match (x, y) {
                        (Some(_), Some(_)) => pair(PairOp::Changed, x, y, r),
                        (Some(_), None) => pair(PairOp::Delete, x, None, 1.0),
                        _ => pair(PairOp::Insert, None, y, 1.0),
                    });
                }
            }
        }
    }
    detect_moves(&mut pairs, &an, &bn);
    let mut al = Alignment {
        pairs,
        ..Alignment::default()
    };
    for (n, p) in al.pairs.iter().enumerate() {
        if let Some(a) = p.a {
            al.pair_by_a.insert(a, n);
        }
        if let (Some(a), Some(b)) = (p.a, p.b) {
            al.a_to_b.insert(a, b);
            al.b_to_a.insert(b, a);
        }
    }
    al
}

fn link(pairs: &mut [Pair], n: usize, m: usize, r: f64) {
    for (x, y) in [(n, m), (m, n)] {
        pairs[x].op = PairOp::Move;
        pairs[x].partner = Some(y);
        pairs[x].similarity = r;
    }
}

fn detect_moves(pairs: &mut [Pair], an: &[String], bn: &[String]) {
    let dels: Vec<usize> = (0..pairs.len())
        .filter(|&n| pairs[n].op == PairOp::Delete && pairs[n].a.is_some_and(|a| !an[a].is_empty()))
        .collect();
    let inss: Vec<usize> = (0..pairs.len())
        .filter(|&n| pairs[n].op == PairOp::Insert && pairs[n].b.is_some_and(|b| !bn[b].is_empty()))
        .collect();
    if dels.is_empty() || inss.is_empty() {
        return;
    }
    let mut by_text: HashMap<&str, std::collections::VecDeque<usize>> = HashMap::new();
    for &m in &inss {
        by_text
            .entry(bn[pairs[m].b.unwrap_or(0)].as_str())
            .or_default()
            .push_back(m);
    }
    let mut taken = std::collections::HashSet::new();
    for &n in &dels {
        let key = an[pairs[n].a.unwrap_or(0)].clone();
        if let Some(bucket) = by_text.get_mut(key.as_str()) {
            while let Some(m) = bucket.pop_front() {
                if taken.contains(&m) {
                    continue;
                }
                link(pairs, n, m, 1.0);
                taken.insert(m);
                break;
            }
        }
    }
    let rest_d: Vec<usize> = dels
        .iter()
        .copied()
        .filter(|&n| pairs[n].op == PairOp::Delete)
        .collect();
    let rest_i: Vec<usize> = inss
        .iter()
        .copied()
        .filter(|&m| !taken.contains(&m) && pairs[m].op == PairOp::Insert)
        .collect();
    let dn: Vec<String> = rest_d
        .iter()
        .map(|&n| an[pairs[n].a.unwrap_or(0)].clone())
        .collect();
    let im: Vec<String> = rest_i
        .iter()
        .map(|&m| bn[pairs[m].b.unwrap_or(0)].clone())
        .collect();
    let mut scored = Vec::new();
    for (i, j) in shortlist::pairs(&dn, &im, MOVE_SHARE) {
        let (x, y): (Vec<char>, Vec<char>) = (dn[i].chars().collect(), im[j].chars().collect());
        if x.is_empty() || y.is_empty() {
            continue;
        }
        let r = seqmatch::ratio_floor(&x, &y, MOVE_MIN);
        if r >= MOVE_MIN {
            scored.push((r, rest_d[i], rest_i[j]));
        }
    }
    // Stable sort by ratio only, as the reference does.
    scored.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut used = std::collections::HashSet::new();
    for (r, n, m) in scored {
        if used.contains(&n) || used.contains(&m) {
            continue;
        }
        link(pairs, n, m, r);
        used.insert(n);
        used.insert(m);
    }
}
