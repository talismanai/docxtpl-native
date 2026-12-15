//! Checks on a template's Jinja, without rendering it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

use docxtpl_pycompat::dom::{Dom, NodeId, W};
use docxtplrs::package::Package;
use docxtplrs::template::{TplCore, make_env};
use regex::Regex;
use serde_json::Value;

use crate::document::window;
use crate::model::{self, Paragraph, Styles};
use crate::{Finding, Options, Severity};

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\{\{.*?\}\}|\{%.*?%\}|\{#.*?#\}").unwrap());
/// docxtpl's element tags: `{%p `, `{{tr `, `{#tc `... with an ASCII space.
static ELEMENT_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\{[{%#](p|tr|tc) ").unwrap());
static NUMBER_FILTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([A-Za-z_]\w*(?:\.[A-Za-z_]\w*|\[\s*\d+\s*\])*)\s*\|\s*(int|float)\b").unwrap());
static FOR_LOOP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\{%[-+]?\s*(?:(?:p|tr|tc)\s+)?for\s+([A-Za-z_]\w*)\s+in\s+([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)").unwrap());
static LOCALE_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:R\$\s*)?-?(?:\d{1,3}(?:\.\d{3})+(?:,\d+)?|\d+,\d+)\s*$").unwrap());

/// Whether a text is a number written with `.` for thousands or `,` for
/// decimals (`1.234,56`, `0,5`, `R$ 1.000`): `|float` and `|int` misread it.
fn locale_number(text: &str) -> bool { LOCALE_NUMBER.is_match(text) }

/// A part's paragraphs with their Jinja tags.
struct Part {
    name: String,
    dom: Dom,
    paragraphs: Vec<Paragraph>,
    /// `(paragraph, byte range in its text)` for each tag.
    tags: Vec<(usize, usize, usize)>,
}

pub(crate) fn check(package: &Package, docx: &[u8], context: Option<&Value>, options: &Options) -> Result<Vec<Finding>, String> {
    let styles = Styles::read(package, &options.heading_style_prefixes);
    let mut parts = Vec::new();
    for name in model::text_parts(package) {
        let Some(xml) = package.get_string(&name) else { continue };
        let Ok(dom) = Dom::parse(&xml) else { continue };
        let paragraphs = model::paragraphs(&dom, &styles);
        let tags = paragraphs.iter().enumerate()
            .flat_map(|(index, p)| TAG.find_iter(&p.text).map(move |m| (index, m.start(), m.end())).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        if !tags.is_empty() { parts.push(Part { name, dom, paragraphs, tags }); }
    }
    let mut out = Vec::new();
    for part in &parts {
        element_tags(part, &mut out);
        trims(part, &mut out);
        placement(part, &mut out);
    }
    if let Some(context) = context { number_filters(&parts, context, &mut out); }
    similar_names(&parts, docx, &mut out);
    let order: Vec<&str> = parts.iter().map(|part| part.name.as_str()).collect();
    out.sort_by_key(|f| (order.iter().position(|name| *name == f.part), f.paragraph));
    Ok(out)
}

fn finding(part: &Part, code: &'static str, severity: Severity, paragraph: usize, message: String, excerpt: String) -> Finding {
    Finding { code, severity, message, part: part.name.clone(), paragraph, excerpt, in_template: false }
}

fn tag_text<'a>(part: &'a Part, tag: &(usize, usize, usize)) -> &'a str { &part.paragraphs[tag.0].text[tag.1..tag.2] }

fn ancestor(dom: &Dom, node: NodeId, local: &str) -> Option<NodeId> {
    let mut current = dom.parent(node);
    while let Some(id) = current {
        if dom.is(id, W, local) { return Some(id); }
        current = dom.parent(id);
    }
    None
}

fn is_inside(dom: &Dom, node: NodeId, element: NodeId) -> bool {
    let mut current = Some(node);
    while let Some(id) = current {
        if id == element { return true; }
        current = dom.parent(id);
    }
    false
}

/// `{%p %}`, `{%tr %}` and `{%tc %}` replace their whole paragraph, row or
/// cell with the tag: anything else in it is lost, other tags included.
fn element_tags(part: &Part, out: &mut Vec<Finding>) {
    let mut seen: BTreeSet<(NodeId, &str)> = BTreeSet::new();
    for tag in &part.tags {
        let text = tag_text(part, tag);
        let Some(kind) = ELEMENT_TAG.captures(text).and_then(|c| c.get(1)).map(|m| m.as_str()) else { continue };
        let paragraph = &part.paragraphs[tag.0];
        let element = match kind {
            "p" => Some(paragraph.node),
            "tr" => ancestor(&part.dom, paragraph.node, "tr"),
            _ => ancestor(&part.dom, paragraph.node, "tc"),
        };
        let Some(element) = element else { continue };
        if !seen.insert((element, kind)) { continue; }
        let what = match kind { "p" => "paragraph", "tr" => "table row", _ => "table cell" };
        let members: Vec<usize> = part.paragraphs.iter().enumerate()
            .filter(|(_, p)| is_inside(&part.dom, p.node, element)).map(|(i, _)| i).collect();
        let element_tags: Vec<&(usize, usize, usize)> = part.tags.iter()
            .filter(|t| members.contains(&t.0) && ELEMENT_TAG.captures(tag_text(part, t)).is_some_and(|c| &c[1] == kind)).collect();
        if element_tags.len() > 1 {
            let shown: Vec<String> = element_tags.iter().map(|t| format!("`{}`", tag_text(part, t))).collect();
            out.push(finding(part, "element-tags-share-element", Severity::Error, tag.0,
                format!("{} tags in one {what} ({}): the engine replaces the {what} with one of them and drops the rest.", element_tags.len(), shown.join(", ")),
                window(&paragraph.text, tag.1, tag.2, 20)));
            continue;
        }
        let rest: String = members.iter().map(|&i| {
            let p = &part.paragraphs[i];
            if i == tag.0 { format!("{}{}", &p.text[..tag.1], &p.text[tag.2..]) } else { p.text.clone() }
        }).collect::<Vec<_>>().join(" ");
        let rest = rest.split_whitespace().collect::<Vec<_>>().join(" ");
        if rest.is_empty() { continue; }
        let tag_name = format!("{{%{kind} %}}");
        let shown: String = rest.chars().take(60).collect();
        out.push(finding(part, "element-tag-with-content", Severity::Warning, tag.0,
            format!("`{tag_name}` replaces its whole {what} with the tag, so the rest of the {what} is lost: “{shown}”. Put the tag in a {what} of its own."),
            window(&paragraph.text, tag.1, tag.2, 20)));
    }
}

/// `-%}` deletes everything from the tag to the next text run: the rest of
/// its own run, and, when the paragraph has no later run, the paragraph
/// break, joining the next paragraph into this one. That paragraph's own
/// formatting is then lost, and docxtpl for Python writes broken XML when
/// the formatting is a border or tab stops.
fn trims(part: &Part, out: &mut Vec<Finding>) {
    for tag in &part.tags {
        if !tag_text(part, tag).ends_with("-%}") { continue; }
        let paragraph = &part.paragraphs[tag.0];
        let Some(&(_, run_end)) = paragraph.texts.iter().find(|&&(start, end)| start < tag.2 && tag.2 <= end) else { continue };
        let rest = &paragraph.text[tag.2..run_end];
        // A tag before the next run stops the deletion.
        if rest.contains("{%") || rest.contains("{{") { continue; }
        let later_run = paragraph.texts.iter().any(|&(start, _)| start >= run_end && start > tag.2);
        let joined = if later_run { None } else {
            match part.paragraphs.iter().skip(tag.0 + 1).find(|p| !p.texts.is_empty()) {
                Some(next) if next.container == paragraph.container && next.in_text_box == paragraph.in_text_box => Some(next),
                _ => continue,
            }
        };
        let excerpt = window(&paragraph.text, tag.1, tag.2, 20);
        if !rest.trim().is_empty() {
            let shown: String = rest.trim().chars().take(60).collect();
            out.push(finding(part, "trim-deletes-text", Severity::Warning, tag.0,
                format!("`-%}}` deletes everything up to the next run of text, so “{shown}”, in the same run as the tag, is lost. End the tag with `%}}`, or retype the text so that it starts a run of its own."),
                excerpt.clone()));
        }
        let Some(next) = joined else { continue };
        if !(next.has_border || next.has_tabs) { continue; }
        let what = match (next.has_border, next.has_tabs) { (true, true) => "borders and tab stops", (true, false) => "a border", _ => "tab stops" };
        out.push(finding(part, "trim-joins-formatted-paragraph", Severity::Warning, tag.0,
            format!("`-%}}` at the end of this paragraph joins the next one into it, and the next paragraph has {what}, which are lost; docxtpl for Python writes broken XML there. End the tag with `%}}`, or move it."),
            excerpt));
    }
}

/// Jinja where it renders but is easy to miss, and where it does not render.
fn placement(part: &Part, out: &mut Vec<Finding>) {
    let first = part.tags[0];
    let excerpt = |tag: (usize, usize, usize)| window(&part.paragraphs[tag.0].text, tag.1, tag.2, 20);
    let (code, severity, message) = if model::is_header_or_footer(&part.name) {
        let what = if part.name.starts_with("word/header") { "header" } else { "footer" };
        ("jinja-in-header", Severity::Info, format!("Jinja in a {what}: it renders with the same data as the body, but a block cannot continue from the body into it."))
    } else if part.name == "word/footnotes.xml" {
        ("jinja-in-footnote", Severity::Info, "Jinja in a footnote: it renders, but variable lists built from the body, headers and footers leave out names used only here.".to_owned())
    } else if part.name == "word/endnotes.xml" {
        ("jinja-not-rendered", Severity::Warning, "Jinja in an endnote: endnotes are not rendered, so the tag appears as written.".to_owned())
    } else {
        let mut boxes = BTreeSet::new();
        for tag in &part.tags {
            let paragraph = &part.paragraphs[tag.0];
            if paragraph.in_text_box && boxes.insert(paragraph.container) {
                out.push(finding(part, "jinja-in-text-box", Severity::Info, tag.0,
                    "Jinja inside a text box: it renders like the body, but a block must open and close inside the same box, and text boxes are easy to miss when reviewing.".into(),
                    excerpt(*tag)));
            }
        }
        return;
    };
    out.push(finding(part, code, severity, first.0, message, excerpt(first)));
}

/// The values a dotted path reaches in the context, through the loops the
/// template declares (`{% for item in items %}` makes `item.x` read
/// `items[*].x`).
fn values_at<'a>(context: &'a Value, path: &str, loops: &HashMap<String, String>, depth: usize) -> Vec<&'a Value> {
    let mut segments = path.split('.');
    let root = segments.next().unwrap_or_default();
    let rest: Vec<&str> = segments.collect();
    let starts: Vec<&Value> = if let Some(value) = context.get(root) { vec![value] }
        else if let (Some(iterable), true) = (loops.get(root), depth < 4) {
            values_at(context, iterable, loops, depth + 1).into_iter().flat_map(|v| v.as_array().into_iter().flatten()).collect()
        } else { Vec::new() };
    starts.into_iter().flat_map(|start| {
        let mut current = vec![start];
        for segment in &rest {
            current = current.into_iter().filter_map(|v| v.get(*segment)).collect();
        }
        current
    }).collect()
}

fn number_filters(parts: &[Part], context: &Value, out: &mut Vec<Finding>) {
    let mut loops = HashMap::new();
    for part in parts {
        for tag in &part.tags {
            if let Some(c) = FOR_LOOP.captures(tag_text(part, tag)) { loops.insert(c[1].to_owned(), c[2].to_owned()); }
        }
    }
    let mut reported = BTreeSet::new();
    for part in parts {
        for tag in &part.tags {
            for c in NUMBER_FILTER.captures_iter(tag_text(part, tag)) {
                let path = c[1].replace(char::is_whitespace, "");
                if path.contains('[') || !reported.insert((path.clone(), c[2].to_owned())) { continue; }
                let Some(text) = values_at(context, &path, &loops, 0).into_iter().filter_map(Value::as_str).find(|s| locale_number(s)) else { continue };
                let filter = &c[2];
                out.push(finding(part, "number-filter-on-text", Severity::Warning, tag.0,
                    format!("`{path}|{filter}` converts text written with locale separators: “{text}” does not become the number it shows (`|float` reads “1.234,56” as 0.0 and “1.234” as 1.234). Pass a number, or print the text as it is."),
                    window(&part.paragraphs[tag.0].text, tag.1, tag.2, 10)));
            }
        }
    }
}

/// Damerau-Levenshtein distance (optimal string alignment) over characters.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() { row[0] = i; }
    for (j, cell) in d[0].iter_mut().enumerate() { *cell = j; }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] { d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1); }
        }
    }
    d[a.len()][b.len()]
}

/// Whether two names look like one name typed two ways. Names that differ
/// in digits only (`parte1`, `parte2`), by a plural or gender ending
/// (`autor`, `autores`, `autora`) or in a word of their own are distinct.
fn similar(a: &str, b: &str) -> bool {
    if a == b { return false; }
    let fold = |s: &str| s.to_lowercase().replace('_', "");
    if fold(a) == fold(b) { return true; }
    let digits = |s: &str| s.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
    if digits(a) == digits(b) { return false; }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if let Some(suffix) = long.strip_prefix(short)
        && (["s", "es", "a", "as", "o", "os"].contains(&suffix) || suffix.starts_with('_')) { return false; }
    let ends_differ = short.len() == long.len() && short[..short.len() - 1] == long[..long.len() - 1]
        && ["a", "o", "e"].contains(&&short[short.len() - 1..]) && ["a", "o", "e"].contains(&&long[long.len() - 1..]);
    if ends_differ { return false; }
    // A different word (`_valor` against `_saldo`) is a different name.
    let words = |s: &str| s.split('_').map(str::to_owned).collect::<Vec<_>>();
    let (wa, wb) = (words(a), words(b));
    if wa.len() == wb.len() {
        let differing: Vec<(&String, &String)> = wa.iter().zip(&wb).filter(|(x, y)| x != y).collect();
        if differing.len() == 1 && differing[0].0.chars().count().min(differing[0].1.chars().count()) < 4 { return false; }
    }
    let min = short.chars().count();
    let limit = if min >= 12 { 2 } else if min >= 5 { 1 } else { 0 };
    limit > 0 && distance(a, b) <= limit
}

fn similar_names(parts: &[Part], docx: &[u8], out: &mut Vec<Finding>) {
    let core = TplCore::new(docx.to_vec());
    let Ok(source) = core.analysis_source() else { return };
    let env = make_env(false, &core);
    let Ok(template) = env.template_from_str(&source) else { return };
    let names: BTreeSet<String> = template.undeclared_variables(true).into_iter().filter(|n| !n.starts_with("__")).collect();
    // How often each name is read, and where first.
    // Per name: how many reads, and the first one as (part, paragraph, start, end).
    type Uses = (usize, Option<(usize, usize, usize, usize)>);
    let mut uses: BTreeMap<&str, Uses> = BTreeMap::new();
    for name in &names {
        let pattern = Regex::new(&format!(r"(?:^|[^\w.]){}(?:[^\w]|$)", regex::escape(name))).unwrap();
        let entry = uses.entry(name.as_str()).or_default();
        for (p, part) in parts.iter().enumerate() {
            for tag in &part.tags {
                let count = pattern.find_iter(tag_text(part, tag)).count();
                if count > 0 && entry.1.is_none() { entry.1 = Some((p, tag.0, tag.1, tag.2)); }
                entry.0 += count;
            }
        }
    }
    let parent = |name: &str| name.rsplit_once('.').map_or("", |(p, _)| p).to_owned();
    let leaf = |name: &str| name.rsplit_once('.').map_or(name, |(_, l)| l).to_owned();
    let list: Vec<&String> = names.iter().collect();
    let mut reported = BTreeSet::new();
    for (i, a) in list.iter().enumerate() {
        for b in &list[i + 1..] {
            if parent(a) != parent(b) || !similar(&leaf(a), &leaf(b)) { continue; }
            let (count_a, count_b) = (uses[a.as_str()].0, uses[b.as_str()].0);
            let (rare, common, rare_count, common_count) = if count_a <= count_b { (a, b, count_a, count_b) } else { (b, a, count_b, count_a) };
            if !reported.insert(rare.to_string()) { continue; }
            let Some((p, paragraph, start, end)) = uses[rare.as_str()].1 else { continue };
            let part = &parts[p];
            let times = |n: usize| if n == 1 { "once".to_owned() } else { format!("{n} times") };
            out.push(finding(part, "similar-names", Severity::Warning, paragraph,
                format!("`{rare}` (read {}) and `{common}` (read {}) differ by a character or two. If one is a misspelling, it reads no data.", times(rare_count), times(common_count)),
                window(&part.paragraphs[paragraph].text, start, end, 10)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_numbers() {
        for text in ["1.234,56", "0,5", "R$ 1.000", "-12,0", "1.000.000"] { assert!(locale_number(text), "{text}"); }
        for text in ["1234.56", "12", "1,234.56", "abc", "1.5"] { assert!(!locale_number(text), "{text}"); }
    }

    #[test]
    fn similar_names_skip_plurals_genders_digits_and_other_words() {
        assert!(similar("nome_reclamante", "nome_reclamate"));
        assert!(similar("valor_causa", "valor_cuasa"));
        assert!(similar("NomeAutor", "nomeautor"));
        for (a, b) in [("parte1", "parte2"), ("autor", "autores"), ("autor", "autora"), ("reclamado", "reclamada"), ("valor_dano", "valor_data"), ("x", "y"), ("item", "itens")] {
            assert!(!similar(a, b), "{a} {b}");
        }
    }
}
