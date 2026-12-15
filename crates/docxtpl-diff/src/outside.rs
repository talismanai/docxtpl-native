//! What changes in a DOCX without changing the text of any paragraph.
//!
//! Inside a paragraph without touching its text: a link target, a footnote,
//! a field code, a text box, a picture's size, and where in the paragraph a
//! footnote or link sits. Around it: table, row and cell properties, the
//! content control that wraps it. Outside the body: headers and footers,
//! page setup, style and list definitions, the theme, document settings,
//! custom properties. And, as the safety net, package parts nobody read and
//! external relationships nobody followed: a part that differs and was not
//! compared shows as "File part changed" instead of "no change".

use crate::align::Alignment;
use crate::docx::is_ignored;
use crate::inline;
use crate::model::{Block, Document, Extra, Prop, detail_changes, detail_name, kind};
use crate::seqmatch::{self, Tag};
use crate::text::{clip, collapse};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const TEXT: &str = "text";
pub const LOGIC: &str = "logic";
pub const FORMAT: &str = "format";
pub const STRUCTURE: &str = "structure";
pub const COMMENT: &str = "comment";
pub const PROPERTY: &str = "property";
pub const SUBSTANTIVE: &str = "substantive";
pub const COSMETIC: &str = "cosmetic";
pub const METADATA: &str = "metadata";

/// A change that is not paragraph text.
#[derive(Debug, Clone, Default)]
pub struct Outside {
    pub key: String,
    pub cls: &'static str,
    pub severity: &'static str,
    pub action: &'static str,
    pub label: String,
    pub detail: String,
    pub before: String,
    pub after: String,
    pub a: Option<usize>,
    pub b: Option<usize>,
    pub location: String,
    pub quote: String,
}

struct KindInfo {
    key: &'static str,
    cls: &'static str,
    sev: &'static str,
    name: &'static str,
    readable: bool,
}

fn info(k: &str) -> KindInfo {
    let (key, cls, sev, name, readable) = match k {
        kind::FOOTNOTE => ("note", TEXT, SUBSTANTIVE, "Footnote", true),
        kind::ENDNOTE => ("note", TEXT, SUBSTANTIVE, "Endnote", true),
        kind::TEXT_BOX => ("text_box", TEXT, SUBSTANTIVE, "Text box", true),
        kind::LINK => ("link", STRUCTURE, SUBSTANTIVE, "Link", true),
        kind::LINK_ATTRIBUTE => ("link", STRUCTURE, COSMETIC, "Link attribute", true),
        kind::FIELD => ("field", STRUCTURE, SUBSTANTIVE, "Field", true),
        kind::FORM_FIELD => ("field", STRUCTURE, SUBSTANTIVE, "Form field", true),
        kind::SYMBOL => ("element", STRUCTURE, SUBSTANTIVE, "Symbol", true),
        kind::EQUATION => ("element", STRUCTURE, SUBSTANTIVE, "Equation", false),
        kind::CONTENT_CONTROL => ("element", STRUCTURE, SUBSTANTIVE, "Content control", true),
        kind::EMBEDDED_OBJECT => ("element", STRUCTURE, SUBSTANTIVE, "Embedded object", false),
        kind::BREAK => ("element", STRUCTURE, COSMETIC, "Break", true),
        kind::BOOKMARK => ("element", STRUCTURE, METADATA, "Bookmark", true),
        kind::IMAGE => ("image", STRUCTURE, SUBSTANTIVE, "Image", false),
        kind::DRAWING_CONTENT => ("image", STRUCTURE, SUBSTANTIVE, "Drawing content", false),
        kind::IMAGE_SIZE => ("image_format", FORMAT, COSMETIC, "Image size", true),
        kind::IMAGE_ALT_TEXT => ("image_format", FORMAT, METADATA, "Image alt text", true),
        kind::IMAGE_TITLE => ("image_format", FORMAT, METADATA, "Image title", true),
        kind::DRAWING => ("image_format", FORMAT, COSMETIC, "Image or shape", false),
        _ => ("element", STRUCTURE, COSMETIC, "Element", true),
    };
    KindInfo {
        key,
        cls,
        sev,
        name,
        readable,
    }
}

const PROSE: &[&str] = &[kind::FOOTNOTE, kind::ENDNOTE, kind::TEXT_BOX];
const PLACED: &[&str] = &[
    kind::FOOTNOTE,
    kind::ENDNOTE,
    kind::LINK,
    kind::FIELD,
    kind::FORM_FIELD,
    kind::SYMBOL,
    kind::BREAK,
    kind::EQUATION,
    kind::CONTENT_CONTROL,
    kind::BOOKMARK,
    kind::ELEMENT,
    kind::DRAWING,
];

fn inside_of(k: &str) -> String {
    match k {
        kind::FOOTNOTE => "in the footnote".into(),
        kind::ENDNOTE => "in the endnote".into(),
        kind::TEXT_BOX => "in the text box".into(),
        kind::HEADER => "in the header".into(),
        kind::FOOTER => "in the footer".into(),
        other => format!("in the {other}"),
    }
}

fn page_name(k: &str) -> &str {
    match k {
        "pgMar.top" => "top margin",
        "pgMar.bottom" => "bottom margin",
        "pgMar.left" => "left margin",
        "pgMar.right" => "right margin",
        "pgMar.header" => "header distance",
        "pgMar.footer" => "footer distance",
        "pgMar.gutter" => "gutter",
        "pgSz.w" => "page width",
        "pgSz.h" => "page height",
        "pgSz.orient" => "orientation",
        "cols.num" => "columns",
        "cols.space" => "column spacing",
        "type.val" => "section break type",
        "titlePg" => "different first page",
        "docGrid.linePitch" => "line grid",
        "document.background" => "page background",
        "settings.evenAndOddHeaders" => "different even page headers",
        "settings.mirrorMargins" => "mirror margins",
        "settings.defaultTabStop" => "default tab stop",
        "settings.autoHyphenation" => "automatic hyphenation",
        "settings.documentProtection" => "document protection",
        "settings.writeProtection" => "write protection",
        other => other,
    }
}

fn setting_name(k: &str) -> &str {
    match k {
        "footnotePr" => "footnote numbering",
        "endnotePr" => "endnote numbering",
        "compat" => "compatibility options",
        "trackRevisions" => "track changes",
        "docVars" => "document variables",
        "mathPr" => "equation options",
        "clrSchemeMapping" => "theme color mapping",
        "defaultTableStyle" => "default table style",
        "displayBackgroundShape" => "show page background",
        other => other,
    }
}

pub fn verb(action: &str) -> &'static str {
    match action {
        "add" => "added",
        "del" => "removed",
        _ => "changed",
    }
}

fn tail(text: &[char], at: usize, n: usize) -> String {
    let at = at.min(text.len());
    let mut chunk: String = text[at.saturating_sub(n)..at].iter().collect();
    if at > n && chunk.contains(' ') {
        chunk = format!("…{}", chunk.split_once(' ').map(|x| x.1).unwrap_or(""));
    }
    let c = collapse(&chunk);
    if c.is_empty() { "start".into() } else { c }
}

fn within(inside: &str, detail: &str) -> String {
    match (inside.is_empty(), detail.is_empty()) {
        (true, _) => detail.to_string(),
        (false, true) => inside.to_string(),
        (false, false) => format!("{inside}: {detail}"),
    }
}

type Paired<'e> = (
    Vec<(&'e Extra, &'e Extra)>,
    Vec<(&'e Extra, &'e Extra)>,
    Vec<&'e Extra>,
    Vec<&'e Extra>,
);

/// (same value, changed, removed, added), in order.
fn paired<'e>(xa: &[&'e Extra], xb: &[&'e Extra]) -> Paired<'e> {
    let (mut same, mut changed, mut removed, mut added) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let va: Vec<&str> = xa.iter().map(|e| e.value.as_str()).collect();
    let vb: Vec<&str> = xb.iter().map(|e| e.value.as_str()).collect();
    for o in seqmatch::opcodes(&va, &vb) {
        let (olds, news) = (&xa[o.i1..o.i2], &xb[o.j1..o.j2]);
        if o.tag == Tag::Equal {
            same.extend(olds.iter().copied().zip(news.iter().copied()));
            continue;
        }
        let k = if o.tag == Tag::Replace {
            olds.len().min(news.len())
        } else {
            0
        };
        changed.extend(olds[..k].iter().copied().zip(news[..k].iter().copied()));
        removed.extend(olds[k..].iter().copied());
        added.extend(news[k..].iter().copied());
    }
    (same, changed, removed, added)
}

type Drawing<'e> = (Vec<String>, Vec<&'e Extra>);

fn drawings<'e>(extras: &[&'e Extra], images: &HashMap<usize, Vec<String>>) -> Vec<Drawing<'e>> {
    let mut groups: BTreeMap<usize, Vec<&'e Extra>> = BTreeMap::new();
    for &e in extras {
        if e.group > 0 {
            groups.entry(e.group).or_default().push(e);
        }
    }
    groups
        .into_iter()
        .map(|(g, es)| (images.get(&g).cloned().unwrap_or_default(), es))
        .collect()
}

fn alike(x: &Drawing, y: &Drawing) -> f64 {
    let ix: BTreeSet<&String> = x.0.iter().collect();
    let iy: BTreeSet<&String> = y.0.iter().collect();
    let mut score = 2.0 * ix.intersection(&iy).count() as f64;
    let mut left: HashMap<&Extra, usize> = HashMap::new();
    for e in &y.1 {
        *left.entry(*e).or_insert(0) += 1;
    }
    for e in &x.1 {
        if let Some(n) = left.get_mut(*e)
            && *n > 0
        {
            *n -= 1;
            score += 1.0;
        }
    }
    let kx: BTreeSet<&str> = x.1.iter().map(|e| e.kind).collect();
    let ky: BTreeSet<&str> = y.1.iter().map(|e| e.kind).collect();
    if score == 0.0 && kx == ky {
        score = 0.5;
    }
    score
}

fn match_drawings(da: &[Drawing], db: &[Drawing]) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
    let (mut pairs, mut gone, mut new) = (Vec::new(), Vec::new(), Vec::new());
    for o in seqmatch::opcodes(da, db) {
        if o.tag == Tag::Equal {
            continue;
        }
        let mut ia: Vec<usize> = (o.i1..o.i2).collect();
        let mut ib: Vec<usize> = (o.j1..o.j2).collect();
        let mut scored: Vec<(f64, usize, usize)> = ia
            .iter()
            .flat_map(|&i| ib.iter().map(move |&j| (i, j)))
            .map(|(i, j)| (alike(&da[i], &db[j]), i, j))
            .collect();
        scored.sort_by(|x, y| {
            y.0.partial_cmp(&x.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(x.1.cmp(&y.1))
                .then(x.2.cmp(&y.2))
        });
        for (score, i, j) in scored {
            if score <= 0.0 {
                break;
            }
            if ia.contains(&i) && ib.contains(&j) {
                ia.retain(|&x| x != i);
                ib.retain(|&x| x != j);
                pairs.push((i, j));
            }
        }
        gone.extend(ia);
        new.extend(ib);
    }
    pairs.sort();
    (pairs, gone, new)
}

fn whole_drawing(d: &Drawing, action: &'static str, inside: &str) -> Vec<Outside> {
    let mut out = Vec::new();
    for k in [kind::TEXT_BOX, kind::EMBEDDED_OBJECT, kind::IMAGE] {
        let i = info(k);
        for e in d.1.iter().filter(|e| e.kind == k) {
            let text = if i.readable {
                e.value.clone()
            } else {
                String::new()
            };
            out.push(Outside {
                key: i.key.into(),
                cls: i.cls,
                severity: i.sev,
                action,
                label: format!("{} {}", i.name, verb(action)),
                detail: within(inside, ""),
                before: if action == "del" {
                    text.clone()
                } else {
                    String::new()
                },
                after: if action == "add" {
                    text.clone()
                } else {
                    String::new()
                },
                quote: clip(&text, 160),
                ..Outside::default()
            });
        }
    }
    if !out.is_empty() || !d.0.is_empty() {
        return out;
    }
    let k = if d.1.iter().any(|e| e.kind == kind::DRAWING_CONTENT) {
        kind::DRAWING_CONTENT
    } else {
        kind::DRAWING
    };
    let i = info(k);
    vec![Outside {
        key: i.key.into(),
        cls: i.cls,
        severity: i.sev,
        action,
        label: format!("{} {}", i.name, verb(action)),
        detail: within(inside, ""),
        ..Outside::default()
    }]
}

fn by_kind(xa: &[&Extra], xb: &[&Extra], inside: &str) -> Vec<Outside> {
    let mut out = Vec::new();
    let mut kinds: Vec<&str> = Vec::new();
    for e in xa.iter().chain(xb) {
        if !kinds.contains(&e.kind) {
            kinds.push(e.kind);
        }
    }
    for k in kinds {
        let ea: Vec<&Extra> = xa.iter().copied().filter(|e| e.kind == k).collect();
        let eb: Vec<&Extra> = xb.iter().copied().filter(|e| e.kind == k).collect();
        if ea == eb {
            continue;
        }
        let i = info(k);
        let (same, changed, removed, added) = paired(&ea, &eb);
        if !changed.is_empty() || !removed.is_empty() || !added.is_empty() {
            let action = if !added.is_empty() && removed.is_empty() && changed.is_empty() {
                "add"
            } else if !removed.is_empty() && added.is_empty() && changed.is_empty() {
                "del"
            } else {
                "mod"
            };
            let olds: Vec<String> = changed
                .iter()
                .map(|(o, _)| o.value.clone())
                .chain(removed.iter().map(|e| e.value.clone()))
                .collect();
            let news: Vec<String> = changed
                .iter()
                .map(|(_, n)| n.value.clone())
                .chain(added.iter().map(|e| e.value.clone()))
                .collect();
            let (mut detail, mut quote) = (String::new(), String::new());
            if !i.readable {
                if k == kind::DRAWING && action == "mod" {
                    detail = "position, crop, effect or outline".into();
                } else if olds.len() == 1
                    && news.len() == 1
                    && olds[0].starts_with("→ ")
                    && news[0].starts_with("→ ")
                {
                    detail = format!("{} → {}", clip(&olds[0][4..], 70), clip(&news[0][4..], 70));
                }
            } else if changed.len() == 1 && removed.is_empty() && added.is_empty() {
                detail = if PROSE.contains(&k) {
                    inline::summarize(&olds[0], &news[0], 120)
                } else {
                    format!("{} → {}", clip(&olds[0], 70), clip(&news[0], 70))
                };
            } else if olds.len() + news.len() == 1 {
                quote = clip(
                    olds.first()
                        .or(news.first())
                        .map(String::as_str)
                        .unwrap_or(""),
                    160,
                );
            } else {
                detail = [
                    (changed.len(), "changed"),
                    (added.len(), "added"),
                    (removed.len(), "removed"),
                ]
                .iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, w)| format!("{n} {w}"))
                .collect::<Vec<_>>()
                .join(" · ");
            }
            let label = if k == kind::IMAGE && action == "mod" {
                "Image replaced".to_string()
            } else {
                format!("{} {}", i.name, verb(action))
            };
            out.push(Outside {
                key: i.key.into(),
                cls: i.cls,
                severity: i.sev,
                action,
                label,
                detail: within(inside, &detail),
                before: if i.readable {
                    olds.join("\n")
                } else {
                    String::new()
                },
                after: if i.readable {
                    news.join("\n")
                } else {
                    String::new()
                },
                quote,
                ..Outside::default()
            });
        }
        let mut reformatted = false;
        for (x, y) in same.iter().chain(changed.iter()) {
            if x.parts != y.parts {
                let pa: Vec<&Extra> = x.parts.iter().collect();
                let pb: Vec<&Extra> = y.parts.iter().collect();
                out.extend(diff_extras(
                    &pa,
                    &pb,
                    &inside_of(k),
                    &HashMap::new(),
                    &HashMap::new(),
                    None,
                ));
            }
        }
        for (x, y) in &same {
            reformatted = reformatted || x.sig != y.sig;
        }
        if reformatted {
            out.push(Outside {
                key: i.key.into(),
                cls: FORMAT,
                severity: COSMETIC,
                action: "mod",
                label: format!("Format: {k}"),
                detail: within(inside, ""),
                ..Outside::default()
            });
        }
    }
    out
}

/// The same extra elsewhere in the same text: only when the paragraph text
/// is identical on both sides, where positions are exact.
fn positions(xa: &[&Extra], xb: &[&Extra], text: &[char]) -> Vec<Outside> {
    let mut out = Vec::new();
    for &k in PLACED {
        let pa: Vec<(&str, i64, i64)> = xa
            .iter()
            .filter(|e| e.kind == k)
            .map(|e| (e.value.as_str(), e.at, e.end))
            .collect();
        let pb: Vec<(&str, i64, i64)> = xb
            .iter()
            .filter(|e| e.kind == k)
            .map(|e| (e.value.as_str(), e.at, e.end))
            .collect();
        if pa == pb || pa.iter().map(|x| x.0).ne(pb.iter().map(|x| x.0)) {
            continue;
        }
        let i = info(k);
        let moved: Vec<_> = pa.iter().zip(&pb).filter(|(x, y)| x != y).collect();
        let ((_, a0, a1), (_, b0, b1)) = (*moved[0].0, *moved[0].1);
        let span = |s: i64, e: i64| -> String {
            let (s, e) = (s.max(0) as usize, e.max(0) as usize);
            text[s.min(text.len())..e.min(text.len()).max(s.min(text.len()))]
                .iter()
                .collect()
        };
        let (label, before, after, mut detail);
        if k == kind::LINK {
            label = "Link now covers other text".to_string();
            before = span(a0, a1);
            after = span(b0, b1);
            detail = format!("«{}» → «{}»", clip(&before, 50), clip(&after, 50));
        } else {
            label = format!("{} moved within the paragraph", i.name);
            before = String::new();
            after = String::new();
            detail = format!(
                "after «{}» → after «{}»",
                tail(text, a0.max(0) as usize, 40),
                tail(text, b0.max(0) as usize, 40)
            );
        }
        if moved.len() > 1 {
            detail.push_str(&format!(" · {} in the paragraph", moved.len()));
        }
        out.push(Outside {
            key: i.key.into(),
            cls: i.cls,
            severity: i.sev,
            action: "mod",
            label,
            detail,
            before,
            after,
            ..Outside::default()
        });
    }
    out
}

fn diff_extras(
    xa: &[&Extra],
    xb: &[&Extra],
    inside: &str,
    images_a: &HashMap<usize, Vec<String>>,
    images_b: &HashMap<usize, Vec<String>>,
    text: Option<&[char]>,
) -> Vec<Outside> {
    let da = drawings(xa, images_a);
    let db = drawings(xb, images_b);
    let (pairs, gone, new) = match_drawings(&da, &db);
    let mut out = Vec::new();
    for i in gone {
        out.extend(whole_drawing(&da[i], "del", inside));
    }
    for j in new {
        out.extend(whole_drawing(&db[j], "add", inside));
    }
    let mut rest_a: Vec<&Extra> = xa.iter().copied().filter(|e| e.group == 0).collect();
    let mut rest_b: Vec<&Extra> = xb.iter().copied().filter(|e| e.group == 0).collect();
    for &(i, j) in &pairs {
        rest_a.extend(da[i].1.iter().copied());
        rest_b.extend(db[j].1.iter().copied());
    }
    out.extend(by_kind(&rest_a, &rest_b, inside));
    if let Some(t) = text {
        out.extend(positions(xa, xb, t));
    }
    out
}

fn images_by_group(blk: &Block) -> HashMap<usize, Vec<String>> {
    let mut out: HashMap<usize, Vec<String>> = HashMap::new();
    for im in &blk.images {
        out.entry(im.group).or_default().push(im.digest.clone());
    }
    out
}

fn block_extras(a: &Block, b: &Block) -> Vec<Outside> {
    let same_text = a.chars == b.chars;
    let pos = |x: &Block| x.extras.iter().map(|e| (e.at, e.end)).collect::<Vec<_>>();
    if a.extras == b.extras && !(same_text && pos(a) != pos(b)) {
        return Vec::new();
    }
    let xa: Vec<&Extra> = a.extras.iter().collect();
    let xb: Vec<&Extra> = b.extras.iter().collect();
    let mut out = diff_extras(
        &xa,
        &xb,
        "",
        &images_by_group(a),
        &images_by_group(b),
        if same_text { Some(&b.chars) } else { None },
    );
    for o in &mut out {
        o.a = Some(a.index);
        o.b = Some(b.index);
    }
    out
}

fn containers(a: &Document, b: &Document, pairs: &[(usize, usize)]) -> Vec<Outside> {
    let mut out = Vec::new();
    for &(x, y) in pairs {
        let (pa, pb) = (&a.blocks[x], &b.blocks[y]);
        if pa.container == pb.container {
            continue;
        }
        for (axis, label) in [
            ("control", "Content control changed"),
            ("element", "Element changed"),
        ] {
            let ca: Vec<Prop> = pa
                .container
                .iter()
                .filter(|e| e.0 == axis)
                .cloned()
                .collect();
            let cb: Vec<Prop> = pb
                .container
                .iter()
                .filter(|e| e.0 == axis)
                .cloned()
                .collect();
            if ca != cb {
                out.push(Outside {
                    key: "element".into(),
                    cls: STRUCTURE,
                    severity: SUBSTANTIVE,
                    action: "mod",
                    label: label.into(),
                    detail: detail_changes(&ca, &cb).join("; "),
                    a: Some(x),
                    b: Some(y),
                    ..Outside::default()
                });
            }
        }
    }
    out
}

fn table_blocks(doc: &Document) -> HashMap<Vec<usize>, usize> {
    let mut out = HashMap::new();
    for blk in &doc.blocks {
        let path = blk.table_path.clone().unwrap_or_default();
        let mut k = 0;
        while k + 2 < path.len() {
            let (t, r, c) = (path[k], path[k + 1], path[k + 2]);
            out.entry(vec![t]).or_insert(blk.index);
            out.entry(vec![t, r]).or_insert(blk.index);
            out.entry(vec![t, r, c]).or_insert(blk.index);
            k += 3;
        }
    }
    out
}

fn names(before: &[Prop], after: &[Prop], axis: &str) -> BTreeSet<String> {
    let a: Vec<&Prop> = before.iter().filter(|e| e.0 == axis).collect();
    let b: Vec<&Prop> = after.iter().filter(|e| e.0 == axis).collect();
    if a == b {
        return BTreeSet::new();
    }
    let sa: BTreeSet<&Prop> = a.into_iter().collect();
    let sb: BTreeSet<&Prop> = b.into_iter().collect();
    let out: BTreeSet<String> = sa
        .symmetric_difference(&sb)
        .map(|p| detail_name(&p.1).to_string())
        .collect();
    if out.is_empty() {
        BTreeSet::from([axis.to_string()])
    } else {
        out
    }
}

/// Table, row and cell properties: one change per table.
fn tables(a: &Document, b: &Document, pairs: &[(usize, usize)]) -> Vec<Outside> {
    let mut out = Vec::new();
    let mut table_of: BTreeMap<usize, usize> = BTreeMap::new();
    let mut rows_of: HashMap<usize, BTreeMap<usize, usize>> = HashMap::new();
    let mut taken = BTreeSet::new();
    for &(x, y) in pairs {
        let (pa, pb) = (&a.blocks[x], &b.blocks[y]);
        let (Some(ta_path), Some(tb_path)) = (pa.table_path.as_ref(), pb.table_path.as_ref())
        else {
            if pa.table_path.is_some() != pb.table_path.is_some() {
                out.push(Outside {
                    key: "table".into(),
                    cls: FORMAT,
                    severity: COSMETIC,
                    action: "mod",
                    label: "Format: table".into(),
                    detail: if pb.table_path.is_some() {
                        "the paragraph moved into a table"
                    } else {
                        "the paragraph left a table"
                    }
                    .into(),
                    a: Some(x),
                    b: Some(y),
                    ..Outside::default()
                });
            }
            continue;
        };
        let (ta, ra) = (ta_path[ta_path.len() - 3], ta_path[ta_path.len() - 2]);
        let (tb, rb) = (tb_path[tb_path.len() - 3], tb_path[tb_path.len() - 2]);
        if !table_of.contains_key(&ta) && !taken.contains(&tb) {
            table_of.insert(ta, tb);
            taken.insert(tb);
        }
        if table_of.get(&ta) == Some(&tb) {
            let rows = rows_of.entry(ta).or_default();
            if !rows.contains_key(&ra) && !rows.values().any(|&v| v == rb) {
                rows.insert(ra, rb);
            }
        }
    }
    let (first_a, first_b) = (table_blocks(a), table_blocks(b));
    let mut order: Vec<(usize, usize)> = table_of.into_iter().collect();
    order.sort_by_key(|&(_, tb)| tb);
    for (ta, tb) in order {
        let (Some(ta_t), Some(tb_t)) = (a.tables.get(&ta), b.tables.get(&tb)) else {
            continue;
        };
        let mut rows = rows_of.get(&ta).cloned().unwrap_or_default();
        if ta_t.n_rows == tb_t.n_rows {
            for r in 0..ta_t.n_rows {
                if !rows.contains_key(&r) && !rows.values().any(|&v| v == r) {
                    rows.insert(r, r);
                }
            }
        }
        let mut found_names = BTreeSet::new();
        let mut spots: Vec<(i64, i64, Vec<usize>, Vec<usize>)> = Vec::new();
        if ta_t.props != tb_t.props {
            found_names.extend(names(&ta_t.props, &tb_t.props, "table"));
            spots.push((-1, -1, vec![ta], vec![tb]));
        }
        let mut row_order: Vec<(usize, usize)> = rows.into_iter().collect();
        row_order.sort_by_key(|&(_, rb)| rb);
        let empty: Vec<Prop> = Vec::new();
        for (ra, rb) in row_order {
            let where_a = first_a.get(&vec![ta, ra]).copied();
            let where_b = first_b.get(&vec![tb, rb]).copied();
            let pa_ = ta_t.rows.get(&ra).unwrap_or(&empty);
            let pb_ = tb_t.rows.get(&rb).unwrap_or(&empty);
            let found = names(pa_, pb_, "table");
            if !found.is_empty() {
                found_names.extend(found);
                spots.push((rb as i64, -1, vec![ta, ra], vec![tb, rb]));
            }
            if !names(pa_, pb_, "control").is_empty() {
                out.push(Outside {
                    key: "element".into(),
                    cls: STRUCTURE,
                    severity: SUBSTANTIVE,
                    action: "mod",
                    label: "Content control changed".into(),
                    detail: detail_changes(pa_, pb_).join("; "),
                    a: where_a,
                    b: where_b,
                    ..Outside::default()
                });
            }
            if ta_t.hidden_rows.contains(&ra) != tb_t.hidden_rows.contains(&rb) {
                out.push(Outside {
                    key: "hidden".into(),
                    cls: FORMAT,
                    severity: SUBSTANTIVE,
                    action: "mod",
                    label: if tb_t.hidden_rows.contains(&rb) {
                        "Table row hidden"
                    } else {
                        "Table row shown again"
                    }
                    .into(),
                    a: where_a,
                    b: where_b,
                    ..Outside::default()
                });
            }
            let ncols = ta_t
                .n_cols
                .get(&ra)
                .copied()
                .unwrap_or(0)
                .max(tb_t.n_cols.get(&rb).copied().unwrap_or(0));
            for c in 0..ncols {
                let ca_ = ta_t.cells.get(&(ra, c)).unwrap_or(&empty);
                let cb_ = tb_t.cells.get(&(rb, c)).unwrap_or(&empty);
                let found = names(ca_, cb_, "table");
                if !found.is_empty() {
                    found_names.extend(found);
                    spots.push((rb as i64, c as i64, vec![ta, ra, c], vec![tb, rb, c]));
                }
                if !names(ca_, cb_, "control").is_empty() {
                    out.push(Outside {
                        key: "element".into(),
                        cls: STRUCTURE,
                        severity: SUBSTANTIVE,
                        action: "mod",
                        label: "Content control changed".into(),
                        detail: detail_changes(ca_, cb_).join("; "),
                        a: first_a.get(&vec![ta, ra, c]).copied().or(where_a),
                        b: first_b.get(&vec![tb, rb, c]).copied().or(where_b),
                        ..Outside::default()
                    });
                }
            }
        }
        if spots.is_empty() {
            continue;
        }
        spots.sort();
        let (_, _, key_a, key_b) = spots[0].clone();
        let mut detail = found_names.into_iter().collect::<Vec<_>>().join(", ");
        if spots.len() > 1 {
            detail.push_str(&format!(" · {} spots in the table", spots.len()));
        }
        out.push(Outside {
            key: "table".into(),
            cls: FORMAT,
            severity: COSMETIC,
            action: "mod",
            label: "Format: table".into(),
            detail,
            a: first_a.get(&key_a).or(first_a.get(&vec![ta])).copied(),
            b: first_b.get(&key_b).or(first_b.get(&vec![tb])).copied(),
            ..Outside::default()
        });
    }
    out
}

fn merge_labels(labels: &[String]) -> String {
    if labels.len() == 1 {
        return labels[0].clone();
    }
    let head = labels[0].split(" (").next().unwrap_or("");
    let inner: Vec<&str> = labels
        .iter()
        .map(|x| {
            x.split_once(" (")
                .map(|p| p.1)
                .unwrap_or(x)
                .trim_end_matches(')')
        })
        .collect();
    format!("{head} ({})", inner.join(", "))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn regions(a: &Document, b: &Document) -> Vec<Outside> {
    let mut labels: Vec<&String> = Vec::new();
    for (l, _) in a.regions.iter().chain(&b.regions) {
        if !labels.contains(&l) {
            labels.push(l);
        }
    }
    let get = |d: &'_ Document, l: &str| {
        d.regions
            .iter()
            .find(|(x, _)| x == l)
            .map(|(_, e)| e.clone())
    };
    type Group = ((Option<Extra>, Option<Extra>), Vec<String>);
    let mut groups: Vec<Group> = Vec::new();
    for l in labels {
        let (ra, rb) = (get(a, l), get(b, l));
        if ra != rb {
            match groups.iter_mut().find(|(k, _)| k.0 == ra && k.1 == rb) {
                Some(g) => g.1.push(l.clone()),
                None => groups.push(((ra, rb), vec![l.clone()])),
            }
        }
    }
    let mut out = Vec::new();
    for ((ra, rb), ls) in groups {
        let k = rb
            .as_ref()
            .or(ra.as_ref())
            .map(|e| e.kind)
            .unwrap_or(kind::HEADER);
        let key = if k == kind::HEADER {
            "header"
        } else {
            "footer"
        };
        let location = merge_labels(&ls);
        let (ra, rb) = match (ra, rb) {
            (Some(ra), Some(rb)) => (ra, rb),
            (ra, rb) => {
                let action = if ra.is_none() { "add" } else { "del" };
                let text = rb
                    .as_ref()
                    .or(ra.as_ref())
                    .map(|e| e.value.clone())
                    .unwrap_or_default();
                out.push(Outside {
                    key: key.into(),
                    cls: TEXT,
                    severity: SUBSTANTIVE,
                    action,
                    label: format!("{} {}", capitalize(k), verb(action)),
                    before: ra.map(|e| e.value).unwrap_or_default(),
                    after: rb.map(|e| e.value).unwrap_or_default(),
                    location,
                    quote: clip(&text, 160),
                    ..Outside::default()
                });
                continue;
            }
        };
        let mut found = Vec::new();
        if ra.value != rb.value {
            found.push(Outside {
                key: key.into(),
                cls: TEXT,
                severity: SUBSTANTIVE,
                action: "mod",
                label: format!("{} changed", capitalize(k)),
                detail: inline::summarize(&ra.value, &rb.value, 120),
                before: ra.value.clone(),
                after: rb.value.clone(),
                ..Outside::default()
            });
        }
        let pa: Vec<&Extra> = ra.parts.iter().collect();
        let pb: Vec<&Extra> = rb.parts.iter().collect();
        let inner = diff_extras(&pa, &pb, "", &HashMap::new(), &HashMap::new(), None);
        found.extend(
            inner
                .into_iter()
                .filter(|o| !(ra.value != rb.value && o.key == "text_box")),
        );
        if found.is_empty() {
            found.push(Outside {
                key: key.into(),
                cls: FORMAT,
                severity: COSMETIC,
                action: "mod",
                label: format!("Format: {k}"),
                detail: "shape or formatting".into(),
                ..Outside::default()
            });
        }
        for mut o in found {
            o.location = location.clone();
            out.push(o);
        }
    }
    out
}

fn page_value(key: &str, value: &str) -> String {
    if (key.starts_with("pgMar.")
        || key.starts_with("pgSz.w")
        || key.starts_with("pgSz.h")
        || key.starts_with("cols.space"))
        && let Ok(v) = value.trim().parse::<i64>()
    {
        return format!("{:.2} cm", v as f64 / 567.0);
    }
    if value.is_empty() {
        "yes".into()
    } else {
        value.into()
    }
}

fn pages(a: &Document, b: &Document) -> Vec<Outside> {
    let mut out = Vec::new();
    for n in 0..a.pages.len().max(b.pages.len()) {
        let (pa, pb) = (a.pages.get(n), b.pages.get(n));
        let location = format!(
            "page setup{}",
            if n > 0 {
                format!(", section {}", n + 1)
            } else {
                String::new()
            }
        );
        let (pa, pb) = match (pa, pb) {
            (Some(x), Some(y)) => (x, y),
            (pa, pb) => {
                let action = if pa.is_none() { "add" } else { "del" };
                let props: HashMap<&str, &str> = pb
                    .or(pa)
                    .into_iter()
                    .flatten()
                    .map(|(_, k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let bits: Vec<String> = [
                    "pgSz.orient",
                    "pgSz.w",
                    "pgSz.h",
                    "pgMar.top",
                    "pgMar.bottom",
                    "pgMar.left",
                    "pgMar.right",
                    "cols.num",
                ]
                .iter()
                .filter_map(|k| {
                    props
                        .get(k)
                        .map(|v| format!("{} {}", page_name(k), page_value(k, v)))
                })
                .collect();
                out.push(Outside {
                    key: "page".into(),
                    cls: FORMAT,
                    severity: COSMETIC,
                    action,
                    label: format!("Document section {}", verb(action)),
                    detail: format!(
                        "{} → {} sections · {}",
                        a.pages.len(),
                        b.pages.len(),
                        bits.join("; ")
                    ),
                    location,
                    ..Outside::default()
                });
                continue;
            }
        };
        if pa == pb {
            continue;
        }
        let da: BTreeMap<&str, &str> = pa
            .iter()
            .map(|(_, k, v)| (k.as_str(), v.as_str()))
            .collect();
        let db: BTreeMap<&str, &str> = pb
            .iter()
            .map(|(_, k, v)| (k.as_str(), v.as_str()))
            .collect();
        let keys: BTreeSet<&str> = da.keys().chain(db.keys()).copied().collect();
        let bits: Vec<String> = keys
            .into_iter()
            .filter(|k| da.get(k) != db.get(k))
            .map(|k| {
                format!(
                    "{} {} → {}",
                    page_name(k),
                    da.get(k)
                        .map(|v| page_value(k, v))
                        .unwrap_or_else(|| "none".into()),
                    db.get(k)
                        .map(|v| page_value(k, v))
                        .unwrap_or_else(|| "none".into())
                )
            })
            .collect();
        out.push(Outside {
            key: "page".into(),
            cls: FORMAT,
            severity: COSMETIC,
            action: "mod",
            label: "Page setup changed".into(),
            detail: bits.join("; "),
            location,
            ..Outside::default()
        });
    }
    out
}

fn settings(a: &Document, b: &Document) -> Vec<Outside> {
    if a.settings == b.settings {
        return Vec::new();
    }
    let da: BTreeMap<&str, &str> = a
        .settings
        .iter()
        .map(|(_, k, v)| (k.as_str(), v.as_str()))
        .collect();
    let db: BTreeMap<&str, &str> = b
        .settings
        .iter()
        .map(|(_, k, v)| (k.as_str(), v.as_str()))
        .collect();
    let keys: BTreeSet<&str> = da.keys().chain(db.keys()).copied().collect();
    let shown = |v: Option<&&str>| match v {
        None => "none".to_string(),
        Some(v) => {
            let c = clip(v, 50);
            if c.is_empty() { "yes".into() } else { c }
        }
    };
    let bits: Vec<String> = keys
        .into_iter()
        .filter(|k| da.get(k) != db.get(k))
        .map(|k| {
            format!(
                "{}: {} → {}",
                setting_name(k),
                shown(da.get(k)),
                shown(db.get(k))
            )
        })
        .collect();
    vec![Outside {
        key: "settings".into(),
        cls: FORMAT,
        severity: COSMETIC,
        action: "mod",
        label: "Document settings changed".into(),
        detail: bits.join("; "),
        location: "document settings".into(),
        ..Outside::default()
    }]
}

fn used_styles(doc: &Document) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<String> = doc.styles_used.iter().cloned().collect();
    while let Some(sid) = todo.pop() {
        if !seen.insert(sid.clone()) {
            continue;
        }
        if let Some(d) = doc.style_defs.get(&sid)
            && !d.based.is_empty()
        {
            todo.push(d.based.clone());
        }
    }
    seen
}

fn styles(a: &Document, b: &Document) -> Vec<Outside> {
    let used: BTreeSet<String> = used_styles(a).union(&used_styles(b)).cloned().collect();
    let mut out = Vec::new();
    let mut changed: Vec<String> = used
        .iter()
        .filter(|sid| {
            a.style_defs.get(*sid).map(|d| &d.sig) != b.style_defs.get(*sid).map(|d| &d.sig)
        })
        .map(|sid| {
            b.style_defs
                .get(sid)
                .or(a.style_defs.get(sid))
                .map(|d| d.name.clone())
                .unwrap_or_default()
        })
        .collect();
    changed.sort();
    if !changed.is_empty() {
        let mut detail = changed
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if changed.len() > 8 {
            detail.push_str(&format!(" and {} more", changed.len() - 8));
        }
        out.push(Outside {
            key: "style".into(),
            cls: FORMAT,
            severity: COSMETIC,
            action: "mod",
            label: if changed.len() > 1 {
                "Styles redefined"
            } else {
                "Style redefined"
            }
            .into(),
            detail,
            location: "document styles".into(),
            ..Outside::default()
        });
    }
    for sid in &used {
        if let (Some(da), Some(db)) = (a.style_defs.get(sid), b.style_defs.get(sid))
            && da.hidden != db.hidden
        {
            out.push(Outside {
                key: "hidden".into(),
                cls: FORMAT,
                severity: SUBSTANTIVE,
                action: "mod",
                label: if db.hidden {
                    "Style now hides text"
                } else {
                    "Style no longer hides text"
                }
                .into(),
                detail: db.name.clone(),
                location: "document styles".into(),
                ..Outside::default()
            });
        }
    }
    out
}

fn numbering(a: &Document, b: &Document) -> Vec<Outside> {
    let mut first_b: HashMap<&str, usize> = HashMap::new();
    for blk in &b.blocks {
        if let Some(n) = blk.num_eff.as_deref() {
            first_b.entry(n).or_insert(blk.index);
        }
    }
    let mut order: Vec<&String> = a.nums_used.intersection(&b.nums_used).collect();
    order.sort_by_key(|n| {
        (
            first_b.get(n.as_str()).copied().unwrap_or(usize::MAX),
            (*n).clone(),
        )
    });
    let mut out = Vec::new();
    for nid in order {
        let (da, db) = (a.num_defs.get(nid), b.num_defs.get(nid));
        if da == db {
            continue;
        }
        let number = da.map(|d| &d.1) != db.map(|d| &d.1);
        let mut detail = format!("the definition of list {nid} changed");
        if number {
            detail.push_str(" — it changes the number shown (start, format or text)");
        }
        out.push(Outside {
            key: "numbering".into(),
            cls: FORMAT,
            severity: if number { SUBSTANTIVE } else { COSMETIC },
            action: "mod",
            label: "List numbering redefined".into(),
            detail,
            b: first_b.get(nid.as_str()).copied(),
            location: "document lists".into(),
            ..Outside::default()
        });
    }
    out
}

fn props(a: &Document, b: &Document, ignored: &[String]) -> Vec<Outside> {
    let names: BTreeSet<&String> = a
        .custom_props
        .keys()
        .chain(b.custom_props.keys())
        .filter(|n| !ignored.contains(n))
        .collect();
    let mut out = Vec::new();
    for name in names {
        let (va, vb) = (a.custom_props.get(name), b.custom_props.get(name));
        if va != vb {
            let show = |v: Option<&String>| {
                clip(
                    v.map(String::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("—"),
                    60,
                )
            };
            out.push(Outside {
                key: "property".into(),
                cls: PROPERTY,
                severity: METADATA,
                action: "mod",
                label: "File property changed".into(),
                detail: format!("{name}: {} → {}", show(va), show(vb)),
                before: va.cloned().unwrap_or_default(),
                after: vb.cloned().unwrap_or_default(),
                location: "file properties".into(),
                ..Outside::default()
            });
        }
    }
    out
}

fn parts(a: &Document, b: &Document, ignored_props: &[String]) -> (Vec<Outside>, Vec<String>) {
    let mut out = Vec::new();
    let mut ignored = Vec::new();
    let read: BTreeSet<&String> = a.parts_read.union(&b.parts_read).collect();
    let fallback: BTreeSet<&String> = a.parts_fallback.union(&b.parts_fallback).collect();
    let names: BTreeSet<&String> = a.parts.keys().chain(b.parts.keys()).collect();
    for name in names {
        if a.parts.get(name) == b.parts.get(name) {
            continue;
        }
        if is_ignored(name) {
            ignored.push(name.clone());
        } else if name.ends_with(".rels") || read.contains(name) {
            continue;
        } else if fallback.contains(name) {
            ignored.push(name.clone());
        } else {
            let action = if !a.parts.contains_key(name) {
                "add"
            } else if !b.parts.contains_key(name) {
                "del"
            } else {
                "mod"
            };
            out.push(Outside {
                key: "part".into(),
                cls: STRUCTURE,
                severity: SUBSTANTIVE,
                action,
                label: format!("File part {}", verb(action)),
                detail: format!("{name} — this part is not compared in detail"),
                location: "package".into(),
                ..Outside::default()
            });
        }
    }
    let owners: BTreeSet<&String> = a.links_unread.keys().chain(b.links_unread.keys()).collect();
    let empty = Vec::new();
    for owner in owners {
        let (la, lb) = (
            a.links_unread.get(owner).unwrap_or(&empty),
            b.links_unread.get(owner).unwrap_or(&empty),
        );
        if la == lb {
            continue;
        }
        let action = if la.is_empty() {
            "add"
        } else if lb.is_empty() {
            "del"
        } else {
            "mod"
        };
        let gone: Vec<String> = la
            .iter()
            .filter(|x| !lb.contains(x))
            .map(|x| x.1.clone())
            .collect();
        let new: Vec<String> = lb
            .iter()
            .filter(|x| !la.contains(x))
            .map(|x| x.1.clone())
            .collect();
        let shown: Vec<String> = [clip(&gone.join(", "), 70), clip(&new.join(", "), 70)]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect();
        out.push(Outside {
            key: "link".into(),
            cls: STRUCTURE,
            severity: SUBSTANTIVE,
            action,
            label: format!("External link {}", verb(action)),
            detail: format!("{owner}: {}", shown.join(" → ")),
            before: gone.join("\n"),
            after: new.join("\n"),
            location: "package".into(),
            ..Outside::default()
        });
    }
    for name in ignored_props {
        if a.custom_props.get(name) != b.custom_props.get(name) {
            ignored.push(format!("docProps/custom.xml#{name}"));
        }
    }
    (out, ignored)
}

/// Everything that changed outside paragraph text, and the parts that
/// differ and stay out of the comparison on purpose.
pub fn compare(
    a: &Document,
    b: &Document,
    al: &Alignment,
    ignored_props: &[String],
) -> (Vec<Outside>, Vec<String>) {
    let pairs = al.matched();
    let mut out = Vec::new();
    for &(x, y) in &pairs {
        out.extend(block_extras(&a.blocks[x], &b.blocks[y]));
    }
    out.extend(containers(a, b, &pairs));
    out.extend(tables(a, b, &pairs));
    out.extend(regions(a, b));
    out.extend(pages(a, b));
    out.extend(settings(a, b));
    out.extend(styles(a, b));
    out.extend(numbering(a, b));
    if a.theme_sig != b.theme_sig {
        out.push(Outside {
            key: "theme".into(),
            cls: FORMAT,
            severity: COSMETIC,
            action: "mod",
            label: "Document theme changed".into(),
            detail: "theme colors or fonts".into(),
            location: "document theme".into(),
            ..Outside::default()
        });
    }
    out.extend(props(a, b, ignored_props));
    let (unknown, ignored) = parts(a, b, ignored_props);
    out.extend(unknown);
    (out, ignored)
}
