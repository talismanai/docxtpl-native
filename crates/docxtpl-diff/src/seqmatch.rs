//! Ratcliff/Obershelp sequence matching, as Python's `difflib.SequenceMatcher`
//! computes it with `autojunk=False` and no junk predicate.
//!
//! Every alignment in this crate (paragraphs, sentences, words, tags,
//! drawings) goes through this one algorithm, so that the same inputs always
//! produce the same opcodes, ties included: the longest match is the one that
//! starts earliest in `a`, then earliest in `b`, and the recursion visits the
//! right-hand region before the left-hand one, as difflib's queue does.

use std::collections::HashMap;
use std::hash::Hash;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Equal,
    Replace,
    Delete,
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opcode {
    pub tag: Tag,
    pub i1: usize,
    pub i2: usize,
    pub j1: usize,
    pub j2: usize,
}

/// A matcher over two sequences, interned to integers once.
pub struct Matcher {
    a: Vec<u32>,
    b: Vec<u32>,
    b2j: Vec<Vec<usize>>,
    blocks: Option<Vec<(usize, usize, usize)>>,
}

impl Matcher {
    pub fn new<'x, T: Eq + Hash>(a: &'x [T], b: &'x [T]) -> Matcher {
        let mut ids: HashMap<&'x T, u32> = HashMap::new();
        let mut intern = |x: &'x T| -> u32 {
            let next = ids.len() as u32;
            *ids.entry(x).or_insert(next)
        };
        let ai: Vec<u32> = a.iter().map(&mut intern).collect();
        let bi: Vec<u32> = b.iter().map(&mut intern).collect();
        let symbols = ids.len();
        let mut b2j = vec![Vec::new(); symbols];
        for (j, &x) in bi.iter().enumerate() {
            b2j[x as usize].push(j);
        }
        Matcher {
            a: ai,
            b: bi,
            b2j,
            blocks: None,
        }
    }

    fn longest(
        &self,
        alo: usize,
        ahi: usize,
        blo: usize,
        bhi: usize,
        j2len: &mut HashMap<usize, usize>,
    ) -> (usize, usize, usize) {
        let (a, b) = (&self.a, &self.b);
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        j2len.clear();
        let mut next: HashMap<usize, usize> = HashMap::new();
        for (i, &ai) in a.iter().enumerate().take(ahi).skip(alo) {
            next.clear();
            for &j in &self.b2j[ai as usize] {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j
                    .checked_sub(1)
                    .and_then(|p| j2len.get(&p).copied())
                    .unwrap_or(0)
                    + 1;
                next.insert(j, k);
                if k > bestsize {
                    besti = i + 1 - k;
                    bestj = j + 1 - k;
                    bestsize = k;
                }
            }
            std::mem::swap(j2len, &mut next);
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a[besti + bestsize] == b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    }

    pub fn matching_blocks(&mut self) -> &[(usize, usize, usize)] {
        if self.blocks.is_none() {
            let (la, lb) = (self.a.len(), self.b.len());
            let mut queue = vec![(0, la, 0, lb)];
            let mut found = Vec::new();
            let mut j2len = HashMap::new();
            while let Some((alo, ahi, blo, bhi)) = queue.pop() {
                let (i, j, k) = self.longest(alo, ahi, blo, bhi, &mut j2len);
                if k > 0 {
                    found.push((i, j, k));
                    if alo < i && blo < j {
                        queue.push((alo, i, blo, j));
                    }
                    if i + k < ahi && j + k < bhi {
                        queue.push((i + k, ahi, j + k, bhi));
                    }
                }
            }
            found.sort();
            let (mut i1, mut j1, mut k1) = (0, 0, 0);
            let mut out = Vec::new();
            for (i2, j2, k2) in found {
                if i1 + k1 == i2 && j1 + k1 == j2 {
                    k1 += k2;
                } else {
                    if k1 > 0 {
                        out.push((i1, j1, k1));
                    }
                    (i1, j1, k1) = (i2, j2, k2);
                }
            }
            if k1 > 0 {
                out.push((i1, j1, k1));
            }
            out.push((la, lb, 0));
            self.blocks = Some(out);
        }
        self.blocks.as_deref().unwrap_or(&[])
    }

    pub fn opcodes(&mut self) -> Vec<Opcode> {
        let blocks = self.matching_blocks().to_vec();
        let (mut i, mut j) = (0, 0);
        let mut out = Vec::new();
        for (ai, bj, size) in blocks {
            let tag = if i < ai && j < bj {
                Some(Tag::Replace)
            } else if i < ai {
                Some(Tag::Delete)
            } else if j < bj {
                Some(Tag::Insert)
            } else {
                None
            };
            if let Some(tag) = tag {
                out.push(Opcode {
                    tag,
                    i1: i,
                    i2: ai,
                    j1: j,
                    j2: bj,
                });
            }
            i = ai + size;
            j = bj + size;
            if size > 0 {
                out.push(Opcode {
                    tag: Tag::Equal,
                    i1: ai,
                    i2: i,
                    j1: bj,
                    j2: j,
                });
            }
        }
        out
    }

    pub fn ratio(&mut self) -> f64 {
        let total = self.a.len() + self.b.len();
        let matches: usize = self.matching_blocks().iter().map(|m| m.2).sum();
        if total == 0 {
            1.0
        } else {
            2.0 * matches as f64 / total as f64
        }
    }

    pub fn quick_ratio(&self) -> f64 {
        let total = self.a.len() + self.b.len();
        if total == 0 {
            return 1.0;
        }
        let mut avail: HashMap<u32, i64> = HashMap::new();
        for &x in &self.b {
            *avail.entry(x).or_insert(0) += 1;
        }
        let mut matches = 0usize;
        for &x in &self.a {
            let n = avail.entry(x).or_insert(0);
            if *n > 0 {
                matches += 1;
            }
            *n -= 1;
        }
        2.0 * matches as f64 / total as f64
    }

    pub fn real_quick_ratio(&self) -> f64 {
        let (la, lb) = (self.a.len(), self.b.len());
        if la + lb == 0 {
            1.0
        } else {
            2.0 * la.min(lb) as f64 / (la + lb) as f64
        }
    }
}

/// Opcodes between two sequences.
pub fn opcodes<T: Eq + Hash>(a: &[T], b: &[T]) -> Vec<Opcode> {
    Matcher::new(a, b).opcodes()
}

/// Character similarity of two texts, as `SequenceMatcher(None, x, y).ratio()`.
pub fn ratio(x: &[char], y: &[char]) -> f64 {
    Matcher::new(x, y).ratio()
}

/// The ratio, or 0.0 when it cannot reach `floor`: the two quick ratios are
/// cheap upper bounds, so cutting by them changes no result above the floor.
pub fn ratio_floor(x: &[char], y: &[char], floor: f64) -> f64 {
    let mut m = Matcher::new(x, y);
    if m.real_quick_ratio() < floor || m.quick_ratio() < floor {
        return 0.0;
    }
    m.ratio()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn matches_difflib_opcodes() {
        // difflib.SequenceMatcher(None, "qabxcd", "abycdf", autojunk=False).get_opcodes()
        let ops = opcodes(&chars("qabxcd"), &chars("abycdf"));
        let got: Vec<_> = ops
            .iter()
            .map(|o| (o.tag, o.i1, o.i2, o.j1, o.j2))
            .collect();
        assert_eq!(
            got,
            vec![
                (Tag::Delete, 0, 1, 0, 0),
                (Tag::Equal, 1, 3, 0, 2),
                (Tag::Replace, 3, 4, 2, 3),
                (Tag::Equal, 4, 6, 3, 5),
                (Tag::Insert, 6, 6, 5, 6),
            ]
        );
    }

    #[test]
    fn ratios_match_difflib() {
        // SequenceMatcher(None, "abcd", "bcde").ratio() == 0.75
        assert_eq!(ratio(&chars("abcd"), &chars("bcde")), 0.75);
        let m = Matcher::new(&chars("abcd"), &chars("bcde"));
        assert_eq!(m.quick_ratio(), 0.75);
        assert_eq!(m.real_quick_ratio(), 1.0);
        assert_eq!(ratio(&[], &[]), 1.0);
    }

    #[test]
    fn earliest_longest_match_wins_ties() {
        // Two equal-length candidates: the one earliest in `a` is taken.
        let a = chars("abXab");
        let b = chars("ab");
        let mut m = Matcher::new(&a, &b);
        assert_eq!(m.matching_blocks(), &[(0, 0, 2), (5, 2, 0)]);
    }
}
