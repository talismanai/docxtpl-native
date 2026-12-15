//! Text helpers with Python's string semantics.
//!
//! Offsets everywhere in this crate count Unicode scalar values, as Python
//! string indices do, and "whitespace" and "word character" follow
//! `str.isspace()` and the `\w` class, so that every split, collapse and
//! offset agrees with itself across modules.

pub fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

pub fn string(c: &[char]) -> String {
    c.iter().collect()
}

/// `str.isspace()` for one character.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// A `\w` character: letter, digit or underscore.
pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn is_blank(s: &str) -> bool {
    s.chars().all(is_space)
}

/// `str.split()` with no argument.
pub fn split_ws(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_space).filter(|w| !w.is_empty())
}

/// `" ".join(s.split())`.
pub fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for w in split_ws(s) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

/// Collapsed and lowercased: the alignment key of a paragraph.
pub fn norm(s: &str) -> String {
    collapse(s).to_lowercase()
}

pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

pub fn strip_set<'a>(s: &'a str, set: &str) -> &'a str {
    s.trim_matches(|c| set.contains(c))
}

/// The words of a text, as `re.findall(r"\w+", text)`.
pub fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| !is_word(c))
        .filter(|w| !w.is_empty())
        .collect()
}

pub fn has_word(s: &str) -> bool {
    s.chars().any(is_word)
}

/// Number of characters.
pub fn clen(s: &str) -> usize {
    s.chars().count()
}

/// Characters `[lo, hi)` of a text.
pub fn slice(s: &str, lo: usize, hi: usize) -> String {
    s.chars().skip(lo).take(hi.saturating_sub(lo)).collect()
}

/// `" ".join(text.split())`, cut at `n` characters with an ellipsis.
pub fn clip(text: &str, n: usize) -> String {
    let t = collapse(text);
    if clen(&t) <= n {
        t
    } else {
        let mut out: String = t.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// C's `%.<prec>g`.
pub fn fmt_g(x: f64, prec: usize) -> String {
    let prec = prec.max(1);
    if x == 0.0 {
        return "0".into();
    }
    if !x.is_finite() {
        return format!("{x}");
    }
    let sci = format!("{:.*e}", prec - 1, x);
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if exp < -4 || exp >= prec as i32 {
        let m = trim_zeros(mantissa);
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{m}e{sign}{:02}", exp.abs())
    } else {
        let decimals = (prec as i32 - 1 - exp).max(0) as usize;
        trim_zeros(&format!("{:.*}", decimals, x)).to_string()
    }
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// Python's `str.count(sub, 0, end)` over characters.
pub fn count_before(hay: &[char], needle: &[char], end: usize) -> usize {
    let end = end.min(hay.len());
    if needle.is_empty() {
        return end + 1;
    }
    let mut n = 0;
    let mut i = 0;
    while i + needle.len() <= end {
        if hay[i..i + needle.len()] == *needle {
            n += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_like_helpers() {
        assert_eq!(collapse("  a\u{a0} b\n"), "a b");
        assert_eq!(words("é, um_x 12"), vec!["é", "um_x", "12"]);
        assert_eq!(fmt_g(1.7637, 2), "1.8");
        assert_eq!(fmt_g(0.1, 2), "0.1");
        assert_eq!(fmt_g(12.3, 2), "12");
        assert_eq!(fmt_g(123.4, 2), "1.2e+02");
        assert_eq!(fmt_g(2.0, 3), "2");
        assert_eq!(fmt_g(1.25, 3), "1.25");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(
            count_before(&chars("a CREDOR b CREDOR"), &chars("CREDOR"), 11),
            1
        );
    }
}
