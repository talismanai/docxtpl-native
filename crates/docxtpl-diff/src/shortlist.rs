//! Which pairs deserve the expensive comparison.
//!
//! Alignment, sentence moves and comment matching all decide, between what
//! left and what arrived, which texts are "the same, edited". The measure is
//! a character ratio, quadratic in length. Between neighbouring versions only
//! a few texts are left on each side and everything is compared. Between
//! distant versions hundreds are left; above a cost budget (product of the
//! summed lengths) each text of the smaller side is only compared with the
//! few on the other side that share the most rarity-weighted words with it.
//! Ties resolve by index, so the result is deterministic.

use std::collections::{BTreeSet, HashMap};

const EXHAUSTIVE: usize = 6_000_000;
const KEEP: usize = 8;
const NEAR: f64 = 0.5;
const SHORT: usize = 64;

fn tokens(text: &str) -> Vec<String> {
    let mut toks: BTreeSet<String> = crate::text::words(text)
        .into_iter()
        .map(str::to_string)
        .collect();
    let c: Vec<char> = text.chars().collect();
    if c.len() <= SHORT && c.len() >= 3 {
        for w in c.windows(3) {
            let mut t = String::from('\0');
            t.extend(w);
            toks.insert(t);
        }
    }
    toks.into_iter().collect()
}

/// The `(i, j)` pairs of `xs × ys` worth comparing, in `(i, j)` order.
pub fn pairs(xs: &[String], ys: &[String], min_share: f64) -> Vec<(usize, usize)> {
    let len = |v: &[String]| v.iter().map(|s| s.chars().count()).sum::<usize>();
    let cost = len(xs).saturating_mul(len(ys));
    if cost <= EXHAUSTIVE || xs.len() * ys.len() <= 1 {
        return (0..xs.len())
            .flat_map(|i| (0..ys.len()).map(move |j| (i, j)))
            .collect();
    }
    let swap = xs.len() > ys.len();
    let (small, large) = if swap { (ys, xs) } else { (xs, ys) };
    let large_tokens: Vec<Vec<String>> = large.iter().map(|t| tokens(t)).collect();
    let mut index: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, toks) in large_tokens.iter().enumerate() {
        for t in toks {
            index.entry(t.as_str()).or_default().push(j);
        }
    }
    let n = large.len() as f64;
    let rare = (1.0 + n).ln();
    let common = 8usize.max(large.len() / 2);
    let weight = |tok: &str| -> f64 {
        match index.get(tok) {
            None => rare,
            Some(hits) if hits.len() > common => 0.0,
            Some(hits) => (1.0 + n / hits.len() as f64).ln(),
        }
    };
    let large_weight: Vec<f64> = large_tokens
        .iter()
        .map(|toks| toks.iter().map(|t| weight(t)).sum())
        .collect();
    let mut out = Vec::new();
    for (i, text) in small.iter().enumerate() {
        let mut score: HashMap<usize, f64> = HashMap::new();
        let mut total = 0.0;
        for tok in tokens(text) {
            let w = weight(&tok);
            if w == 0.0 {
                continue;
            }
            total += w;
            if let Some(hits) = index.get(tok.as_str()) {
                for &j in hits {
                    *score.entry(j).or_insert(0.0) += w;
                }
            }
        }
        let mut ranked: Vec<(usize, f64)> = score.into_iter().collect();
        ranked.sort_by(|x, y| {
            y.1.partial_cmp(&x.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(x.0.cmp(&y.0))
        });
        ranked.truncate(KEEP);
        let Some(&(_, top)) = ranked.first() else {
            continue;
        };
        for &(j, s) in &ranked {
            let lightest = total.min(large_weight[j]);
            if s >= NEAR * top && lightest != 0.0 && s / lightest >= min_share {
                out.push(if swap { (j, i) } else { (i, j) });
            }
        }
    }
    out.sort();
    out
}
