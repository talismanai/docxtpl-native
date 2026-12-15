//! The paragraphs of a package as the checks read them: text, style,
//! heading level, list membership, fonts and where each one sits.

use std::collections::HashMap;

use docxtpl_pycompat::dom::{Dom, NodeId, W};
use docxtplrs::package::Package;

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

/// The Word parts whose paragraphs are read, in reading order.
pub(crate) fn text_parts(package: &Package) -> Vec<String> {
    let mut names: Vec<String> = package.names()
        .filter(|name| is_header_or_footer(name) || *name == "word/footnotes.xml" || *name == "word/endnotes.xml")
        .map(str::to_owned).collect();
    names.sort_by_key(|name| (part_rank(name), name.clone()));
    if package.contains(DOCUMENT) { names.insert(0, DOCUMENT.into()); }
    names
}

pub(crate) const DOCUMENT: &str = "word/document.xml";

pub(crate) fn is_header_or_footer(name: &str) -> bool {
    (name.starts_with("word/header") || name.starts_with("word/footer")) && name.ends_with(".xml") && !name[5..].contains('/')
}

fn part_rank(name: &str) -> u8 {
    if name.starts_with("word/header") { 0 } else if name.starts_with("word/footer") { 1 } else if name.ends_with("footnotes.xml") { 2 } else { 3 }
}

/// A stretch of a paragraph's text and the font it is set in.
#[derive(Debug, Clone)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
    pub font: Option<String>,
    /// Half-points, as `w:sz` writes it.
    pub size: Option<String>,
    /// Superscript or subscript, whose size is not the paragraph's.
    pub raised: bool,
}

/// One `w:p`, without the text of paragraphs nested in it (text boxes).
#[derive(Debug, Clone)]
pub(crate) struct Paragraph {
    pub node: NodeId,
    /// The element that holds it: the body, a table cell, a text box, a note.
    pub container: NodeId,
    /// Paragraphs of the same container with no table or other block between.
    pub run_group: usize,
    pub text: String,
    /// Each `w:t` of the paragraph: its byte range in `text`.
    pub texts: Vec<(usize, usize)>,
    pub spans: Vec<Span>,
    /// 1 for the top level, from the style's or the paragraph's outline level.
    pub heading: Option<u8>,
    /// `(numId, ilvl)` when the paragraph is a list item.
    pub list: Option<(String, u8)>,
    /// A picture, chart, object, page or section break: content without text.
    pub has_object: bool,
    pub has_border: bool,
    pub has_tabs: bool,
    pub in_text_box: bool,
}

impl Paragraph {
    pub fn is_blank(&self) -> bool { !self.has_object && self.text.trim().is_empty() }
}

#[derive(Debug, Clone, Default)]
struct Style {
    name: String,
    based_on: Option<String>,
    outline: Option<u8>,
    num: Option<(String, u8)>,
    font: Option<String>,
    size: Option<String>,
    border: bool,
    tabs: bool,
}

/// Styles, the document's default run font and the theme's fonts.
#[derive(Debug, Clone, Default)]
pub(crate) struct Styles {
    styles: HashMap<String, Style>,
    default_paragraph: Option<String>,
    default_font: Option<String>,
    default_size: Option<String>,
    theme: HashMap<&'static str, String>,
    heading_prefixes: Vec<String>,
}

impl Styles {
    pub fn read(package: &Package, heading_prefixes: &[String]) -> Styles {
        let mut out = Styles { heading_prefixes: heading_prefixes.iter().map(|p| p.to_lowercase()).collect(), ..Default::default() };
        if let Some(theme) = package.get_string("word/theme/theme1.xml").and_then(|xml| Dom::parse(&xml).ok()) {
            for node in theme.iter_all_elements() {
                let kind = if theme.is(node, A, "majorFont") { "major" } else if theme.is(node, A, "minorFont") { "minor" } else { continue };
                let latin = theme.children(node).into_iter().find(|&n| theme.is(n, A, "latin"));
                if let Some(face) = latin.and_then(|latin| theme.attr(latin, None, "typeface")) { out.theme.insert(kind, face.to_owned()); }
            }
        }
        let Some(dom) = package.get_string("word/styles.xml").and_then(|xml| Dom::parse(&xml).ok()) else { return out };
        for node in dom.iter_all_elements() {
            if dom.is(node, W, "rPrDefault") {
                if let Some(rpr) = child(&dom, node, "rPr") {
                    out.default_font = run_font(&dom, rpr);
                    out.default_size = run_size(&dom, rpr);
                }
            } else if dom.is(node, W, "style") && dom.attr(node, Some(W), "type").is_none_or(|kind| kind == "paragraph" || kind == "character") {
                let Some(id) = dom.attr(node, Some(W), "styleId") else { continue };
                let mut style = Style {
                    name: child(&dom, node, "name").and_then(|n| dom.attr(n, Some(W), "val")).unwrap_or_default().to_owned(),
                    based_on: child(&dom, node, "basedOn").and_then(|n| dom.attr(n, Some(W), "val")).map(str::to_owned),
                    ..Default::default()
                };
                if let Some(ppr) = child(&dom, node, "pPr") { read_paragraph_properties(&dom, ppr, &mut style); }
                if let Some(rpr) = child(&dom, node, "rPr") { style.font = run_font(&dom, rpr); style.size = run_size(&dom, rpr); }
                if dom.attr(node, Some(W), "default").is_some_and(|v| v == "1" || v == "true") && dom.attr(node, Some(W), "type") == Some("paragraph") {
                    out.default_paragraph = Some(id.to_owned());
                }
                out.styles.insert(id.to_owned(), style);
            }
        }
        out
    }

    /// The first value a style or one it is based on sets.
    fn inherited<T>(&self, id: Option<&str>, get: impl Fn(&Style) -> Option<T>) -> Option<T> {
        let mut current = id.map(str::to_owned);
        for _ in 0..16 {
            let style = self.styles.get(current.as_deref()?)?;
            if let Some(value) = get(style) { return Some(value); }
            current = style.based_on.clone();
        }
        None
    }

    fn resolve_font(&self, font: String) -> String {
        match font.strip_prefix("theme:") {
            Some(theme) if theme.starts_with("major") => self.theme.get("major").cloned().unwrap_or(font),
            Some(_) => self.theme.get("minor").cloned().unwrap_or(font),
            None => font,
        }
    }

    fn heading_level(&self, style: Option<&str>) -> Option<u8> {
        if let Some(level) = self.inherited(style, |s| s.outline) { return (level < 9).then_some(level + 1); }
        let mut current = style.map(str::to_owned);
        for _ in 0..16 {
            let found = self.styles.get(current.as_deref()?)?;
            let name = found.name.to_lowercase();
            if let Some(level) = name.strip_prefix("heading ").and_then(|n| n.trim().parse::<u8>().ok()) { return Some(level); }
            if let Some(prefix) = self.heading_prefixes.iter().find(|prefix| name.starts_with(prefix.as_str())) {
                let digits: String = name[prefix.len()..].chars().filter(char::is_ascii_digit).collect();
                return Some(digits.parse().unwrap_or(1));
            }
            current = found.based_on.clone();
        }
        None
    }
}

fn child(dom: &Dom, node: NodeId, local: &str) -> Option<NodeId> {
    dom.children(node).into_iter().find(|&n| dom.is(n, W, local))
}

fn read_paragraph_properties(dom: &Dom, ppr: NodeId, style: &mut Style) {
    for node in dom.children(ppr) {
        if dom.is(node, W, "outlineLvl") {
            style.outline = dom.attr(node, Some(W), "val").and_then(|v| v.parse().ok());
        } else if dom.is(node, W, "numPr") {
            let id = child(dom, node, "numId").and_then(|n| dom.attr(n, Some(W), "val")).unwrap_or("0");
            let level = child(dom, node, "ilvl").and_then(|n| dom.attr(n, Some(W), "val")).and_then(|v| v.parse().ok()).unwrap_or(0);
            style.num = Some((id.to_owned(), level));
        } else if dom.is(node, W, "pBdr") {
            style.border = dom.children(node).into_iter().any(|side| dom.is_element(side)
                && dom.attr(side, Some(W), "val").is_some_and(|v| v != "nil" && v != "none"));
        } else if dom.is(node, W, "tabs") {
            style.tabs = dom.children(node).into_iter().any(|tab| dom.is(tab, W, "tab"));
        }
    }
}

fn run_font(dom: &Dom, rpr: NodeId) -> Option<String> {
    let fonts = child(dom, rpr, "rFonts")?;
    dom.attr(fonts, Some(W), "ascii").or_else(|| dom.attr(fonts, Some(W), "hAnsi")).map(str::to_owned)
        .or_else(|| dom.attr(fonts, Some(W), "asciiTheme").map(|theme| format!("theme:{theme}")))
}

fn run_size(dom: &Dom, rpr: NodeId) -> Option<String> {
    child(dom, rpr, "sz").and_then(|n| dom.attr(n, Some(W), "val")).map(str::to_owned)
}

/// The paragraphs of a part in document order. Text boxes are read once:
/// the copy Word keeps for older readers (`mc:Fallback`) is skipped.
pub(crate) fn paragraphs(dom: &Dom, styles: &Styles) -> Vec<Paragraph> {
    let mut out = Vec::new();
    let Some(root) = dom.document_element() else { return out };
    let mut group = 0;
    collect(dom, root, styles, false, &mut group, &mut out);
    out
}

fn collect(dom: &Dom, node: NodeId, styles: &Styles, in_text_box: bool, group: &mut usize, out: &mut Vec<Paragraph>) {
    let mut current: Option<usize> = None;
    for child in dom.children(node) {
        if !dom.is_element(child) || dom.is(child, MC, "Fallback") { continue; }
        if dom.is(child, W, "p") {
            let run_group = *current.get_or_insert_with(|| { *group += 1; *group });
            out.push(read_paragraph(dom, child, node, run_group, styles, in_text_box));
            // Text boxes anchored in this paragraph follow it.
            let mut boxes = Vec::new();
            nested_boxes(dom, child, &mut boxes);
            for content in boxes { collect(dom, content, styles, true, group, out); }
        } else if !is_marker(dom, child) {
            current = None;
            collect(dom, child, styles, in_text_box || dom.is(child, W, "txbxContent"), group, out);
        }
    }
}

/// Elements that sit between paragraphs without separating them.
fn is_marker(dom: &Dom, node: NodeId) -> bool {
    ["bookmarkStart", "bookmarkEnd", "proofErr", "permStart", "permEnd", "commentRangeStart", "commentRangeEnd", "moveFromRangeStart", "moveFromRangeEnd", "moveToRangeStart", "moveToRangeEnd"]
        .iter().any(|local| dom.is(node, W, local))
}

fn nested_boxes(dom: &Dom, node: NodeId, out: &mut Vec<NodeId>) {
    for child in dom.children(node) {
        if !dom.is_element(child) || dom.is(child, MC, "Fallback") { continue; }
        if dom.is(child, W, "txbxContent") { out.push(child); } else if !dom.is(child, W, "p") { nested_boxes(dom, child, out); }
    }
}

fn read_paragraph(dom: &Dom, node: NodeId, container: NodeId, run_group: usize, styles: &Styles, in_text_box: bool) -> Paragraph {
    let ppr = child(dom, node, "pPr");
    let style_id = ppr.and_then(|p| child(dom, p, "pStyle")).and_then(|s| dom.attr(s, Some(W), "val")).map(str::to_owned)
        .or_else(|| styles.default_paragraph.clone());
    let style = style_id.as_deref();
    let mut own = Style::default();
    if let Some(ppr) = ppr { read_paragraph_properties(dom, ppr, &mut own); }
    let heading = match own.outline {
        Some(level) => (level < 9).then_some(level + 1),
        None => styles.heading_level(style),
    };
    let list = own.num.clone().or_else(|| styles.inherited(style, |s| s.num.clone()))
        .filter(|(id, _)| id != "0");
    let paragraph_font = styles.inherited(style, |s| s.font.clone()).or_else(|| styles.default_font.clone());
    let paragraph_size = styles.inherited(style, |s| s.size.clone()).or_else(|| styles.default_size.clone());
    let has_section = ppr.is_some_and(|p| child(dom, p, "sectPr").is_some());
    let mut paragraph = Paragraph {
        node, container, run_group, text: String::new(), texts: Vec::new(), spans: Vec::new(), heading, list,
        has_object: has_section, has_border: own.border || styles.inherited(style, |s| s.border.then_some(true)).is_some(),
        has_tabs: own.tabs || styles.inherited(style, |s| s.tabs.then_some(true)).is_some(), in_text_box,
    };
    let mut reader = Reader { dom, styles, paragraph_font, paragraph_size, paragraph: &mut paragraph };
    reader.walk(node, None);
    paragraph
}

struct Reader<'a> {
    dom: &'a Dom,
    styles: &'a Styles,
    paragraph_font: Option<String>,
    paragraph_size: Option<String>,
    paragraph: &'a mut Paragraph,
}

impl Reader<'_> {
    fn walk(&mut self, node: NodeId, run: Option<NodeId>) {
        let dom = self.dom;
        for child in dom.children(node) {
            if !dom.is_element(child) { continue; }
            if dom.is(child, W, "p") || dom.is(child, W, "txbxContent") || dom.is(child, MC, "Fallback")
                || dom.is(child, W, "pPr") || dom.is(child, W, "rPr") || dom.is(child, W, "del") || dom.is(child, W, "moveFrom") {
                if dom.is(child, W, "txbxContent") { self.paragraph.has_object = true; }
                continue;
            }
            if dom.is(child, W, "r") { self.walk(child, Some(child)); continue; }
            let text = if dom.is(child, W, "t") { dom.text(child).unwrap_or_default() }
                else if dom.is(child, W, "tab") || dom.is(child, W, "ptab") { "\t".into() }
                else if dom.is(child, W, "br") || dom.is(child, W, "cr") {
                    if dom.attr(child, Some(W), "type").is_some_and(|kind| kind == "page" || kind == "column") { self.paragraph.has_object = true; }
                    "\n".into()
                }
                else if dom.is(child, W, "noBreakHyphen") { "-".into() }
                else if ["drawing", "pict", "object", "footnoteReference", "endnoteReference"].iter().any(|local| dom.is(child, W, local)) {
                    self.paragraph.has_object = true;
                    continue;
                }
                else { self.walk(child, run); continue; };
            let start = self.paragraph.text.len();
            self.paragraph.text.push_str(&text);
            let end = self.paragraph.text.len();
            if dom.is(child, W, "t") { self.paragraph.texts.push((start, end)); }
            let (font, size, raised) = self.run_format(run);
            self.paragraph.spans.push(Span { start, end, font, size, raised });
        }
    }

    fn run_format(&self, run: Option<NodeId>) -> (Option<String>, Option<String>, bool) {
        let dom = self.dom;
        let rpr = run.and_then(|r| child(dom, r, "rPr"));
        let style = rpr.and_then(|p| child(dom, p, "rStyle")).and_then(|s| dom.attr(s, Some(W), "val"));
        let font = rpr.and_then(|p| run_font(dom, p))
            .or_else(|| self.styles.inherited(style, |s| s.font.clone()))
            .or_else(|| self.paragraph_font.clone())
            .map(|font| self.styles.resolve_font(font));
        let size = rpr.and_then(|p| run_size(dom, p))
            .or_else(|| self.styles.inherited(style, |s| s.size.clone()))
            .or_else(|| self.paragraph_size.clone());
        let raised = rpr.and_then(|p| child(dom, p, "vertAlign")).and_then(|v| dom.attr(v, Some(W), "val"))
            .is_some_and(|v| v == "superscript" || v == "subscript");
        (font, size, raised)
    }
}
