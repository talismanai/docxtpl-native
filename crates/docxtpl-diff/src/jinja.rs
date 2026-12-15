//! Jinja inside the document: the only place that knows the tag syntax.
//!
//! The word diff needs a tag to be one token, the HTML view paints tags apart
//! from the diff colours, the classifier names a logic change by what it
//! changed, and the inventory lists the variables a template asks for. They
//! all read the grammar from here.

use crate::text::{is_space, is_word};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// `{% ... %}`
    Logic,
    /// `{{ ... }}`
    Output,
    /// `{# ... #}`
    Note,
}

impl Kind {
    pub fn code(self) -> &'static str {
        match self {
            Kind::Logic => "logic",
            Kind::Output => "output",
            Kind::Note => "note",
        }
    }
}

/// Block statements and the statement that closes each.
pub const BLOCKS: &[(&str, &str)] = &[
    ("if", "endif"),
    ("for", "endfor"),
    ("macro", "endmacro"),
    ("block", "endblock"),
    ("filter", "endfilter"),
    ("with", "endwith"),
    ("raw", "endraw"),
    ("call", "endcall"),
    ("trans", "endtrans"),
];
const MIDDLE: &[&str] = &["else", "elif"];

/// Names that belong to the language, not to the data a template receives.
const KEYWORDS: &[&str] = &[
    "if",
    "elif",
    "else",
    "endif",
    "for",
    "endfor",
    "in",
    "not",
    "and",
    "or",
    "is",
    "set",
    "macro",
    "endmacro",
    "call",
    "endcall",
    "filter",
    "endfilter",
    "block",
    "endblock",
    "with",
    "endwith",
    "raw",
    "endraw",
    "include",
    "import",
    "from",
    "as",
    "extends",
    "true",
    "false",
    "none",
    "True",
    "False",
    "None",
    "do",
    "trans",
    "endtrans",
    "recursive",
    "without",
    "context",
    "ignore",
    "missing",
    "scoped",
    "pass",
];

fn closer_of(open: &str) -> Option<&'static str> {
    BLOCKS.iter().find(|(o, _)| *o == open).map(|(_, c)| *c)
}

fn opener_of(close: &str) -> Option<&'static str> {
    BLOCKS.iter().find(|(_, c)| *c == close).map(|(o, _)| *o)
}

/// Tag spans in character offsets: `{% .. %}`, `{{ .. }}`, `{# .. #}`; the
/// first closing delimiter ends a tag.
pub fn tag_spans(c: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < c.len() {
        if c[i] == '{' {
            let close = match c[i + 1] {
                '%' => Some('%'),
                '{' => Some('}'),
                '#' => Some('#'),
                _ => None,
            };
            if let Some(first) = close {
                let mut j = i + 2;
                let mut end = None;
                while j + 1 < c.len() {
                    if c[j] == first && c[j + 1] == '}' {
                        end = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                if let Some(e) = end {
                    out.push((i, e));
                    i = e;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

pub fn kind_of(tag: &str) -> Kind {
    if tag.starts_with("{%") {
        Kind::Logic
    } else if tag.starts_with("{{") {
        Kind::Output
    } else {
        Kind::Note
    }
}

/// Tags of a text with their kinds, in character offsets.
pub fn spans(c: &[char]) -> Vec<(usize, usize, Kind)> {
    tag_spans(c)
        .into_iter()
        .map(|(s, e)| {
            let kind = match c[s + 1] {
                '%' => Kind::Logic,
                '{' => Kind::Output,
                _ => Kind::Note,
            };
            (s, e, kind)
        })
        .collect()
}

pub fn tags(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    tag_spans(&c)
        .into_iter()
        .map(|(s, e)| c[s..e].iter().collect())
        .collect()
}

pub fn has_tag(text: &str) -> bool {
    !text.is_empty() && !tag_spans(&text.chars().collect::<Vec<_>>()).is_empty()
}

pub fn is_tag(tok: &str) -> bool {
    if !tok.starts_with('{') {
        return false;
    }
    let c: Vec<char> = tok.chars().collect();
    tag_spans(&c).first() == Some(&(0, c.len()))
}

/// The text without its tags: the prose that is left.
pub fn strip(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut pos = 0;
    for (s, e) in tag_spans(&c) {
        out.extend(&c[pos..s]);
        pos = e;
    }
    out.extend(&c[pos..]);
    out
}

fn is_ws_jinja(c: char) -> bool {
    is_space(c) || c == '\u{a0}' || c == '\u{200b}'
}

/// Runs of whitespace (no-break and zero-width spaces included) as one space.
fn squeeze(s: &[char]) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for &ch in s {
        if is_ws_jinja(ch) {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn body(tag: &str) -> Vec<char> {
    let c: Vec<char> = tag.chars().collect();
    if c.len() < 4 {
        return Vec::new();
    }
    let mut b = &c[2..c.len() - 2];
    while b.first() == Some(&'-') {
        b = &b[1..];
    }
    while b.last() == Some(&'-') {
        b = &b[..b.len() - 1];
    }
    b.to_vec()
}

/// The inside of a tag: no delimiters, no trim markers, plain spaces.
pub fn inner(tag: &str) -> String {
    squeeze(&body(tag)).trim_matches(is_space).to_string()
}

/// String literal spans (`'..'` or `".."`) in a character slice.
fn string_spans(c: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if (c[i] == '\'' || c[i] == '"')
            && let Some(k) = c[i + 1..].iter().position(|&x| x == c[i])
        {
            let e = i + 1 + k + 1;
            out.push((i, e));
            i = e;
            continue;
        }
        i += 1;
    }
    out
}

/// The comparable tag: same delimiters, collapsed spaces outside string
/// literals. Inside a literal a no-break space changes what the template
/// compares at render time, so it stays.
pub fn normalize(tag: &str) -> String {
    let b = body(tag);
    let mut joined = String::new();
    let mut pos = 0;
    for (s, e) in string_spans(&b) {
        joined.push_str(&squeeze(&b[pos..s]));
        joined.extend(&b[s..e]);
        pos = e;
    }
    joined.push_str(&squeeze(&b[pos..]));
    let c: Vec<char> = tag.chars().collect();
    let head: String = c.iter().take(2).collect();
    let tail: String = c[c.len().saturating_sub(2)..].iter().collect();
    format!("{head} {} {tail}", joined.trim_matches(is_space))
}

/// The word that commands the tag (`if`, `endif`, `set`...), or the kind
/// code for `{{ }}` and `{# #}`.
pub fn statement(tag: &str) -> String {
    let kind = kind_of(tag);
    if kind != Kind::Logic {
        return kind.code().into();
    }
    let b = inner(tag);
    b.split(' ').next().unwrap_or("").to_lowercase()
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn without_strings(c: &[char]) -> Vec<char> {
    let spans = string_spans(c);
    // Each literal becomes a single space, as `_STRING.sub(" ", ...)`.
    let mut res = Vec::with_capacity(c.len());
    let mut pos = 0;
    for (s, e) in spans {
        res.extend_from_slice(&c[pos..s]);
        res.push(' ');
        pos = e;
    }
    res.extend_from_slice(&c[pos..]);
    res
}

/// (variables, filters) a tag names; string literals are left out first.
pub fn names(tag: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut vars = BTreeSet::new();
    let mut filters = BTreeSet::new();
    if kind_of(tag) == Kind::Note {
        return (vars, filters);
    }
    let inner: Vec<char> = inner(tag).chars().collect();
    let c = without_strings(&inner);
    let mut i = 0;
    while i < c.len() {
        // Optional `|\s*` before the name: then it is a filter.
        let mut q = i;
        let mut piped = false;
        if c[q] == '|' {
            q += 1;
            while q < c.len() && is_space(c[q]) {
                q += 1;
            }
            piped = true;
        }
        let boundary = |p: usize| -> bool {
            let before = p > 0 && is_word(c[p - 1]);
            let after = p < c.len() && is_word(c[p]);
            before != after
        };
        let try_at = |p: usize| -> Option<usize> {
            if p < c.len() && is_ident_start(c[p]) && boundary(p) {
                let mut e = p + 1;
                while e < c.len() && (c[e].is_ascii_alphanumeric() || c[e] == '_') {
                    e += 1;
                }
                Some(e)
            } else {
                None
            }
        };
        if piped && let Some(e) = try_at(q) {
            filters.insert(c[q..e].iter().collect());
            i = e;
            continue;
        }
        if let Some(e) = try_at(i) {
            let name: String = c[i..e].iter().collect();
            if !KEYWORDS.contains(&name.as_str()) {
                vars.insert(name);
            }
            i = e;
            continue;
        }
        i += 1;
    }
    (vars, filters)
}

/// `[A-Za-z_]\w*` matches anywhere in a text.
fn idents(c: &[char]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if is_ident_start(c[i]) {
            let mut e = i + 1;
            while e < c.len() && is_word(c[e]) {
                e += 1;
            }
            out.push(c[i..e].iter().collect());
            i = e;
        } else {
            i += 1;
        }
    }
    out
}

fn ident_at(c: &[char], p: usize) -> Option<usize> {
    if p < c.len() && is_ident_start(c[p]) {
        let mut e = p + 1;
        while e < c.len() && is_word(c[e]) {
            e += 1;
        }
        Some(e)
    } else {
        None
    }
}

fn skip_ws(c: &[char], mut p: usize) -> usize {
    while p < c.len() && is_space(c[p]) {
        p += 1;
    }
    p
}

/// After `keyword` and at least one space: the position, or None.
fn after_keyword(c: &[char], keyword: &str) -> Option<usize> {
    let k: Vec<char> = keyword.chars().collect();
    if c.len() < k.len() || c[..k.len()] != k[..] {
        return None;
    }
    let p = skip_ws(c, k.len());
    (p > k.len()).then_some(p)
}

/// Names the tag itself creates: `set`, `with`, loop variables, macros and
/// their parameters. They are not data the template receives.
pub fn defines(tag: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if kind_of(tag) != Kind::Logic {
        return out;
    }
    let c: Vec<char> = inner(tag).chars().collect();
    // set a, b =   /   with a =
    let mut assigned = false;
    if let Some(p) = after_keyword(&c, "set")
        && let Some(mut e) = ident_at(&c, p)
    {
        let mut list = vec![c[p..e].iter().collect::<String>()];
        loop {
            let q = skip_ws(&c, e);
            if q < c.len() && c[q] == ',' {
                let r = skip_ws(&c, q + 1);
                if let Some(f) = ident_at(&c, r) {
                    list.push(c[r..f].iter().collect());
                    e = f;
                    continue;
                }
            }
            break;
        }
        let q = skip_ws(&c, e);
        if q < c.len() && c[q] == '=' {
            out.extend(list);
            assigned = true;
        }
    }
    if !assigned
        && let Some(p) = after_keyword(&c, "with")
        && let Some(e) = ident_at(&c, p)
    {
        let q = skip_ws(&c, e);
        if q < c.len() && c[q] == '=' {
            out.insert(c[p..e].iter().collect());
        }
    }
    if let Some(p) = after_keyword(&c, "for") {
        // `(.+?)\s+in\s`: the shortest non-empty target before " in ".
        let mut k = p + 1;
        while k < c.len() {
            if is_space(c[k]) {
                let mut q = k;
                while q < c.len() && is_space(c[q]) {
                    q += 1;
                }
                if q + 2 < c.len() && c[q] == 'i' && c[q + 1] == 'n' && is_space(c[q + 2]) {
                    out.extend(idents(&c[p..k]));
                    break;
                }
            }
            k += 1;
        }
    }
    if let Some(p) = after_keyword(&c, "macro")
        && let Some(e) = ident_at(&c, p)
    {
        let q = skip_ws(&c, e);
        // `\((.*)\)\s*$`: from the first `(` to the last `)` before trailing space.
        let mut end = c.len();
        while end > 0 && is_space(c[end - 1]) {
            end -= 1;
        }
        if q < c.len() && c[q] == '(' && end > q + 1 && c[end - 1] == ')' {
            out.insert(c[p..e].iter().collect());
            let args = without_strings(&c[q + 1..end - 1]);
            let args: String = args.iter().collect();
            for arg in args.split(',') {
                let name = arg.split('=').next().unwrap_or("").trim_matches(is_space);
                let nc: Vec<char> = name.chars().collect();
                if ident_at(&nc, 0) == Some(nc.len()) && !nc.is_empty() {
                    out.insert(name.to_string());
                }
            }
        }
    }
    out.retain(|n| !KEYWORDS.contains(&n.as_str()));
    out
}

/// The normalized tags of a text, in order: what is compared between versions.
pub fn logic_of(text: &str) -> Vec<String> {
    tags(text).iter().map(|t| normalize(t)).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    pub kind: &'static str,
    pub tag: String,
    #[serde(rename = "where")]
    pub location: String,
    pub detail: String,
    /// False when the earlier version already had the same problem.
    pub new: bool,
}

/// Tag integrity along the document, in reading order: a block opens in one
/// paragraph and closes in another, so the count only closes over all of it.
pub fn scan(segments: &[(String, String)]) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut stack: Vec<(String, String, String)> = Vec::new();
    let problem = |kind: &'static str, tag: &str, location: &str, detail: String| Problem {
        kind,
        tag: tag.to_string(),
        location: location.to_string(),
        detail,
        new: true,
    };
    for (location, text) in segments {
        let c: Vec<char> = text.chars().collect();
        let spans = tag_spans(&c);
        for &(s, e) in &spans {
            let tag: String = c[s..e].iter().collect();
            let st = statement(&tag);
            let shown = tag.trim_matches(is_space).to_string();
            if closer_of(&st).is_some() {
                stack.push((st, tag.clone(), location.clone()));
            } else if let Some(want) = opener_of(&st) {
                match stack.last() {
                    None => out.push(problem(
                        "unexpected_close",
                        &tag,
                        location,
                        format!("{shown} without an open {want}"),
                    )),
                    Some((open, _, _)) if open != want => {
                        let (_, open_tag, _) = stack.pop().unwrap_or_default();
                        out.push(problem(
                            "crossed_block",
                            &tag,
                            location,
                            format!("{shown} closes before {}", open_tag.trim_matches(is_space)),
                        ));
                    }
                    Some(_) => {
                        stack.pop();
                    }
                }
            } else if MIDDLE.contains(&st.as_str()) && stack.is_empty() {
                out.push(problem(
                    "unexpected_close",
                    &tag,
                    location,
                    format!("{shown} outside a block"),
                ));
            }
            if tag.contains('\u{a0}') {
                out.push(problem(
                    "invisible_space",
                    &tag,
                    location,
                    "no-break space inside the tag".to_string(),
                ));
            }
        }
        // Openers left after removing complete tags never close.
        let mut masked = c.clone();
        for &(s, e) in &spans {
            for x in &mut masked[s..e] {
                *x = ' ';
            }
        }
        let mut i = 0;
        while i + 1 < masked.len() {
            if masked[i] == '{' && matches!(masked[i + 1], '%' | '{' | '#') {
                let piece: String = c[i..(i + 40).min(c.len())].iter().collect();
                let head: String = piece.trim_matches(is_space).chars().take(32).collect();
                out.push(problem(
                    "unclosed_delimiter",
                    &piece,
                    location,
                    format!("{head}… never closes"),
                ));
                i += 2;
            } else {
                i += 1;
            }
        }
    }
    for (st, tag, location) in stack {
        let want = closer_of(&st).unwrap_or("end");
        out.push(problem(
            "unclosed_block",
            &tag,
            &location,
            format!("{} without {want}", tag.trim_matches(is_space)),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_names() {
        assert_eq!(
            tags("a {% if x %}b{{ y|upper }}{# n #}"),
            vec!["{% if x %}", "{{ y|upper }}", "{# n #}"]
        );
        let (v, f) = names("{{ y | upper }}");
        assert_eq!(v.into_iter().collect::<Vec<_>>(), vec!["y"]);
        assert_eq!(f.into_iter().collect::<Vec<_>>(), vec!["upper"]);
        let (v, _) = names("{% if 'Fica' in dependency_x and not z %}");
        assert_eq!(v.into_iter().collect::<Vec<_>>(), vec!["dependency_x", "z"]);
        assert_eq!(statement("{%- if x -%}"), "if");
        assert_eq!(
            normalize("{%  if\u{a0}x == 'a\u{a0}b' %}"),
            "{% if x == 'a\u{a0}b' %}"
        );
        assert_eq!(
            defines("{% set a, b = 1, 2 %}")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(
            defines("{% for k, v in items %}")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["k", "v"]
        );
        assert_eq!(
            defines("{% macro m(images, resize_w=1) %}")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["images", "m", "resize_w"]
        );
        assert!(is_tag("{{ x }}") && !is_tag("{{ x }} y"));
        assert_eq!(strip("a{{ x }}b"), "ab");
    }

    #[test]
    fn integrity() {
        let segs = vec![
            ("p1".to_string(), "{% if a %}x{% for i in l %}".to_string()),
            ("p2".to_string(), "{% endif %} {{ open".to_string()),
        ];
        let kinds: Vec<_> = scan(&segs).into_iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            vec!["crossed_block", "unclosed_delimiter", "unclosed_block"]
        );
    }
}
