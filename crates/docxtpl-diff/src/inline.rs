//! Word-level diff inside a paragraph.
//!
//! A whole Jinja tag is one token. Split into `{`, `%`, `if`, the matcher
//! pairs the `%}` of one tag with the `%}` of another (templates repeat
//! `{% endif %}` dozens of times) and the marks come out across tags. Inside a
//! replaced stretch, tags of the same statement that look alike are the same
//! tag, edited, and get a second, finer diff.

use crate::jinja;
use crate::seqmatch::{self, Tag};
use crate::text::{collapse, is_space, is_word};
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Equal,
    Insert,
    Delete,
}

/// `(op, a0, a1, b0, b1)` in character offsets.
pub type Seg = (Op, usize, usize, usize, usize);

/// Word, whitespace run, or a single other character.
fn plain_tokens(c: &[char], lo: usize, hi: usize, out: &mut Vec<(usize, usize)>) {
    let mut i = lo;
    while i < hi {
        let start = i;
        if is_word(c[i]) {
            while i < hi && is_word(c[i]) {
                i += 1;
            }
        } else if is_space(c[i]) {
            while i < hi && is_space(c[i]) {
                i += 1;
            }
        } else {
            i += 1;
        }
        out.push((start, i));
    }
}

/// Token spans; their concatenation is always the whole text.
pub fn tokenize(c: &[char], atomic: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if !atomic {
        plain_tokens(c, 0, c.len(), &mut out);
        return out;
    }
    let mut pos = 0;
    for (s, e) in jinja::tag_spans(c) {
        plain_tokens(c, pos, s, &mut out);
        out.push((s, e));
        pos = e;
    }
    plain_tokens(c, pos, c.len(), &mut out);
    out
}

fn is_tag_tok(t: &[char]) -> bool {
    t.first() == Some(&'{') && jinja::tag_spans(t).first() == Some(&(0, t.len()))
}

/// Alignment key: whitespace runs are equal to each other, and a tag compares
/// by its normalized form.
fn key(t: &[char]) -> String {
    if !t.is_empty() && t.iter().all(|&c| is_space(c)) {
        return " ".into();
    }
    let s: String = t.iter().collect();
    if is_tag_tok(t) {
        jinja::normalize(&s)
    } else {
        s
    }
}

const PAIR_RATIO: f64 = 0.55;

/// Which tags of a replaced stretch are the same tag, edited: same statement
/// and similar enough, in order.
pub fn pair_tags(
    ta: &[String],
    tb: &[String],
    i1: usize,
    i2: usize,
    j1: usize,
    j2: usize,
) -> Vec<(usize, usize)> {
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut taken = std::collections::HashSet::new();
    for (i, tok_a) in ta.iter().enumerate().take(i2).skip(i1) {
        let ca: Vec<char> = tok_a.chars().collect();
        if !is_tag_tok(&ca) {
            continue;
        }
        let st = jinja::statement(tok_a);
        let mut best = None;
        let mut score = PAIR_RATIO;
        for (j, tok_b) in tb.iter().enumerate().take(j2).skip(j1) {
            if taken.contains(&j) {
                continue;
            }
            let cb: Vec<char> = tok_b.chars().collect();
            if !is_tag_tok(&cb) || jinja::statement(tok_b) != st {
                continue;
            }
            let r = seqmatch::ratio(&ca, &cb);
            if r > score {
                best = Some(j);
                score = r;
            }
        }
        if let Some(j) = best
            && pairs.last().is_none_or(|&(_, last)| j > last)
        {
            pairs.push((i, j));
            taken.insert(j);
        }
    }
    pairs
}

type Memo = HashMap<(Vec<char>, Vec<char>, bool), std::rc::Rc<Vec<Seg>>>;

thread_local! {
    static MEMO: RefCell<Memo> = RefCell::new(HashMap::new());
}

/// Forget memoized diffs.
pub fn forget() {
    MEMO.with(|m| m.borrow_mut().clear());
}

/// The diff in character offsets, consecutive empty segments removed.
pub fn diff_offsets(a: &[char], b: &[char], atomic: bool) -> std::rc::Rc<Vec<Seg>> {
    let k = (a.to_vec(), b.to_vec(), atomic);
    if let Some(hit) = MEMO.with(|m| m.borrow().get(&k).cloned()) {
        return hit;
    }
    let out = std::rc::Rc::new(compute(a, b, atomic));
    MEMO.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 8192 {
            m.clear();
        }
        m.insert(k, out.clone());
    });
    out
}

fn compute(a: &[char], b: &[char], atomic: bool) -> Vec<Seg> {
    let ta = tokenize(a, atomic);
    let tb = tokenize(b, atomic);
    let mut off_a = vec![0];
    off_a.extend(ta.iter().map(|t| t.1));
    let mut off_b = vec![0];
    off_b.extend(tb.iter().map(|t| t.1));
    let sa: Vec<String> = ta.iter().map(|&(s, e)| a[s..e].iter().collect()).collect();
    let sb: Vec<String> = tb.iter().map(|&(s, e)| b[s..e].iter().collect()).collect();
    let ka: Vec<String> = ta.iter().map(|&(s, e)| key(&a[s..e])).collect();
    let kb: Vec<String> = tb.iter().map(|&(s, e)| key(&b[s..e])).collect();

    let refined = |x0: usize, x1: usize, y0: usize, y1: usize, out: &mut Vec<Seg>| {
        for &(op, p0, p1, q0, q1) in diff_offsets(&a[x0..x1], &b[y0..y1], false).iter() {
            out.push((op, x0 + p0, x0 + p1, y0 + q0, y0 + q1));
        }
    };

    let mut out: Vec<Seg> = Vec::new();
    for o in seqmatch::opcodes(&ka, &kb) {
        let (a0, a1, b0, b1) = (off_a[o.i1], off_a[o.i2], off_b[o.j1], off_b[o.j2]);
        match o.tag {
            Tag::Equal => {
                let (xa, xb) = (&a[a0..a1], &b[b0..b1]);
                if atomic
                    && xa != xb
                    && (jinja::has_tag(&xa.iter().collect::<String>())
                        || jinja::has_tag(&xb.iter().collect::<String>()))
                {
                    refined(a0, a1, b0, b1, &mut out);
                } else {
                    out.push((Op::Equal, a0, a1, b0, b1));
                }
            }
            Tag::Delete => out.push((Op::Delete, a0, a1, b0, b0)),
            Tag::Insert => out.push((Op::Insert, a0, a0, b0, b1)),
            Tag::Replace => {
                let pairs = if atomic {
                    pair_tags(&sa, &sb, o.i1, o.i2, o.j1, o.j2)
                } else {
                    Vec::new()
                };
                let (mut ai, mut bj) = (o.i1, o.j1);
                for (i, j) in pairs {
                    out.push((Op::Delete, off_a[ai], off_a[i], off_b[bj], off_b[bj]));
                    out.push((Op::Insert, off_a[i], off_a[i], off_b[bj], off_b[j]));
                    refined(off_a[i], off_a[i + 1], off_b[j], off_b[j + 1], &mut out);
                    ai = i + 1;
                    bj = j + 1;
                }
                out.push((Op::Delete, off_a[ai], a1, off_b[bj], off_b[bj]));
                out.push((Op::Insert, a1, a1, off_b[bj], b1));
            }
        }
    }
    out.retain(|s| s.1 != s.2 || s.3 != s.4);
    out
}

/// `[(op, text)]` with consecutive ops merged.
pub fn diff(a: &[char], b: &[char]) -> Vec<(Op, String)> {
    let mut out: Vec<(Op, String)> = Vec::new();
    for &(op, a0, a1, b0, b1) in diff_offsets(a, b, true).iter() {
        let text: String = if op == Op::Delete {
            a[a0..a1].iter().collect()
        } else {
            b[b0..b1].iter().collect()
        };
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.0 == op => last.1.push_str(&text),
            _ => out.push((op, text)),
        }
    }
    out
}

/// One line for text summaries: `kept … [-old-] [+new+] … kept`.
pub fn summarize(a: &str, b: &str, width: usize) -> String {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let mut parts = Vec::new();
    for (op, text) in diff(&ca, &cb) {
        let text = collapse(&text);
        if text.is_empty() {
            continue;
        }
        match op {
            Op::Equal => {
                let t: Vec<char> = text.chars().collect();
                if t.len() > 24 {
                    let head: String = t[..10].iter().collect();
                    let tail: String = t[t.len() - 10..].iter().collect();
                    parts.push(format!("{head} … {tail}"));
                } else {
                    parts.push(text);
                }
            }
            Op::Delete => parts.push(format!("[-{text}-]")),
            Op::Insert => parts.push(format!("[+{text}+]")),
        }
    }
    let line = parts.join(" ");
    let n = line.chars().count();
    if n <= width {
        line
    } else {
        let mut cut: String = line.chars().take(width.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::chars;

    #[test]
    fn tags_are_atomic_and_edited_tags_refine() {
        let a = chars("{% if x %}A{% else %}B{% endif %}");
        let b = chars("{% if x %}A{% endif %}");
        let d = diff(&a, &b);
        assert_eq!(
            d,
            vec![
                (Op::Equal, "{% if x %}A".into()),
                (Op::Delete, "{% else %}B".into()),
                (Op::Equal, "{% endif %}".into())
            ]
        );
        let a = chars("{% if a and b %}");
        let b = chars("{% if a and c %}");
        let d = diff(&a, &b);
        assert!(d.contains(&(Op::Delete, "b".into())) && d.contains(&(Op::Insert, "c".into())));
        assert_eq!(
            summarize("caduca em 30 dias", "caduca em 90 dias", 90),
            "caduca em [-30-] [+90+] dias"
        );
    }
}
