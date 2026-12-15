//! Checks on a document's text, as a reader sees it.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use docxtpl_pycompat::dom::Dom;
use docxtplrs::package::Package;
use regex::Regex;

use crate::model::{self, Paragraph, Styles};
use crate::{Finding, Options, Severity};

static JINJA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{|\}\}|\{%|%\}|\{#|#\}").unwrap());
static DOUBLE_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S([ \u{a0}]{2,})\S").unwrap());
static SPACE_BEFORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S( +)[,.;:!?](?:\s|$)").unwrap());
static DOUBLED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[,;:]\.(?:\s|$)|[,;][,;]|\.{2,}").unwrap());
/// `(a)` and `(...)`: parentheses that close themselves.
static SELF_CLOSED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(\w\)|\(\.\.\.\)|\(…\)").unwrap());
/// A list item marker, `a)`, `1)`, `iv)`, at the start or after a space.
static ITEM_MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[\s“\x22\]])(?:[a-zA-Z]|\d{1,2}|[ivxIVX]{1,4})\)").unwrap());
static CONJUNCTION_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r";\s*(?:e|ou|and|or)$").unwrap());

pub(crate) fn check(package: &Package, options: &Options) -> Vec<Finding> {
    let styles = Styles::read(package, &options.heading_style_prefixes);
    let mut out = Vec::new();
    for part in model::text_parts(package) {
        let Some(xml) = package.get_string(&part) else { continue };
        let Ok(dom) = Dom::parse(&xml) else { continue };
        let paragraphs = model::paragraphs(&dom, &styles);
        let mut found = Vec::new();
        Checker { part: &part, paragraphs: &paragraphs, options, out: &mut found }.run();
        found.sort_by_key(|f| f.paragraph);
        out.extend(found);
    }
    out
}

struct Checker<'a> {
    part: &'a str,
    paragraphs: &'a [Paragraph],
    options: &'a Options,
    out: &'a mut Vec<Finding>,
}

/// About `radius` characters on each side of `start..end`, on one line,
/// widened to whole words (a word longer than 15 more characters is cut).
pub(crate) fn window(text: &str, start: usize, end: usize, radius: usize) -> String {
    let mut from = text[..start].char_indices().rev().nth(radius.saturating_sub(1)).map_or(0, |(i, _)| i);
    let mut to = text[end..].char_indices().nth(radius).map_or(text.len(), |(i, _)| end + i);
    if let Some((i, c)) = text[..from].char_indices().rev().take(15).find(|(_, c)| c.is_whitespace()) { from = i + c.len_utf8(); }
    else if text[..from].chars().count() <= 15 { from = 0; }
    if let Some((i, _)) = text[to..].char_indices().take(15).find(|(_, c)| c.is_whitespace()) { to += i; }
    else if text[to..].chars().count() <= 15 { to = text.len(); }
    text[from..to].replace(['\t', '\n'], " ").trim().to_owned()
}

impl Checker<'_> {
    fn add(&mut self, code: &'static str, severity: Severity, index: usize, message: String, excerpt: String) {
        self.out.push(Finding { code, severity, message, part: self.part.to_owned(), paragraph: index, excerpt, in_template: false });
    }

    fn run(&mut self) {
        for (index, paragraph) in self.paragraphs.iter().enumerate() {
            if paragraph.is_blank() { continue; }
            self.text_checks(index, paragraph);
            self.font_change(index, paragraph);
        }
        self.structure();
        self.empty_runs();
        self.balance();
        self.lists();
    }

    fn text_checks(&mut self, index: usize, paragraph: &Paragraph) {
        let text = paragraph.text.as_str();
        if let Some(found) = JINJA.find(text) {
            self.add("leftover-jinja", Severity::Error, index, format!("Jinja left in the text (`{}`): a tag the engine did not read as a tag.", found.as_str()), window(text, found.start(), found.end(), 30));
        }
        if let Some(found) = DOUBLE_SPACE.captures(text).and_then(|c| c.get(1)) {
            self.add("double-space", Severity::Warning, index, format!("{} spaces in a row.", found.as_str().chars().count()), window(text, found.start(), found.end(), 25));
        }
        if let Some(found) = SPACE_BEFORE.captures(text).and_then(|c| c.get(1)) {
            let mark = text[found.end()..].chars().next().unwrap_or(' ');
            self.add("space-before-punctuation", Severity::Warning, index, format!("A space before `{mark}`."), window(text, found.start(), found.end() + 1, 25));
        }
        if let Some(found) = DOUBLED.find_iter(text).find(|m| m.as_str() != "..." && !(m.as_str().starts_with("..") && m.as_str().len() > 3)) {
            let mark = found.as_str().trim_end();
            self.add("doubled-punctuation", Severity::Warning, index, format!("Doubled punctuation: `{mark}`."), window(text, found.start(), found.end(), 25));
        }
        let trimmed = text.trim_end();
        if trimmed.ends_with(',') {
            self.add("trailing-comma", Severity::Warning, index, "The paragraph ends with a comma.".into(), window(text, trimmed.len() - 1, trimmed.len(), 40));
        }
    }

    fn font_change(&mut self, index: usize, paragraph: &Paragraph) {
        if paragraph.heading.is_some() { return; }
        type Pick = fn(&model::Span) -> Option<&String>;
        let picks: [(&str, Pick); 2] = [("font", |s| s.font.as_ref()), ("size", |s| s.size.as_ref())];
        for (what, pick) in picks {
            let mut letters: BTreeMap<&str, usize> = BTreeMap::new();
            let mut pieces = Vec::new();
            for span in paragraph.spans.iter().filter(|s| !s.raised) {
                let count = paragraph.text[span.start..span.end].chars().filter(|c| c.is_alphanumeric()).count();
                if count == 0 { continue; }
                let Some(value) = pick(span) else { continue };
                *letters.entry(value.as_str()).or_default() += count;
                pieces.push((span, value.as_str(), count));
            }
            if letters.len() < 2 { continue; }
            let main = letters.iter().max_by_key(|(_, count)| **count).map(|(value, _)| *value).unwrap_or_default();
            let Some(&(span, value, _)) = pieces.iter().find(|(_, value, count)| *value != main && letters[value] >= 3 && *count > 0) else { continue };
            let show = |v: &str| if what == "size" { v.parse::<f32>().map_or(v.to_owned(), |half| format!("{} pt", half / 2.0)) } else { v.to_owned() };
            self.add("font-change", Severity::Info, index,
                format!("Part of the paragraph is in another {what}: {} here, {} in the rest.", show(value), show(main)),
                window(&paragraph.text, span.start, span.end, 15));
            return;
        }
    }

    fn next_content(&self, index: usize) -> Option<(usize, &Paragraph)> {
        let container_box = self.paragraphs[index].in_text_box;
        self.paragraphs.iter().enumerate().skip(index + 1)
            .filter(|(_, p)| p.in_text_box == container_box)
            .find(|(_, p)| !p.is_blank())
    }

    fn structure(&mut self) {
        for (index, paragraph) in self.paragraphs.iter().enumerate() {
            if paragraph.is_blank() || paragraph.in_text_box { continue; }
            let next = self.next_content(index).map(|(_, p)| p);
            if let Some(level) = paragraph.heading {
                if next.is_none_or(|n| n.heading.is_some_and(|other| other <= level)) {
                    let text = paragraph.text.trim().to_owned();
                    self.add("empty-heading", Severity::Warning, index, "A heading with nothing under it: the next paragraph is a heading of the same level or above, or there is none.".into(), text);
                }
            } else if paragraph.text.trim_end().ends_with(':') && next.is_none_or(|n| n.heading.is_some()) {
                let text = paragraph.text.trim_end();
                self.add("colon-without-content", Severity::Warning, index, "The paragraph ends with `:` but nothing follows it before the next heading.".into(), window(text, text.len() - 1, text.len(), 50));
            }
        }
    }

    fn empty_runs(&mut self) {
        let minimum = self.options.empty_paragraphs.max(2);
        let mut index = 0;
        while index < self.paragraphs.len() {
            let group = self.paragraphs[index].run_group;
            let length = self.paragraphs[index..].iter().take_while(|p| p.run_group == group && p.is_blank()).count();
            if length >= minimum {
                let after = self.paragraphs[..index].iter().rev().take_while(|p| p.run_group == group).find(|p| !p.is_blank())
                    .map(|p| { let text = p.text.trim(); format!(" after “{}”", window(text, text.len(), text.len(), 40)) }).unwrap_or_default();
                self.add("empty-paragraphs", Severity::Warning, index, format!("{length} empty paragraphs in a row{after}."), String::new());
            }
            index += length.max(1);
        }
    }

    fn balance(&mut self) {
        for (code, open, close, what) in [("unbalanced-parenthesis", '(', ')', "parenthesis"), ("unbalanced-quote", '“', '”', "quotation mark")] {
            let mut stack: Vec<(usize, usize)> = Vec::new();
            let mut lonely: Vec<(usize, usize, char)> = Vec::new();
            for (index, paragraph) in self.paragraphs.iter().enumerate() {
                if paragraph.heading.is_some() {
                    lonely.extend(stack.drain(..).map(|(i, at)| (i, at, open)));
                }
                let text = &paragraph.text;
                let skip: Vec<(usize, usize)> = SELF_CLOSED.find_iter(text).map(|m| (m.start(), m.end())).collect();
                let markers: Vec<usize> = ITEM_MARKER.find_iter(text).map(|m| m.end() - 1).collect();
                for (at, ch) in text.char_indices() {
                    if skip.iter().any(|&(a, b)| a <= at && at < b) { continue; }
                    if ch == open { stack.push((index, at)); }
                    else if ch == close {
                        if open == '(' && markers.contains(&at) && stack.is_empty() { continue; }
                        if stack.pop().is_none() { lonely.push((index, at, close)); }
                    }
                }
            }
            lonely.extend(stack.drain(..).map(|(i, at)| (i, at, open)));
            lonely.sort();
            for (index, at, ch) in lonely {
                let text = &self.paragraphs[index].text;
                let message = if ch == open { format!("`{ch}` is never closed before the next heading.") } else { format!("`{ch}` closes a {what} that was not opened.") };
                self.add(code, Severity::Warning, index, message, window(text, at, at + ch.len_utf8(), 30));
            }
        }
    }

    fn lists(&mut self) {
        let mut index = 0;
        while index < self.paragraphs.len() {
            let group = self.paragraphs[index].run_group;
            let is_item = |p: &Paragraph| p.run_group == group && p.list.is_some() && p.heading.is_none() && !p.is_blank();
            let length = self.paragraphs[index..].iter().take_while(|p| is_item(p)).count();
            if length == 0 { index += 1; continue; }
            let items: Vec<usize> = (index..index + length).collect();
            self.list_levels(&items);
            index += length;
        }
    }

    fn list_levels(&mut self, items: &[usize]) {
        let level = |i: usize| self.paragraphs[i].list.as_ref().map_or(0, |(_, l)| *l);
        let ending = |i: usize| {
            let text = self.paragraphs[i].text.trim_end();
            if CONJUNCTION_END.is_match(text) { ';' } else { text.chars().last().unwrap_or(' ') }
        };
        let mut siblings: Vec<Vec<usize>> = Vec::new();
        let mut open: BTreeMap<u8, usize> = BTreeMap::new();
        for &i in items {
            let l = level(i);
            open.retain(|&other, _| other <= l);
            match open.get(&l) {
                Some(&list) => siblings[list].push(i),
                None => { open.insert(l, siblings.len()); siblings.push(vec![i]); }
            }
        }
        for list in siblings {
            let ends: Vec<char> = list.iter().map(|&i| ending(i)).collect();
            let introduces = |i: usize| {
                let next = items.iter().position(|&x| x == i).and_then(|p| items.get(p + 1));
                ending(i) == ':' && next.is_some_and(|&n| level(n) > level(i))
            };
            if !ends.contains(&';') { continue; }
            let last = list.len() - 1;
            for (k, &i) in list.iter().enumerate() {
                let text = self.paragraphs[i].text.trim_end().to_owned();
                if introduces(i) { continue; }
                if k < last && ends[k] != ';' {
                    self.add("list-punctuation", Severity::Warning, i, "The other items of this list end with `;`, this one does not.".into(), window(&text, text.len(), text.len(), 50));
                } else if k == last && ends[k] != '.' {
                    self.add("list-punctuation", Severity::Warning, i, "The last item of a list whose items end with `;` should end with `.`.".into(), window(&text, text.len(), text.len(), 50));
                }
            }
        }
    }
}
