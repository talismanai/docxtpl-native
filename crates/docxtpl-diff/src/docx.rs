//! Reading a DOCX into the model.
//!
//! Nothing in the file is dropped silently. Each element the parser meets
//! lands in one of three drawers:
//!
//! * modelled: it has a field of its own (text, bold, indent, picture);
//! * noise: what Word rewrites on every save (rsid, proofing marks, the
//!   `_GoBack` bookmark), in closed lists below;
//! * the rest: kept in canonical form in `RunFmt::detail`, `ParaFmt::detail`,
//!   `Block::extras`, `Block::container` or `Document::tables`, and compared
//!   like any other field.
//!
//! The third drawer prevents false negatives: a property the model does not
//! know shows up under its XML name instead of not showing up. The second
//! prevents false positives, which is why it is a closed list. A part only
//! counts as compared if the parser read it, and a relationship only if
//! someone followed it.

use crate::model::{
    Block, Comment, Document, Extra, Image, OFF, ParaFmt, Prop, Revision, RunFmt, StyleDef, Table,
    kind, prop,
};
use crate::numbering;
use crate::xml::{
    self, A, CID, Node, O, R, V, W, W14, W15, WP, attrs, canon, canon0, dropped, find_path, find_w,
    get, int, is, iter_named, joined, kids, ln, nkids, on, sig, wrap, wval,
};
use docxtplrs::package::Package;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

const MAIN: &str = "word/document.xml";
const SETTINGS: &str = "word/settings.xml";

/// Parts that change on every save without the document changing.
const IGNORED: &[&str] = &[
    "docProps/app.xml",
    "docProps/core.xml",
    SETTINGS,
    "word/fontTable.xml",
    "word/webSettings.xml",
    "word/people.xml",
    "word/commentsExtensible.xml",
    "[Content_Types].xml",
];
const IGNORED_PREFIXES: &[&str] = &["customXml/", "docProps/thumbnail"];

pub fn is_ignored(name: &str) -> bool {
    IGNORED.contains(&name) || IGNORED_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Elements that contribute no text and are not walked.
const SKIP: &[&str] = &[
    "pPr",
    "rPr",
    "sectPr",
    "bookmarkEnd",
    "proofErr",
    "lastRenderedPageBreak",
    "sdtPr",
    "sdtEndPr",
    "tblPr",
    "tblGrid",
    "trPr",
    "tcPr",
    "rPrChange",
    "pPrChange",
    "smartTagPr",
    "customXmlPr",
    "Fallback",
    "permStart",
    "permEnd",
];
/// Wrappers that say nothing by themselves.
const TRANSPARENT: &[&str] = &["smartTag", "sdtContent", "AlternateContent", "Choice"];
const RPR_NOISE: &[&str] = &[
    "lang",
    "noProof",
    "rPrChange",
    "bCs",
    "iCs",
    "szCs",
    "cs",
    "rtl",
    "webHidden",
];
const PPR_NOISE: &[&str] = &["rPr", "pPrChange", "cnfStyle", "sectPr"];
const DRAWING_PAIRS: &[(&str, &str)] = &[
    ("docPr", "id"),
    ("docPr", "name"),
    ("docPr", "descr"),
    ("docPr", "title"),
    ("cNvPr", "id"),
    ("cNvPr", "name"),
    ("cNvPr", "descr"),
    ("cNvPr", "title"),
    ("OLEObject", "ShapeID"),
    ("OLEObject", "ObjectID"),
    ("textpath", "string"),
];
const DRAWING_ANY: &[&str] = &["anchorId", "editId"];
const VML_IDS: &[&str] = &["id", "spid", "gfxdata"];
const DRAWING_DROP: &[&str] = &[
    "txbxContent",
    "Fallback",
    "extent",
    "creationId",
    "hlinkClick",
    "hlinkHover",
];
const BLOCK_SKIP: &[&str] = &[
    "sectPr",
    "pPr",
    "tblPr",
    "tblGrid",
    "tblPrEx",
    "trPr",
    "tcPr",
    "sdtPr",
    "sdtEndPr",
    "customXmlPr",
    "bookmarkEnd",
    "proofErr",
    "permStart",
    "permEnd",
    "del",
    "moveFrom",
    "Fallback",
];
const BLOCK_TRANSPARENT: &[&str] = &[
    "sdtContent",
    "ins",
    "moveTo",
    "AlternateContent",
    "Choice",
    "smartTag",
];
/// What a style keeps for Word's style gallery, not for the page.
const STYLE_NOISE: &[&str] = &[
    "rsid",
    "uiPriority",
    "qFormat",
    "semiHidden",
    "unhideWhenUsed",
    "locked",
    "hidden",
    "autoRedefine",
    "personal",
    "personalCompose",
    "personalReply",
    "lang",
    "noProof",
];
const LAYOUT_SETTINGS: &[&str] = &[
    "evenAndOddHeaders",
    "mirrorMargins",
    "gutterAtTop",
    "defaultTabStop",
    "autoHyphenation",
    "hyphenationZone",
    "bookFoldPrinting",
    "bordersDoNotSurroundHeader",
    "bordersDoNotSurroundFooter",
];
/// What `settings.xml` says about the Word that saved the file, not about
/// the document.
const SETTINGS_NOISE: &[&str] = &[
    "rsids",
    "zoom",
    "view",
    "proofState",
    "activeWritingStyle",
    "docId",
    "themeFontLang",
    "decimalSymbol",
    "listSeparator",
    "characterSpacingControl",
    "shapeDefaults",
    "hdrShapeDefaults",
    "stylePaneFormatFilter",
    "stylePaneSortMethod",
    "attachedTemplate",
    "revisionView",
    "removePersonalInformation",
    "removeDateAndTime",
    "hideSpellingErrors",
    "hideGrammaticalErrors",
    "doNotDisplayPageBoundaries",
    "noPunctuationKerning",
    "savePreviewPicture",
    "saveSubsetFonts",
    "embedTrueTypeFonts",
    "embedSystemFonts",
    "saveFormsData",
    "saveInvalidXml",
    "saveXmlDataOnly",
    "saveThroughXslt",
    "useXSLTWhenSaving",
    "showXMLTags",
    "ignoreMixedContent",
    "alwaysShowPlaceholderText",
    "alwaysMergeEmptyNamespace",
    "doNotDemarcateInvalidXml",
    "doNotValidateAgainstSchema",
    "updateFields",
    "smartTagType",
    "schemaLibrary",
    "captions",
    "readModeInkLockDown",
    "chartTrackingRefBased",
    "forceUpgrade",
    "doNotAutoCompressPictures",
    "doNotIncludeSubdocsInStats",
    "doNotEmbedSmartTags",
    "drawingGridHorizontalSpacing",
    "drawingGridVerticalSpacing",
    "displayHorizontalDrawingGridEvery",
    "displayVerticalDrawingGridEvery",
    "doNotUseMarginsForDrawingGridOrigin",
    "drawingGridHorizontalOrigin",
    "drawingGridVerticalOrigin",
    "clickAndTypeStyle",
    "linkStyles",
    "printFormsData",
    "printPostScriptOverText",
    "printFractionalCharacterWidth",
    "printTwoOnOne",
    "summaryLength",
    "docVarsHidden",
];
const LOOK_BITS: &[(&str, u32)] = &[
    ("firstRow", 0x0020),
    ("lastRow", 0x0040),
    ("firstColumn", 0x0080),
    ("lastColumn", 0x0100),
    ("noHBand", 0x0200),
    ("noVBand", 0x0400),
];
const TABLE_DROP: &[&str] = &[
    "cnfStyle",
    "tblLook",
    "ins",
    "del",
    "cellIns",
    "cellDel",
    "cellMerge",
];
const RUN_NOISE: &[&str] = &[
    "rPr",
    "lastRenderedPageBreak",
    "footnoteRef",
    "endnoteRef",
    "annotationRef",
    "separator",
    "continuationSeparator",
    "delText",
    "delInstrText",
    "Fallback",
];
/// Fields whose result Word recomputes on its own.
const VOLATILE: &[&str] = &[
    "DATE",
    "TIME",
    "PRINTDATE",
    "SAVEDATE",
    "PAGE",
    "NUMPAGES",
    "SECTIONPAGES",
    "SECTION",
    "NUMWORDS",
    "NUMCHARS",
    "REVNUM",
    "EDITTIME",
    "FILESIZE",
    "FILENAME",
    "USERNAME",
    "USERINITIALS",
    "USERADDRESS",
];

/// Run toggles: element -> axis.
fn toggle_axis(tag: &str) -> &'static str {
    match tag {
        "b" => "bold",
        "i" => "italic",
        "strike" => "strike",
        "vanish" => "hidden",
        "caps" | "smallCaps" => "caps",
        _ => "underline",
    }
}

fn is_toggle(tag: &str) -> bool {
    matches!(
        tag,
        "b" | "i" | "strike" | "vanish" | "caps" | "smallCaps" | "u"
    )
}

/// Bookmarks Word creates and moves by itself.
fn bookmark_noise(name: &str) -> bool {
    if name == "_GoBack" {
        return true;
    }
    for prefix in ["_Hlk", "_Toc", "_Ref", "OLE_LINK"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
        }
    }
    false
}

/// `_Toc123` and `_Ref123` are renumbered when Word refreshes a table of
/// contents; who points at them changes number with them.
fn auto_target(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let boundary = i == 0 || !crate::text::is_word(c[i - 1]);
        let rest: String = c[i..(i + 4).min(c.len())].iter().collect();
        if boundary && (rest == "_Toc" || rest == "_Ref") {
            let mut j = i + 4;
            while j < c.len() && c[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 4 {
                out.push_str(&rest);
                out.push('…');
                i = j;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// A field code without Word's surrounding spaces or self-renumbered targets.
fn field(instr: Option<&str>) -> String {
    auto_target(&crate::text::collapse(instr.unwrap_or("")))
}

fn volatile(code: &str) -> bool {
    let head = code.split(' ').next().unwrap_or("").to_uppercase();
    !code.is_empty() && VOLATILE.contains(&head.as_str())
}

/// The text of a comment paragraph, with tabs and breaks as in the body.
fn plain(p: Node) -> String {
    let mut out = String::new();
    for r in iter_named(p, W, "r") {
        for child in kids(r) {
            match ln(child) {
                "t" => out.push_str(xml::text(child)),
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                "noBreakHyphen" => out.push('-'),
                _ => {}
            }
        }
    }
    out
}

/// A content control: title, tag and options, without the id and looks.
fn control(pr: Node) -> String {
    canon(pr, &["id", "rPr", "placeholder", "showingPlcHdr"], &[])
}

/// A wrapper by what it says of itself: name, attributes and properties.
fn wrapper(el: Node, noise: &[&str]) -> String {
    let mut bits = vec![ln(el).to_string(), joined(&attrs(el, noise))];
    for child in kids(el) {
        let tag = ln(child);
        if tag.ends_with("Pr") && tag != "rPr" && tag != "pPr" && !dropped(tag) {
            bits.push(format!("{tag}{}", wrap(&canon0(child))));
        }
    }
    bits.retain(|b| !b.is_empty());
    bits.join(" ")
}

fn table_canon(pr: Node, drop: &[&str]) -> String {
    let mut all: Vec<&str> = TABLE_DROP.to_vec();
    all.extend_from_slice(drop);
    let mut out = canon(pr, &all, &[]);
    if let Some(look) = find_w(pr, "tblLook") {
        let mut on_: BTreeSet<&str> = LOOK_BITS
            .iter()
            .filter(|(k, _)| matches!(get(look, W, k), Some("1" | "true" | "on")))
            .map(|(k, _)| *k)
            .collect();
        let bits = u32::from_str_radix(wval(look).unwrap_or("0"), 16).unwrap_or(0);
        on_.extend(
            LOOK_BITS
                .iter()
                .filter(|(_, b)| bits & b != 0)
                .map(|(k, _)| *k),
        );
        out.push_str(&format!(
            " tblLook[{}]",
            on_.into_iter().collect::<Vec<_>>().join(",")
        ));
    }
    out
}

/// Of a list level, only what decides the number shown.
fn number_canon(lvl: Node) -> String {
    let mut bits = vec![
        ln(lvl).to_string(),
        get(lvl, W, "ilvl").unwrap_or("").to_string(),
    ];
    for name in [
        "start",
        "startOverride",
        "numFmt",
        "lvlText",
        "lvlRestart",
        "isLgl",
        "suff",
    ] {
        for el in iter_named(lvl, W, name) {
            bits.push(format!("{name}={}", canon0(el)));
        }
    }
    bits.join(" ")
}

/// Children named `name`, through wrappers, with the content controls that
/// wrap them.
fn through<'a, 'i>(
    el: Node<'a, 'i>,
    name: &str,
    controls: &[String],
    out: &mut Vec<(Node<'a, 'i>, Vec<String>)>,
) {
    for child in kids(el) {
        let tag = ln(child);
        if tag == name {
            out.push((child, controls.to_vec()));
        } else if tag == "sdt" {
            let mut inner = controls.to_vec();
            if let Some(pr) = find_w(child, "sdtPr") {
                inner.push(control(pr));
            }
            through(child, name, &inner, out);
        } else if matches!(
            tag,
            "sdtContent" | "customXml" | "ins" | "moveTo" | "AlternateContent" | "Choice"
        ) {
            through(child, name, controls, out);
        }
    }
}

fn outside_fallback<'a, 'i>(root: Node<'a, 'i>, out: &mut Vec<Node<'a, 'i>>) {
    out.push(root);
    for child in kids(root) {
        if ln(child) != "Fallback" {
            outside_fallback(child, out);
        }
    }
}

fn outermost<'a, 'i>(root: Node<'a, 'i>, name: &str, out: &mut Vec<Node<'a, 'i>>) {
    for child in kids(root) {
        let tag = ln(child);
        if tag == "Fallback" {
            continue;
        }
        if tag == name {
            out.push(child);
        } else {
            outermost(child, name, out);
        }
    }
}

fn in_ns(n: Node, ns: &str) -> bool {
    n.tag_name().namespace() == Some(ns)
}

/// A drawing in canonical form: position, crop, effects, the shape itself;
/// no ids, no relationships, nothing read elsewhere. Shape sizes are kept as
/// fractions of the drawing's extent.
fn drawing_canon(el: Node, extent: Option<(i64, i64)>) -> String {
    let tag = ln(el);
    let vml = in_ns(el, V) || in_ns(el, O);
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for a in el.attributes() {
        if a.namespace() == Some(R) {
            continue;
        }
        let name = a.name();
        if name.starts_with("rsid")
            || DRAWING_ANY.contains(&name)
            || DRAWING_PAIRS.contains(&(tag, name))
            || (vml && VML_IDS.contains(&name))
        {
            continue;
        }
        found.insert(name.to_string(), xml::value(a.value()));
    }
    if let (true, Some((ex, ey))) = (tag == "ext", extent)
        && let (Some(cx), Some(cy)) = (
            int(found.get("cx").map(String::as_str)),
            int(found.get("cy").map(String::as_str)),
        )
    {
        found.insert("cx".into(), format!("{:.4}", cx as f64 / ex as f64));
        found.insert("cy".into(), format!("{:.4}", cy as f64 / ey as f64));
    }
    let head = joined(&found);
    let inner: Vec<String> = kids(el)
        .filter(|c| !DRAWING_DROP.contains(&ln(*c)))
        .map(|c| format!("{}{}", ln(c), wrap(&drawing_canon(c, extent))))
        .collect();
    let inner = inner.join(";");
    let body = if inner.is_empty() {
        String::new()
    } else {
        format!("{{{inner}}}")
    };
    let t = crate::text::strip(xml::text(el)).to_string();
    [head, body, t]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `posixpath.normpath`.
fn normpath(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    match (absolute, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        (false, false) => joined,
    }
}

/// The part a relationship target names, relative to its source part or
/// absolute in the package.
fn resolve(source: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return normpath(abs);
    }
    let dir = source.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    normpath(&if dir.is_empty() {
        target.to_string()
    } else {
        format!("{dir}/{target}")
    })
}

#[derive(Debug, Clone)]
struct Rel {
    target: String,
    external: bool,
    kind: String,
}

/// One child of a `w:sectPr`, read while the body is open.
struct SectChild {
    tag: String,
    kind_type: Option<String>,
    rid: Option<String>,
    attrs: BTreeMap<String, String>,
    nkids: usize,
    canon: String,
}

#[derive(Default, Clone)]
struct StyleInfo {
    based: String,
    rpr: HashMap<String, bool>,
    num: Option<String>,
}

struct Field {
    code: Vec<String>,
    result: bool,
    volatile: bool,
}

/// Reading options that are not about the file.
pub struct ReadOptions<'o> {
    pub heading_prefixes: &'o [String],
    pub comment_identity: Option<&'o crate::CommentIdentity>,
}

struct Notes<'a, 'i> {
    part: String,
    read: bool,
    by_id: HashMap<String, Node<'a, 'i>>,
}

struct Parser<'p, 'a, 'i> {
    pkg: &'p Package,
    opts: &'p ReadOptions<'p>,
    doc: Document,
    main: String,
    ctx: String,
    open: Vec<String>,
    open_frag: Vec<String>,
    frag_done: HashSet<String>,
    para_owner: HashMap<String, usize>,
    tbl_counter: usize,
    digests: HashMap<String, String>,
    pending: Vec<Prop>,
    pending_extras: Vec<Extra>,
    fragment_depth: usize,
    math: usize,
    notes: HashMap<&'static str, Notes<'a, 'i>>,
    sections: Vec<Vec<SectChild>>,
    doc_level: Vec<Prop>,
    rels_cache: HashMap<String, Vec<(String, Rel)>>,
    rels_used: HashSet<(String, String)>,
    fields: Vec<Field>,
    styles: HashMap<String, StyleInfo>,
    default_style: Option<String>,
    defaults_rpr: HashMap<String, bool>,
}

fn read_rels(pkg: &Package, part: &str) -> Vec<(String, Rel)> {
    let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
    let path = if folder.is_empty() {
        format!("_rels/{name}.rels")
    } else {
        format!("{folder}/_rels/{name}.rels")
    };
    let mut out: Vec<(String, Rel)> = Vec::new();
    let Some(raw) = pkg.get(&path) else {
        return out;
    };
    if raw.is_empty() {
        return out;
    }
    let text = xml::source(raw);
    let Ok(tree) = xml::parse(&text) else {
        return out;
    };
    for rel in kids(tree.root_element()) {
        let (Some(rid), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) else {
            continue;
        };
        if rid.is_empty() || target.is_empty() {
            continue;
        }
        let r = Rel {
            target: target.to_string(),
            external: rel.attribute("TargetMode") == Some("External"),
            kind: rel
                .attribute("Type")
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string(),
        };
        if let Some(slot) = out.iter_mut().find(|(id, _)| id == rid) {
            slot.1 = r;
        } else {
            out.push((rid.to_string(), r));
        }
    }
    out
}

fn has_part(pkg: &Package, name: &str) -> bool {
    pkg.contains(name) && !name.ends_with('/')
}

fn main_part(pkg: &Package) -> String {
    for (_, rel) in read_rels(pkg, "") {
        if rel.kind == "officeDocument" && !rel.external {
            let part = resolve("", &rel.target);
            if has_part(pkg, &part) {
                return part;
            }
        }
    }
    MAIN.to_string()
}

fn part_of(
    pkg: &Package,
    main: &str,
    kind: &str,
    default: &str,
) -> (Option<String>, Option<String>) {
    for (rid, rel) in read_rels(pkg, main) {
        if rel.kind == kind && !rel.external {
            let part = resolve(main, &rel.target);
            if has_part(pkg, &part) {
                return (Some(part), Some(rid));
            }
        }
    }
    (has_part(pkg, default).then(|| default.to_string()), None)
}

fn part_source(pkg: &Package, name: &str) -> Option<String> {
    let raw = pkg.get(name)?;
    if raw.is_empty() {
        return None;
    }
    Some(xml::source(raw))
}

/// Read a DOCX package into the model.
pub fn load(bytes: &[u8], name: &str, opts: &ReadOptions) -> Result<Document, String> {
    let pkg =
        Package::from_bytes(bytes).map_err(|e| format!("{name} is not a DOCX package: {e}"))?;
    pkg.verify().map_err(|e| format!("{name}: {e}"))?;
    let main = main_part(&pkg);
    // Notes are read where they are referenced, so their trees stay open
    // while the body is walked.
    let (foot_part, _) = part_of(&pkg, &main, "footnotes", "word/footnotes.xml");
    let (end_part, _) = part_of(&pkg, &main, "endnotes", "word/endnotes.xml");
    let foot_src = foot_part.as_deref().and_then(|p| part_source(&pkg, p));
    let end_src = end_part.as_deref().and_then(|p| part_source(&pkg, p));
    let foot_tree = foot_src
        .as_deref()
        .map(xml::parse)
        .transpose()
        .map_err(|e| format!("{name}: footnotes are not well-formed XML: {e}"))?;
    let end_tree = end_src
        .as_deref()
        .map(xml::parse)
        .transpose()
        .map_err(|e| format!("{name}: endnotes are not well-formed XML: {e}"))?;
    let main_src = part_source(&pkg, &main);
    let main_tree = main_src
        .as_deref()
        .map(xml::parse)
        .transpose()
        .map_err(|e| format!("{name}: {main} is not well-formed XML: {e}"))?;

    let mut p = Parser {
        pkg: &pkg,
        opts,
        doc: Document {
            main_part: main.clone(),
            name: name.to_string(),
            ..Document::default()
        },
        main: main.clone(),
        ctx: main.clone(),
        open: Vec::new(),
        open_frag: Vec::new(),
        frag_done: HashSet::new(),
        para_owner: HashMap::new(),
        tbl_counter: 0,
        digests: HashMap::new(),
        pending: Vec::new(),
        pending_extras: Vec::new(),
        fragment_depth: 0,
        math: 0,
        notes: HashMap::new(),
        sections: Vec::new(),
        doc_level: Vec::new(),
        rels_cache: HashMap::new(),
        rels_used: HashSet::new(),
        fields: Vec::new(),
        styles: HashMap::new(),
        default_style: None,
        defaults_rpr: HashMap::new(),
    };
    for (kind, part, tree) in [
        ("footnote", &foot_part, &foot_tree),
        ("endnote", &end_part, &end_tree),
    ] {
        let mut by_id = HashMap::new();
        if let Some(tree) = tree {
            for n in iter_named(tree.root_element(), W, kind) {
                if let Some(id) = get(n, W, "id") {
                    by_id.insert(id.to_string(), n);
                }
            }
        }
        p.notes.insert(
            kind,
            Notes {
                part: part.clone().unwrap_or_default(),
                read: false,
                by_id,
            },
        );
    }
    p.load_parts();
    p.load_styles()?;
    p.load_custom_props()?;
    p.load_comments()?;
    p.load_comment_ids()?;
    p.load_comments_extended()?;
    p.parse_body(main_tree.as_ref())?;
    p.build_hierarchy();
    p.load_regions()?;
    p.load_settings()?;
    p.load_numbering()?;
    p.load_theme();
    p.finish_parts();
    Ok(p.doc)
}

impl<'p, 'a, 'i> Parser<'p, 'a, 'i> {
    // ---------- parts and relationships ----------

    fn load_parts(&mut self) {
        for name in self.pkg.names() {
            if name.ends_with('/') {
                continue;
            }
            let data = self.pkg.get(name).unwrap_or(&[]);
            let fp = format!("{:08x}-{}", docxtplrs::package::crc32(data), data.len());
            self.doc.parts.insert(name.to_string(), fp);
        }
    }

    /// Parse a part and hand its root to `f`; `read` marks it compared.
    fn with_xml<T>(
        &mut self,
        name: &str,
        read: bool,
        f: impl FnOnce(&mut Self, Option<Node>) -> T,
    ) -> Result<T, String> {
        let Some(src) = part_source(self.pkg, name) else {
            return Ok(f(self, None));
        };
        let tree = xml::parse(&src)
            .map_err(|e| format!("{}: {name} is not well-formed XML: {e}", self.doc.name))?;
        if read {
            self.doc.parts_read.insert(name.to_string());
        }
        Ok(f(self, Some(tree.root_element())))
    }

    fn rels_of(&mut self, part: &str) -> &Vec<(String, Rel)> {
        if !self.rels_cache.contains_key(part) {
            let rels = read_rels(self.pkg, part);
            self.rels_cache.insert(part.to_string(), rels);
        }
        &self.rels_cache[part]
    }

    /// Where an `r:id` of the current part points; following it marks it used.
    fn rel(&mut self, rid: Option<&str>) -> Option<(bool, String)> {
        let ctx = self.ctx.clone();
        let rid = rid.unwrap_or("");
        let hit = self
            .rels_of(&ctx)
            .iter()
            .find(|(id, _)| id == rid)
            .map(|(_, r)| r.clone())?;
        self.rels_used.insert((ctx.clone(), rid.to_string()));
        Some(if hit.external {
            (true, hit.target)
        } else {
            (false, resolve(&ctx, &hit.target))
        })
    }

    /// A relationship's content in comparable form: the address when
    /// external, the part's fingerprint when internal.
    fn identity(&mut self, rid: Option<&str>) -> String {
        match self.rel(rid) {
            None => "missing".into(),
            Some((true, target)) => format!("→ {target}"),
            Some((false, part)) => {
                self.doc.parts_read.insert(part.clone());
                self.doc
                    .parts
                    .get(&part)
                    .cloned()
                    .unwrap_or_else(|| "missing".into())
            }
        }
    }

    /// Parts that only the compatibility copy (`mc:Fallback`) of a drawing
    /// uses stay out of the comparison on purpose, and are listed.
    fn skim_fallback(&mut self, el: Node) {
        for node in el.descendants().filter(|n| n.is_element()) {
            for a in node.attributes() {
                if a.namespace() == Some(R)
                    && let Some((false, part)) = self.rel(Some(a.value()))
                {
                    self.doc.parts_fallback.insert(part);
                }
            }
        }
    }

    fn part_of(&mut self, kind: &str, default: &str) -> Option<String> {
        let (part, rid) = part_of(self.pkg, &self.main, kind, default);
        if let Some(rid) = rid {
            self.rels_used.insert((self.main.clone(), rid));
        }
        part
    }

    fn finish_parts(&mut self) {
        let names: Vec<String> = self.doc.parts.keys().cloned().collect();
        for name in &names {
            if self.doc.parts_read.contains(name)
                || is_ignored(name)
                || name.ends_with(".rels")
                || !name.ends_with(".xml")
            {
                continue;
            }
            if let Some(src) = part_source(self.pkg, name)
                && let Ok(tree) = xml::parse(&src)
            {
                let root = tree.root_element();
                let fp = format!("xml-{}", sig((ln(root), canon0(root))));
                self.doc.parts.insert(name.clone(), fp);
            }
        }
        for name in &names {
            if !name.ends_with(".rels") {
                continue;
            }
            let (folder, base) = name.rsplit_once('/').unwrap_or(("", name));
            let owner = format!(
                "{}{}",
                folder.strip_suffix("_rels").unwrap_or(folder),
                base.strip_suffix(".rels").unwrap_or(base)
            );
            if is_ignored(&owner) {
                continue;
            }
            let rels = self.rels_of(&owner).clone();
            let mut loose: Vec<(String, String)> = rels
                .iter()
                .filter(|(rid, r)| {
                    r.external
                        && !self.rels_used.contains(&(owner.clone(), rid.clone()))
                        && r.kind != "attachedTemplate"
                })
                .map(|(_, r)| (r.kind.clone(), r.target.clone()))
                .collect();
            loose.sort();
            if !loose.is_empty() {
                let key = if owner.is_empty() {
                    "package".to_string()
                } else {
                    owner
                };
                self.doc.links_unread.insert(key, loose);
            }
        }
    }

    // ---------- styles ----------

    fn load_styles(&mut self) -> Result<(), String> {
        let Some(part) = self.part_of("styles", "word/styles.xml") else {
            return Ok(());
        };
        self.with_xml(&part, true, |me, root| {
            let Some(root) = root else { return };
            for st in iter_named(root, W, "style") {
                let Some(sid) = get(st, W, "styleId") else {
                    continue;
                };
                let sid = sid.to_string();
                if let Some(name) = find_w(st, "name") {
                    let v = wval(name)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(&sid)
                        .to_string();
                    me.doc.styles.insert(sid.clone(), v);
                }
                if matches!(get(st, W, "default"), Some("1" | "true" | "on")) {
                    me.doc.styles_used.insert(sid.clone());
                    if get(st, W, "type") == Some("paragraph") {
                        me.default_style = Some(sid.clone());
                    }
                }
                let based = find_w(st, "basedOn")
                    .map(|b| wval(b).unwrap_or("").to_string())
                    .unwrap_or_default();
                let rpr = toggles(find_w(st, "rPr"));
                let num = find_path(st, &["pPr", "numPr", "numId"])
                    .map(|n| wval(n).unwrap_or("").to_string());
                let hidden = rpr.get("vanish").copied().unwrap_or(false);
                me.styles.insert(
                    sid.clone(),
                    StyleInfo {
                        based: based.clone(),
                        rpr,
                        num,
                    },
                );
                me.doc.style_defs.insert(
                    sid.clone(),
                    StyleDef {
                        name: me
                            .doc
                            .styles
                            .get(&sid)
                            .cloned()
                            .unwrap_or_else(|| sid.clone()),
                        based,
                        sig: sig(canon(st, STYLE_NOISE, &[])),
                        hidden,
                    },
                );
            }
            if let Some(defaults) = find_w(root, "docDefaults") {
                me.defaults_rpr = toggles(find_path(defaults, &["rPrDefault", "rPr"]));
                me.doc.style_defs.insert(
                    String::new(),
                    StyleDef {
                        name: "document defaults".into(),
                        based: String::new(),
                        sig: sig(canon(defaults, STYLE_NOISE, &[])),
                        hidden: me.defaults_rpr.get("vanish").copied().unwrap_or(false),
                    },
                );
                me.doc.styles_used.insert(String::new());
            }
        })
    }

    fn chain(&self, sid: Option<&str>) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut cur = sid.map(str::to_string);
        while let Some(s) = cur {
            if s.is_empty() || !seen.insert(s.clone()) {
                break;
            }
            out.push(s.clone());
            cur = self.styles.get(&s).map(|i| i.based.clone());
        }
        out
    }

    fn style_num(&self, sid: Option<&str>) -> Option<String> {
        let start = sid
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.default_style.clone());
        for s in self.chain(start.as_deref()) {
            if let Some(n) = self.styles.get(&s).and_then(|i| i.num.clone()) {
                return Some(n);
            }
        }
        None
    }

    /// Could a style be switching on what this run switches off? In doubt
    /// (style named but undefined, text inside a table) the answer is yes.
    fn may_be_on(&self, tag: &str, blk: &Block, rstyle: Option<&str>) -> bool {
        if blk.in_table() || self.defaults_rpr.get(tag).copied().unwrap_or(false) {
            return true;
        }
        let first = blk
            .style
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| self.default_style.clone());
        for sid in [first.as_deref(), rstyle] {
            let Some(sid) = sid.filter(|s| !s.is_empty()) else {
                continue;
            };
            if !self.styles.contains_key(sid) {
                return true;
            }
            for s in self.chain(Some(sid)) {
                if let Some(&state) = self.styles.get(&s).and_then(|i| i.rpr.get(tag)) {
                    if state {
                        return true;
                    }
                    break;
                }
            }
        }
        false
    }

    // ---------- properties and comments ----------

    fn load_custom_props(&mut self) -> Result<(), String> {
        self.with_xml("docProps/custom.xml", true, |me, root| {
            let Some(root) = root else { return };
            for p in kids(root) {
                if let Some(name) = p.attribute("name").filter(|n| !n.is_empty()) {
                    me.doc
                        .custom_props
                        .insert(name.to_string(), xml::itertext(p));
                }
            }
        })
    }

    fn load_comments(&mut self) -> Result<(), String> {
        let Some(part) = self.part_of("comments", "word/comments.xml") else {
            return Ok(());
        };
        self.with_xml(&part, true, |me, root| {
            let Some(root) = root else { return };
            for c in iter_named(root, W, "comment") {
                let Some(cid) = get(c, W, "id") else { continue };
                let ps: Vec<Node> = iter_named(c, W, "p").collect();
                let paras: Vec<String> = ps.iter().map(|p| plain(*p)).collect();
                let ids: Vec<String> = ps
                    .iter()
                    .filter_map(|p| get(*p, W14, "paraId"))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                let kept: Vec<String> = paras
                    .iter()
                    .filter(|p| !crate::text::is_blank(p))
                    .cloned()
                    .collect();
                let mut cmt = Comment {
                    cid: cid.to_string(),
                    author: get(c, W, "author").unwrap_or("").to_string(),
                    initials: get(c, W, "initials").unwrap_or("").to_string(),
                    date: get(c, W, "date").unwrap_or("").to_string(),
                    paras: if kept.is_empty() { paras } else { kept },
                    para_id: ids.first().cloned(),
                    start_block: -1,
                    end_block: -1,
                    ..Comment::default()
                };
                if let Some(f) = me.opts.comment_identity {
                    cmt.identity = f(&cmt.text());
                }
                let idx = match me.doc.comment_index.get(cid) {
                    Some(&i) => {
                        me.doc.comments[i] = cmt;
                        i
                    }
                    None => {
                        me.doc.comments.push(cmt);
                        me.doc
                            .comment_index
                            .insert(cid.to_string(), me.doc.comments.len() - 1);
                        me.doc.comments.len() - 1
                    }
                };
                for pid in ids {
                    me.para_owner.insert(pid, idx);
                }
            }
        })
    }

    fn load_comment_ids(&mut self) -> Result<(), String> {
        let Some(part) = self.part_of("commentsIds", "word/commentsIds.xml") else {
            return Ok(());
        };
        self.with_xml(&part, true, |me, root| {
            let Some(root) = root else { return };
            for e in kids(root) {
                let (pid, dur) = (get(e, CID, "paraId"), get(e, CID, "durableId"));
                if let (Some(&i), Some(dur)) = (
                    pid.and_then(|p| me.para_owner.get(p)),
                    dur.filter(|d| !d.is_empty()),
                ) {
                    me.doc.comments[i].durable_id = Some(dur.to_string());
                }
            }
        })
    }

    fn load_comments_extended(&mut self) -> Result<(), String> {
        let Some(part) = self.part_of("commentsExtended", "word/commentsExtended.xml") else {
            return Ok(());
        };
        self.with_xml(&part, true, |me, root| {
            let Some(root) = root else { return };
            for e in kids(root) {
                let Some(&i) = get(e, W15, "paraId").and_then(|p| me.para_owner.get(p)) else {
                    continue;
                };
                me.doc.comments[i].done = matches!(get(e, W15, "done"), Some("1" | "true" | "on"));
                if let Some(parent) = get(e, W15, "paraIdParent").filter(|p| !p.is_empty()) {
                    me.doc.comments[i].parent_para_id = Some(parent.to_string());
                    if let Some(&o) = me.para_owner.get(parent)
                        && o != i
                    {
                        me.doc.comments[i].reply_to = Some(me.doc.comments[o].cid.clone());
                    }
                }
            }
        })
    }

    // ---------- outside the body ----------

    fn load_regions(&mut self) -> Result<(), String> {
        self.ctx = self.main.clone();
        let sections = std::mem::take(&mut self.sections);
        for (n0, sect) in sections.iter().enumerate() {
            let n = n0 + 1;
            let suffix = if n > 1 {
                format!(", section {n}")
            } else {
                String::new()
            };
            let mut page: Vec<Prop> = if n == 1 {
                self.doc_level.clone()
            } else {
                Vec::new()
            };
            for child in sect {
                if dropped(&child.tag) {
                    continue;
                }
                if child.tag == "headerReference" || child.tag == "footerReference" {
                    let kind = if child.tag == "headerReference" {
                        kind::HEADER
                    } else {
                        kind::FOOTER
                    };
                    let ty = child.kind_type.clone().unwrap_or_else(|| "default".into());
                    let ty = match ty.as_str() {
                        "default" => "default".to_string(),
                        "first" => "first page".to_string(),
                        "even" => "even pages".to_string(),
                        other => other.to_string(),
                    };
                    let label = format!("{kind} ({ty}){suffix}");
                    let rel = self.rel(child.rid.as_deref());
                    let extra = match rel {
                        Some((false, part)) => {
                            let saved = std::mem::replace(&mut self.ctx, part.clone());
                            let got = self.with_xml(&part, true, |me, root| {
                                root.map(|r| me.fragment(r, Some(&part)))
                            });
                            self.ctx = saved;
                            match got? {
                                Some((text, sig, parts)) => Extra {
                                    sig,
                                    parts,
                                    ..Extra::new(kind, text)
                                },
                                None => Extra::new(kind, format!("({kind} missing)")),
                            }
                        }
                        _ => Extra::new(kind, format!("({kind} missing)")),
                    };
                    match self.doc.regions.iter_mut().find(|(l, _)| *l == label) {
                        Some(slot) => slot.1 = extra,
                        None => self.doc.regions.push((label, extra)),
                    }
                    continue;
                }
                if child.nkids > 0 || child.attrs.is_empty() {
                    page.push(prop("page", &child.tag, child.canon.clone()));
                } else {
                    page.extend(
                        child
                            .attrs
                            .iter()
                            .map(|(k, v)| prop("page", &format!("{}.{k}", child.tag), v.clone())),
                    );
                }
            }
            self.doc.pages.push(page);
        }
        if sections.is_empty() && !self.doc_level.is_empty() {
            self.doc.pages.push(self.doc_level.clone());
        }
        Ok(())
    }

    fn load_settings(&mut self) -> Result<(), String> {
        let Some(part) = self.part_of("settings", SETTINGS) else {
            return Ok(());
        };
        self.with_xml(&part, false, |me, root| {
            let Some(root) = root else { return };
            let mut layout = Vec::new();
            let mut other = Vec::new();
            for child in kids(root) {
                let tag = ln(child);
                if SETTINGS_NOISE.contains(&tag) {
                    continue;
                }
                if tag == "documentProtection" || tag == "writeProtection" {
                    let keep: BTreeMap<String, String> = attrs(child, &[])
                        .into_iter()
                        .filter(|(k, _)| {
                            matches!(
                                k.as_str(),
                                "edit" | "enforcement" | "formatting" | "recommended"
                            )
                        })
                        .collect();
                    layout.push(prop("page", &format!("settings.{tag}"), joined(&keep)));
                } else if LAYOUT_SETTINGS.contains(&tag) {
                    layout.push(prop("page", &format!("settings.{tag}"), canon0(child)));
                } else {
                    other.push(prop("settings", tag, canon0(child)));
                }
            }
            if !layout.is_empty() {
                let first = if me.doc.pages.is_empty() {
                    Vec::new()
                } else {
                    me.doc.pages.remove(0)
                };
                layout.extend(first);
                me.doc.pages.insert(0, layout);
            }
            other.sort();
            me.doc.settings = other;
        })
    }

    fn load_numbering(&mut self) -> Result<(), String> {
        let part = self.part_of("numbering", "word/numbering.xml");
        let Some(part) = part else {
            self.doc.numbers =
                numbering::assign(&self.doc.blocks, &numbering::Numbering::from_root(None));
            return Ok(());
        };
        self.with_xml(&part, true, |me, root| {
            me.doc.numbers =
                numbering::assign(&me.doc.blocks, &numbering::Numbering::from_root(root));
            let Some(root) = root else { return };
            let mut full: HashMap<String, String> = HashMap::new();
            let mut number: HashMap<String, String> = HashMap::new();
            let mut styles: HashMap<String, BTreeSet<String>> = HashMap::new();
            let mut linked: HashMap<String, String> = HashMap::new();
            let mut owner: HashMap<String, String> = HashMap::new();
            for an in iter_named(root, W, "abstractNum") {
                let aid = get(an, W, "abstractNumId").unwrap_or("").to_string();
                full.insert(
                    aid.clone(),
                    canon(an, &["nsid", "tmpl"], &["abstractNumId", "tplc"]),
                );
                number.insert(
                    aid.clone(),
                    iter_named(an, W, "lvl")
                        .map(number_canon)
                        .collect::<Vec<_>>()
                        .join(";"),
                );
                styles.insert(
                    aid.clone(),
                    an.descendants()
                        .filter(|s| s.is_element() && matches!(ln(*s), "rStyle" | "pStyle"))
                        .map(|s| wval(s).unwrap_or("").to_string())
                        .collect(),
                );
                if let Some(link) = find_w(an, "numStyleLink") {
                    linked.insert(aid.clone(), wval(link).unwrap_or("").to_string());
                }
                if let Some(own) = find_w(an, "styleLink") {
                    owner.insert(wval(own).unwrap_or("").to_string(), aid.clone());
                }
            }
            for num in iter_named(root, W, "num") {
                let Some(nid) = get(num, W, "numId") else {
                    continue;
                };
                let aid = find_w(num, "abstractNumId")
                    .map(|r| wval(r).unwrap_or("").to_string())
                    .unwrap_or_default();
                let real = owner
                    .get(linked.get(&aid).map(String::as_str).unwrap_or(""))
                    .cloned()
                    .unwrap_or_else(|| aid.clone());
                let over = canon(num, &["abstractNumId"], &["numId", "durableId"]);
                let get_s =
                    |m: &HashMap<String, String>, k: &str| m.get(k).cloned().unwrap_or_default();
                let overrides: Vec<String> = iter_named(num, W, "lvlOverride")
                    .map(number_canon)
                    .collect();
                me.doc.num_defs.insert(
                    nid.to_string(),
                    (
                        sig((get_s(&full, &aid), get_s(&full, &real), over)),
                        sig((get_s(&number, &real), overrides.join(";"))),
                    ),
                );
                if me.doc.nums_used.contains(nid) {
                    for s in styles.get(&aid).into_iter().chain(styles.get(&real)) {
                        me.doc.styles_used.extend(s.iter().cloned());
                    }
                }
            }
        })
    }

    fn load_theme(&mut self) {
        let names: Vec<String> = self
            .doc
            .parts
            .keys()
            .filter(|n| n.starts_with("word/theme/") && n.ends_with(".xml"))
            .cloned()
            .collect();
        let mut sigs = Vec::new();
        for n in names {
            let Some(src) = part_source(self.pkg, &n) else {
                continue;
            };
            if let Ok(tree) = xml::parse(&src) {
                self.doc.parts_read.insert(n);
                sigs.push(canon0(tree.root_element()));
            }
        }
        self.doc.theme_sig = if sigs.is_empty() {
            String::new()
        } else {
            sig(&sigs)
        };
    }

    // ---------- body ----------

    fn parse_body(&mut self, tree: Option<&'a roxmltree::Document<'i>>) -> Result<(), String> {
        let missing = || format!("{} has no document body (w:body)", self.doc.name);
        let root = tree.map(|t| t.root_element());
        let body = root.and_then(|r| find_w(r, "body"));
        let (Some(root), Some(body)) = (root, body) else {
            return Err(missing());
        };
        self.doc.parts_read.insert(self.main.clone());
        for child in kids(root) {
            if child != body {
                let tag = ln(child);
                self.doc_level.push(prop(
                    "page",
                    &format!("document.{tag}"),
                    crate::text::strip(&format!("{tag} {}", canon0(child))).to_string(),
                ));
            }
        }
        self.walk_blocks(body, None);
        self.flush_pending();
        if let Some(last) = find_w(body, "sectPr") {
            let s = sect_children(last);
            self.sections.push(s);
        }
        Ok(())
    }

    fn pos(blk: &Block) -> usize {
        blk.chars.len()
    }

    fn flush_pending(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        let extras = std::mem::take(&mut self.pending_extras);
        if let Some(last) = self.doc.blocks.last_mut() {
            last.container.extend(pending);
            let at = last.chars.len() as i64;
            last.extras.extend(extras.into_iter().map(|mut e| {
                e.at = at;
                e
            }));
        }
    }

    fn walk_blocks(&mut self, el: Node, table_path: Option<&[usize]>) {
        for child in kids(el) {
            let tag = ln(child);
            if tag == "p" {
                self.parse_paragraph(child, table_path);
            } else if tag == "tbl" {
                self.parse_table(child, table_path);
            } else if tag == "sdt" {
                if let Some(pr) = find_w(child, "sdtPr") {
                    self.pending.push(prop("control", "sdtPr", control(pr)));
                }
                self.walk_blocks(child, table_path);
            } else if tag == "commentRangeStart" {
                self.open_comment(get(child, W, "id"), None);
            } else if tag == "commentRangeEnd" {
                self.close_comment(get(child, W, "id"), None);
            } else if tag == "bookmarkStart" {
                let name = get(child, W, "name").unwrap_or("");
                if !name.is_empty() && !bookmark_noise(name) {
                    self.pending_extras
                        .push(Extra::new(kind::BOOKMARK, name).at(0));
                }
            } else if BLOCK_SKIP.contains(&tag) || dropped(tag) {
                if tag == "Fallback" {
                    self.skim_fallback(child);
                }
            } else if tag == "altChunk" {
                let id = self.identity(get(child, R, "id"));
                self.pending.push(prop("element", "altChunk", id));
            } else if nkids(child) > 0 {
                if !BLOCK_TRANSPARENT.contains(&tag) {
                    self.pending.push(prop("element", tag, wrapper(child, &[])));
                }
                self.walk_blocks(child, table_path);
            } else {
                self.pending.push(prop("element", tag, canon0(child)));
            }
        }
    }

    fn parse_table(&mut self, tbl: Node, table_path: Option<&[usize]>) {
        self.tbl_counter += 1;
        let number = self.tbl_counter;
        let mut base: Vec<usize> = table_path.map(|p| p.to_vec()).unwrap_or_default();
        base.push(number);
        let mut table = Table::default();
        for name in ["tblPr", "tblGrid"] {
            if let Some(pr) = find_w(tbl, name) {
                let c = table_canon(pr, &[]);
                if !c.is_empty() {
                    table.props.push(prop("table", name, c));
                }
                if let Some(style) = find_w(pr, "tblStyle") {
                    self.doc
                        .styles_used
                        .insert(wval(style).unwrap_or("").to_string());
                }
            }
        }
        let mut rows = Vec::new();
        through(tbl, "tr", &[], &mut rows);
        let mut ri = 0;
        for (row, controls) in rows {
            if let Some(trpr) = find_w(row, "trPr")
                && find_w(trpr, "del").is_some()
            {
                continue;
            }
            let mut rp: Vec<Prop> = controls
                .iter()
                .map(|c| prop("control", "sdtPr", c.clone()))
                .collect();
            for name in ["trPr", "tblPrEx"] {
                let Some(pr) = find_w(row, name) else {
                    continue;
                };
                if name == "trPr" && on(find_w(pr, "hidden")) {
                    table.hidden_rows.insert(ri);
                }
                let c = table_canon(pr, &["hidden"]);
                if !c.is_empty() {
                    rp.push(prop("table", name, c));
                }
            }
            if !rp.is_empty() {
                table.rows.insert(ri, rp);
            }
            let mut cells = Vec::new();
            through(row, "tc", &[], &mut cells);
            let mut ci = 0;
            for (cell, controls) in cells {
                let mut cp: Vec<Prop> = controls
                    .iter()
                    .map(|c| prop("control", "sdtPr", c.clone()))
                    .collect();
                let c = find_w(cell, "tcPr")
                    .map(|pr| table_canon(pr, &[]))
                    .unwrap_or_default();
                if !c.is_empty() {
                    cp.push(prop("table", "tcPr", c));
                }
                if !cp.is_empty() {
                    table.cells.insert((ri, ci), cp);
                }
                let mut path = base.clone();
                path.extend([ri, ci]);
                self.walk_blocks(cell, Some(&path));
                ci += 1;
            }
            table.n_cols.insert(ri, ci);
            ri += 1;
        }
        table.n_rows = ri;
        self.doc.tables.insert(number, table);
    }

    fn parse_paragraph(&mut self, p: Node, table_path: Option<&[usize]>) {
        let mut blk = Block {
            index: self.doc.blocks.len(),
            table_path: table_path.map(|t| t.to_vec()),
            para_id: get(p, W14, "paraId").map(str::to_string),
            xml: (self.fragment_depth == 0).then(|| p.range()),
            ..Block::default()
        };
        blk.container = std::mem::take(&mut self.pending);
        blk.extras = std::mem::take(&mut self.pending_extras);
        let ppr = find_w(p, "pPr");
        if let Some(ppr) = ppr {
            if let Some(st) = find_w(ppr, "pStyle") {
                blk.style = wval(st).map(str::to_string);
                let sid = blk.style.clone().unwrap_or_default();
                self.doc.styles_used.insert(sid.clone());
                blk.style_name = self.doc.styles.get(&sid).cloned().or(blk.style.clone());
            }
            if let Some(num) = find_w(ppr, "numPr") {
                blk.num_id = find_w(num, "numId").and_then(|n| wval(n).map(str::to_string));
                blk.num_level = Some(
                    find_w(num, "ilvl")
                        .map(|l| int(wval(l)).unwrap_or(0))
                        .unwrap_or(0),
                );
            }
            if let Some(jc) = find_w(ppr, "jc") {
                blk.align = wval(jc).map(|v| match v {
                    "start" => "left".to_string(),
                    "end" => "right".to_string(),
                    other => other.to_string(),
                });
            }
            if let Some(ol) = find_w(ppr, "outlineLvl") {
                blk.outline_level = Some(int(wval(ol)).unwrap_or(0));
            }
            if let Some(sect) = find_w(ppr, "sectPr")
                && self.fragment_depth == 0
            {
                self.sections.push(sect_children(sect));
            }
        }
        let eff = if blk.num_id.is_some() {
            blk.num_id.clone()
        } else {
            self.style_num(blk.style.as_deref())
        };
        blk.num_eff = eff.filter(|e| !e.is_empty() && e != "0");
        if let Some(n) = &blk.num_eff {
            self.doc.nums_used.insert(n.clone());
        }
        blk.pfmt = self.para_fmt(ppr, &blk);
        blk.is_heading = blk.outline_level.is_some()
            || blk.style_name.as_deref().is_some_and(|n| {
                let n = n.to_lowercase();
                self.opts
                    .heading_prefixes
                    .iter()
                    .any(|p| n.starts_with(&p.to_lowercase()))
            });
        self.walk_inline(p, &mut blk);
        self.doc.blocks.push(blk);
    }

    fn para_fmt(&self, ppr: Option<Node>, blk: &Block) -> ParaFmt {
        let base = ParaFmt {
            style: blk.style.clone(),
            align: blk.align.clone(),
            num_id: blk.num_id.clone(),
            num_level: blk.num_level,
            ..ParaFmt::default()
        };
        let Some(ppr) = ppr else { return base };
        let ind = find_w(ppr, "ind");
        let sp = find_w(ppr, "spacing");
        let mut tabs = Vec::new();
        if let Some(stops) = find_w(ppr, "tabs") {
            for t in kids(stops) {
                let Some(pos) = get(t, W, "pos") else {
                    continue;
                };
                let pos = int(Some(pos))
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| pos.to_string());
                tabs.push((
                    get(t, W, "val")
                        .filter(|v| !v.is_empty())
                        .unwrap_or("left")
                        .to_string(),
                    pos,
                    get(t, W, "leader").unwrap_or("").to_string(),
                ));
            }
        }
        tabs.sort();
        let mut detail: Vec<Prop> = Vec::new();
        for child in kids(ppr) {
            let tag = ln(child);
            if PPR_NOISE.contains(&tag)
                || matches!(tag, "pStyle" | "numPr" | "jc" | "tabs")
                || dropped(tag)
            {
                continue;
            }
            if tag == "ind" {
                let known = ["left", "start", "right", "end", "firstLine", "hanging"];
                detail.extend(
                    attrs(child, &known)
                        .into_iter()
                        .map(|(k, v)| prop("indentation", &format!("ind.{k}"), v)),
                );
            } else if tag == "spacing" {
                let known = ["before", "after", "line", "lineRule"];
                detail.extend(
                    attrs(child, &known)
                        .into_iter()
                        .map(|(k, v)| prop("spacing", &format!("spacing.{k}"), v)),
                );
            } else {
                detail.push(prop("paragraph_format", tag, canon0(child)));
            }
        }
        detail.extend(self.mark(find_w(ppr, "rPr"), blk));
        let mut measure =
            |el: Option<Node>, axis: &str, prefix: &str, names: &[&str]| -> Option<i64> {
                let el = el?;
                for n in names {
                    let Some(raw) = get(el, W, n) else { continue };
                    let v = int(Some(raw));
                    if v.is_none() {
                        detail.push(prop(axis, &format!("{prefix}.{n}"), raw));
                    }
                    return v;
                }
                None
            };
        let ind_left = measure(ind, "indentation", "ind", &["left", "start"]);
        let ind_right = measure(ind, "indentation", "ind", &["right", "end"]);
        let ind_first = measure(ind, "indentation", "ind", &["firstLine"]);
        let ind_hanging = measure(ind, "indentation", "ind", &["hanging"]);
        let sp_before = measure(sp, "spacing", "spacing", &["before"]);
        let sp_after = measure(sp, "spacing", "spacing", &["after"]);
        let sp_line = measure(sp, "spacing", "spacing", &["line"]);
        detail.sort();
        ParaFmt {
            ind_left,
            ind_right,
            ind_first,
            ind_hanging,
            sp_before,
            sp_after,
            sp_line,
            sp_rule: sp.and_then(|s| get(s, W, "lineRule")).map(str::to_string),
            tabs,
            detail,
            ..base
        }
    }

    /// The paragraph mark's formatting where it shows: a list item's number,
    /// and a hidden mark (which merges the paragraph with the next).
    fn mark(&self, rpr: Option<Node>, blk: &Block) -> Vec<Prop> {
        let Some(rpr) = rpr else { return Vec::new() };
        let mut out = Vec::new();
        if on(find_w(rpr, "vanish")) {
            out.push(prop("hidden", "hidden paragraph mark", ""));
        }
        if blk.num_eff.is_some() {
            for child in kids(rpr) {
                let tag = ln(child);
                if RPR_NOISE.contains(&tag)
                    || matches!(tag, "vanish" | "ins" | "del" | "moveFrom" | "moveTo")
                {
                    continue;
                }
                out.push(prop(
                    "paragraph_format",
                    &format!("mark.{tag}"),
                    canon0(child),
                ));
            }
        }
        out
    }

    // ---------- inline ----------

    fn walk_inline(&mut self, el: Node, blk: &mut Block) {
        for child in kids(el) {
            let tag = ln(child);
            let at = Self::pos(blk);
            if SKIP.contains(&tag) || dropped(tag) {
                if tag == "Fallback" {
                    self.skim_fallback(child);
                }
                continue;
            }
            match tag {
                "commentRangeStart" => self.open_comment(get(child, W, "id"), Some(blk)),
                "commentRangeEnd" => self.close_comment(get(child, W, "id"), Some(blk)),
                "r" => self.parse_run(child, blk),
                "del" | "moveFrom" => {
                    self.note_revision(child, blk, if tag == "del" { "del" } else { "move" })
                }
                "ins" => {
                    self.note_revision(child, blk, "ins");
                    self.walk_inline(child, blk);
                }
                "moveTo" => {
                    self.note_revision(child, blk, "move");
                    self.walk_inline(child, blk);
                }
                "bookmarkStart" => {
                    let name = get(child, W, "name").unwrap_or("");
                    if !name.is_empty() && !bookmark_noise(name) {
                        blk.extras.push(Extra::new(kind::BOOKMARK, name).at(at));
                    }
                }
                "hyperlink" => {
                    let slot = blk.extras.len();
                    self.walk_inline(child, blk);
                    let target = self.link(child);
                    let mut e = Extra::new(kind::LINK, target).at(at);
                    e.end = Self::pos(blk) as i64;
                    blk.extras.insert(slot, e);
                    let opts = attrs(child, &["id", "anchor", "history"]);
                    if !opts.is_empty() {
                        blk.extras.insert(
                            slot + 1,
                            Extra::new(kind::LINK_ATTRIBUTE, joined(&opts)).at(at),
                        );
                    }
                }
                "fldSimple" => {
                    let code = field(get(child, W, "instr"));
                    blk.extras
                        .push(Extra::new(kind::FIELD, code.clone()).at(at));
                    if !attrs(child, &["instr", "dirty"]).is_empty() {
                        blk.extras.push(
                            Extra::new(kind::ELEMENT, wrapper(child, &["instr", "dirty"])).at(at),
                        );
                    }
                    self.fields.push(Field {
                        code: Vec::new(),
                        result: true,
                        volatile: volatile(&code),
                    });
                    self.walk_inline(child, blk);
                    self.fields.pop();
                }
                "sdt" => {
                    if let Some(pr) = find_w(child, "sdtPr") {
                        blk.extras
                            .push(Extra::new(kind::CONTENT_CONTROL, control(pr)).at(at));
                    }
                    self.walk_inline(child, blk);
                }
                "oMath" | "oMathPara" => {
                    if self.math == 0 {
                        blk.extras
                            .push(Extra::new(kind::EQUATION, canon0(child)).at(at));
                    }
                    self.math += 1;
                    self.walk_inline(child, blk);
                    self.math -= 1;
                }
                _ if TRANSPARENT.contains(&tag) => self.walk_inline(child, blk),
                _ if nkids(child) > 0 => {
                    if self.math == 0 {
                        blk.extras
                            .push(Extra::new(kind::ELEMENT, wrapper(child, &[])).at(at));
                    }
                    self.walk_inline(child, blk);
                }
                _ => {
                    if self.math == 0 {
                        blk.extras.push(
                            Extra::new(
                                kind::ELEMENT,
                                crate::text::strip(&format!("{tag} {}", canon0(child))).to_string(),
                            )
                            .at(at),
                        );
                    }
                }
            }
        }
    }

    fn link(&mut self, el: Node) -> String {
        let target = self.rel(get(el, R, "id")).map(|r| r.1).unwrap_or_default();
        match get(el, W, "anchor").filter(|a| !a.is_empty()) {
            Some(anchor) => format!("{target}#{}", auto_target(anchor)),
            None => target,
        }
    }

    /// (formatting, the toggles the run switches off on purpose).
    fn run_fmt(&mut self, rpr: Option<Node>) -> (RunFmt, Vec<String>) {
        let mut f = RunFmt::default();
        let mut offs = Vec::new();
        let Some(rpr) = rpr else { return (f, offs) };
        let mut detail: Vec<Prop> = Vec::new();
        for child in kids(rpr) {
            let tag = ln(child);
            if RPR_NOISE.contains(&tag) || dropped(tag) {
                continue;
            }
            let val = wval(child);
            match tag {
                "b" | "i" | "strike" | "vanish" => {
                    if on(Some(child)) {
                        match tag {
                            "b" => f.bold = true,
                            "i" => f.italic = true,
                            "strike" => f.strike = true,
                            _ => f.hidden = true,
                        }
                    } else {
                        offs.push(tag.to_string());
                    }
                }
                "smallCaps" | "caps" => {
                    if on(Some(child)) {
                        f.caps = Some(
                            if tag == "smallCaps" {
                                "small caps"
                            } else {
                                "all caps"
                            }
                            .into(),
                        );
                    } else {
                        offs.push(tag.to_string());
                    }
                }
                "u" => {
                    match val {
                        None | Some("none") => offs.push(tag.to_string()),
                        Some(v) => f.underline = Some(v.to_string()),
                    }
                    detail.extend(
                        attrs(child, &["val"])
                            .into_iter()
                            .map(|(k, v)| prop("underline", &k, v)),
                    );
                }
                "color" => {
                    f.color = val.map(|v| {
                        if v.is_empty() {
                            String::new()
                        } else {
                            xml::value(v)
                        }
                    });
                    detail.extend(
                        attrs(child, &["val"])
                            .into_iter()
                            .map(|(k, v)| prop("color", &k, v)),
                    );
                }
                "sz" => f.size = val.map(str::to_string),
                "highlight" => f.highlight = val.map(str::to_string),
                "vertAlign" => f.vert = val.map(str::to_string),
                "rStyle" => {
                    f.style = val.map(str::to_string);
                    self.doc.styles_used.insert(val.unwrap_or("").to_string());
                }
                "rFonts" => {
                    f.font = get(child, W, "ascii").map(str::to_string);
                    detail.extend(
                        attrs(child, &["ascii", "hint"])
                            .into_iter()
                            .map(|(k, v)| prop("font", &k, v)),
                    );
                }
                _ => detail.push(prop("other_format", tag, canon0(child))),
            }
        }
        detail.sort();
        f.detail = detail;
        (f, offs)
    }

    fn effective(&self, mut fmt: RunFmt, offs: &[String], blk: &Block) -> RunFmt {
        let keep: Vec<Prop> = offs
            .iter()
            .filter(|t| self.may_be_on(t, blk, fmt.style.as_deref()))
            .map(|t| prop(toggle_axis(t), t, OFF))
            .collect();
        if !keep.is_empty() {
            fmt.detail.extend(keep);
            fmt.detail.sort();
        }
        fmt
    }

    fn parse_run(&mut self, r: Node, blk: &mut Block) {
        let (fmt, offs) = self.run_fmt(find_w(r, "rPr"));
        let fmt = Rc::new(self.effective(fmt, &offs, blk));
        for child in kids(r) {
            let tag = ln(child);
            let at = Self::pos(blk);
            if self.fragment_depth == 0
                && self.math == 0
                && matches!(tag, "t" | "tab" | "br" | "cr" | "noBreakHyphen")
            {
                let text = match tag {
                    "t" => xml::text(child),
                    "tab" => "\t",
                    "noBreakHyphen" => "-",
                    _ => "\n",
                };
                let len = text.chars().count();
                if len > 0 {
                    blk.pieces.push(crate::model::Piece {
                        start: at,
                        len,
                        run: r.range(),
                        child: child.range(),
                        editable: is(r, W, "r"),
                    });
                }
            }
            match tag {
                "t" => self.add_text(blk, xml::text(child), &fmt),
                "tab" => self.add_text(blk, "\t", &fmt),
                "br" | "cr" => {
                    self.add_text(blk, "\n", &fmt);
                    match get(child, W, "type") {
                        Some("page") => blk
                            .extras
                            .push(Extra::new(kind::BREAK, "page").at(Self::pos(blk))),
                        Some("column") => blk
                            .extras
                            .push(Extra::new(kind::BREAK, "column").at(Self::pos(blk))),
                        _ => {}
                    }
                }
                "noBreakHyphen" => self.add_text(blk, "-", &fmt),
                "drawing" | "pict" | "object" => self.drawing(blk, child),
                "commentReference" => self.point_anchor(get(child, W, "id"), blk),
                "footnoteReference" => self.note(blk, "footnote", get(child, W, "id")),
                "endnoteReference" => self.note(blk, "endnote", get(child, W, "id")),
                "fldChar" => self.fld_char(child, blk),
                "instrText" => {
                    let t = xml::text(child).to_string();
                    match self.fields.last_mut() {
                        Some(f) if !f.result => f.code.push(t),
                        _ => blk
                            .extras
                            .push(Extra::new(kind::FIELD, field(Some(&t))).at(at)),
                    }
                }
                "sym" => blk.extras.push(
                    Extra::new(
                        kind::SYMBOL,
                        format!(
                            "{} {}",
                            get(child, W, "font").unwrap_or(""),
                            get(child, W, "char").unwrap_or("")
                        ),
                    )
                    .at(at),
                ),
                "AlternateContent" | "Choice" if nkids(child) > 0 => self.parse_run(child, blk),
                _ if RUN_NOISE.contains(&tag) || dropped(tag) => {
                    if tag == "Fallback" {
                        self.skim_fallback(child);
                    }
                }
                _ => {
                    if self.math == 0 {
                        blk.extras.push(
                            Extra::new(
                                kind::ELEMENT,
                                crate::text::strip(&format!("{tag} {}", canon0(child))).to_string(),
                            )
                            .at(at),
                        );
                    }
                }
            }
        }
    }

    fn fld_char(&mut self, el: Node, blk: &mut Block) {
        let at = Self::pos(blk);
        if nkids(el) > 0 {
            let ff = find_w(el, "ffData").unwrap_or(el);
            blk.extras
                .push(Extra::new(kind::FORM_FIELD, canon0(ff)).at(at));
        }
        match get(el, W, "fldCharType") {
            Some("begin") => self.fields.push(Field {
                code: Vec::new(),
                result: false,
                volatile: false,
            }),
            Some("separate") => {
                if let Some(mut top) = self.fields.pop() {
                    self.flush_field(&mut top, blk);
                    self.fields.push(top);
                }
            }
            Some("end") => {
                if let Some(mut top) = self.fields.pop()
                    && !top.result
                {
                    self.flush_field(&mut top, blk);
                }
            }
            _ => {}
        }
    }

    fn flush_field(&mut self, fld: &mut Field, blk: &mut Block) {
        let code = field(Some(&fld.code.concat()));
        fld.result = true;
        fld.volatile = volatile(&code);
        if !code.is_empty() {
            blk.extras
                .push(Extra::new(kind::FIELD, code).at(Self::pos(blk)));
        }
    }

    fn add_text(&mut self, blk: &mut Block, text: &str, fmt: &Rc<RunFmt>) {
        if text.is_empty() {
            return;
        }
        let n = text.chars().count();
        if self.fields.iter().any(|f| f.result && f.volatile) {
            let start = Self::pos(blk);
            match blk.volatile.last_mut() {
                Some(last) if last.1 == start => last.1 = start + n,
                _ => blk.volatile.push((start, start + n)),
            }
        }
        blk.add_text(text, fmt);
        let open = if self.fragment_depth > 0 {
            &self.open_frag
        } else {
            &self.open
        };
        for cid in open {
            if let Some(&i) = self.doc.comment_index.get(cid) {
                self.doc.comments[i].anchor_text.push_str(text);
            }
        }
    }

    fn drawing(&mut self, blk: &mut Block, el: Node) {
        let group = 1 + blk.extras.iter().map(|e| e.group).max().unwrap_or(0);
        let at = Self::pos(blk) as i64;
        let mut added: Vec<Extra> = Vec::new();
        let mut add = |k: &'static str, value: String, sig: String, parts: Vec<Extra>| {
            added.push(Extra {
                kind: k,
                value,
                sig,
                parts,
                at,
                end: -1,
                group,
            });
        };
        let mut nodes = Vec::new();
        outside_fallback(el, &mut nodes);
        let has_blip = nodes.iter().any(|n| is(*n, A, "blip"));
        let mut main: Vec<String> = Vec::new();
        let mut content: Vec<String> = Vec::new();
        let mut links: Vec<String> = Vec::new();
        for node in &nodes {
            let tag = ln(*node);
            if tag == "blip" || (tag == "imagedata" && !has_blip) {
                let rid = ["embed", "id", "link", "pict", "href"]
                    .iter()
                    .filter_map(|n| get(*node, R, n))
                    .find(|v| !v.is_empty());
                if let Some(rid) = rid {
                    main.push(rid.to_string());
                }
                continue;
            }
            for a in node.attributes() {
                if a.namespace() != Some(R) {
                    continue;
                }
                if tag == "hlinkClick" || tag == "hlinkHover" {
                    links.push(a.value().to_string());
                } else if tag == "OLEObject" {
                    let id = self.identity(Some(a.value()));
                    add(kind::EMBEDDED_OBJECT, id, String::new(), Vec::new());
                } else {
                    content.push(self.identity(Some(a.value())));
                }
            }
        }
        for rid in main {
            let mut im = self.image(&rid);
            im.group = group;
            blk.images.push(im);
        }
        let mut extent = None;
        for ext in iter_named(el, WP, "extent") {
            let (cx, cy) = (int(ext.attribute("cx")), int(ext.attribute("cy")));
            if let (Some(cx), Some(cy)) = (cx.filter(|v| *v != 0), cy.filter(|v| *v != 0)) {
                extent = extent.or(Some((cx, cy)));
                add(
                    kind::IMAGE_SIZE,
                    format!(
                        "{:.2} × {:.2} cm",
                        cx as f64 / 360000.0,
                        cy as f64 / 360000.0
                    ),
                    String::new(),
                    Vec::new(),
                );
            }
        }
        for pr in iter_named(el, WP, "docPr") {
            if let Some(d) = pr.attribute("descr").filter(|d| !d.is_empty()) {
                add(
                    kind::IMAGE_ALT_TEXT,
                    d.to_string(),
                    String::new(),
                    Vec::new(),
                );
            }
            if let Some(t) = pr.attribute("title").filter(|d| !d.is_empty()) {
                add(kind::IMAGE_TITLE, t.to_string(), String::new(), Vec::new());
            }
        }
        let mut seen = HashSet::new();
        for rid in links {
            let target = self
                .rel(Some(rid.as_str()))
                .map(|r| r.1)
                .unwrap_or_default();
            if !target.is_empty() && seen.insert(target.clone()) {
                add(kind::LINK, target, String::new(), Vec::new());
            }
        }
        let mut boxes = Vec::new();
        outermost(el, "txbxContent", &mut boxes);
        for b in boxes {
            let (text, sig_, parts) = self.fragment(b, None);
            add(kind::TEXT_BOX, text, sig_, parts);
        }
        for node in &nodes {
            if ln(*node) == "textpath"
                && let Some(s) = node.attribute("string").filter(|s| !s.is_empty())
            {
                add(kind::TEXT_BOX, s.to_string(), String::new(), Vec::new());
            }
        }
        if !content.is_empty() {
            add(
                kind::DRAWING_CONTENT,
                content.join(" | "),
                String::new(),
                Vec::new(),
            );
        }
        add(
            kind::DRAWING,
            sig(drawing_canon(el, extent)),
            String::new(),
            Vec::new(),
        );
        blk.extras.extend(added);
    }

    fn image(&mut self, rid: &str) -> Image {
        match self.rel(Some(rid)) {
            None => Image {
                rel_id: rid.into(),
                digest: "missing:".into(),
                part: String::new(),
                group: 0,
            },
            Some((true, url)) => Image {
                rel_id: rid.into(),
                digest: format!(
                    "ext:{}",
                    &docxtplrs::package::sha1_hex(url.as_bytes())[..20]
                ),
                part: String::new(),
                group: 0,
            },
            Some((false, part)) => {
                if !self.digests.contains_key(&part) {
                    let d = match self.pkg.get(&part).filter(|d| !d.is_empty()) {
                        Some(data) => docxtplrs::package::sha1_hex(data),
                        None => format!("missing:{part}"),
                    };
                    self.digests.insert(part.clone(), d);
                }
                self.doc.parts_read.insert(part.clone());
                Image {
                    rel_id: rid.into(),
                    digest: self.digests[&part].clone(),
                    part,
                    group: 0,
                }
            }
        }
    }

    // ---------- fragments: note, header, footer, text box ----------

    /// (text, formatting signature, what it carries) of content outside the
    /// body, read with the same paragraph reader.
    fn fragment(&mut self, el: Node, part: Option<&str>) -> (String, String, Vec<Extra>) {
        let saved_blocks = std::mem::take(&mut self.doc.blocks);
        let saved_ctx = self.ctx.clone();
        let saved_pending = std::mem::take(&mut self.pending);
        let saved_extras = std::mem::take(&mut self.pending_extras);
        let saved_counter = std::mem::replace(&mut self.tbl_counter, 0);
        let saved_tables = std::mem::take(&mut self.doc.tables);
        let saved_fields = std::mem::take(&mut self.fields);
        let saved_math = std::mem::replace(&mut self.math, 0);
        if let Some(part) = part {
            self.ctx = part.to_string();
        }
        self.fragment_depth += 1;
        self.walk_blocks(el, None);
        self.flush_pending();
        self.fragment_depth -= 1;
        let blocks = std::mem::replace(&mut self.doc.blocks, saved_blocks);
        let tables = std::mem::replace(&mut self.doc.tables, saved_tables);
        self.ctx = saved_ctx;
        self.pending = saved_pending;
        self.pending_extras = saved_extras;
        self.tbl_counter = saved_counter;
        self.fields = saved_fields;
        self.math = saved_math;

        let mut lines: Vec<String> = Vec::new();
        let mut parts: Vec<Extra> = Vec::new();
        let mut offset = 0;
        for b in &blocks {
            lines.push(b.text.clone());
            lines.extend(
                b.extras
                    .iter()
                    .filter(|e| e.kind == kind::TEXT_BOX)
                    .map(|e| e.value.clone()),
            );
            parts.extend(b.images.iter().map(|i| Extra {
                group: if i.group > 0 { offset + i.group } else { 0 },
                ..Extra::new(kind::IMAGE, i.digest.clone())
            }));
            parts.extend(b.extras.iter().map(|e| Extra {
                at: -1,
                end: -1,
                group: if e.group > 0 { offset + e.group } else { 0 },
                ..e.clone()
            }));
            offset += b.extras.iter().map(|e| e.group).max().unwrap_or(0);
        }
        let text = crate::text::strip(
            &lines
                .iter()
                .filter(|x| !crate::text::is_blank(x))
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .to_string();
        let body: Vec<_> = blocks
            .iter()
            .map(|b| {
                (
                    &b.pfmt,
                    &b.container,
                    b.runs
                        .iter()
                        .map(|r| (&r.text, &*r.fmt))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let tabs: Vec<_> = tables
            .iter()
            .map(|(n, t)| (n, &t.props, &t.rows, &t.cells, &t.hidden_rows))
            .collect();
        (text, sig((body, tabs)), parts)
    }

    fn note(&mut self, blk: &mut Block, kind_: &'static str, nid: Option<&str>) {
        let label = if kind_ == "footnote" {
            kind::FOOTNOTE
        } else {
            kind::ENDNOTE
        };
        let at = Self::pos(blk);
        let (node, part) = {
            let Some(notes) = self.notes.get_mut(kind_) else {
                return;
            };
            if !notes.read && !notes.part.is_empty() {
                notes.read = true;
                let p = notes.part.clone();
                self.doc.parts_read.insert(p);
            }
            let notes = &self.notes[kind_];
            (
                nid.and_then(|n| notes.by_id.get(n).copied()),
                notes.part.clone(),
            )
        };
        let Some(node) = node else {
            blk.extras.push(
                Extra::new(label, format!("(note {} missing)", nid.unwrap_or("None"))).at(at),
            );
            return;
        };
        let (text, sig_, parts) = self.fragment(node, Some(&part));
        blk.extras.push(Extra {
            sig: sig_,
            parts,
            ..Extra::new(label, text).at(at)
        });
    }

    // ---------- comments ----------

    fn open_comment(&mut self, cid: Option<&str>, blk: Option<&Block>) {
        let cid = cid.unwrap_or("").to_string();
        let Some(&i) = self.doc.comment_index.get(&cid) else {
            return;
        };
        if self.fragment_depth > 0 {
            if self.doc.comments[i].start_block < 0
                && !self.frag_done.contains(&cid)
                && !self.open_frag.contains(&cid)
            {
                self.doc.comments[i].anchor_text.clear();
                self.open_frag.push(cid);
            }
            return;
        }
        if self.open.contains(&cid) {
            return;
        }
        let c = &mut self.doc.comments[i];
        c.start_block = blk.map(|b| b.index).unwrap_or(self.doc.blocks.len()) as i64;
        c.start_char = blk.map(Self::pos).unwrap_or(0);
        c.anchor_text.clear();
        self.open.push(cid);
    }

    fn close_comment(&mut self, cid: Option<&str>, blk: Option<&Block>) {
        let cid = cid.unwrap_or("").to_string();
        if self.fragment_depth > 0 {
            if let Some(k) = self.open_frag.iter().position(|c| *c == cid) {
                self.open_frag.remove(k);
                self.frag_done.insert(cid);
            }
            return;
        }
        let Some(k) = self.open.iter().position(|c| *c == cid) else {
            return;
        };
        self.open.remove(k);
        let n = self.doc.blocks.len();
        let Some(&i) = self.doc.comment_index.get(&cid) else {
            return;
        };
        let c = &mut self.doc.comments[i];
        c.end_block = blk.map(|b| b.index).unwrap_or(n.saturating_sub(1)) as i64;
        c.end_char = blk.map(Self::pos).unwrap_or(0);
    }

    fn note_revision(&mut self, el: Node, blk: &mut Block, kind_: &'static str) {
        self.doc.has_revisions = true;
        blk.has_revisions = true;
        let text: String = el
            .descendants()
            .filter(|t| t.is_element() && matches!(ln(*t), "t" | "delText"))
            .map(xml::text)
            .collect();
        blk.revisions.push(Revision {
            kind: kind_,
            author: get(el, W, "author").unwrap_or("").to_string(),
            date: get(el, W, "date").unwrap_or("").to_string(),
            text,
        });
    }

    fn point_anchor(&mut self, cid: Option<&str>, blk: &Block) {
        if self.fragment_depth > 0 {
            return;
        }
        let cid = cid.unwrap_or("");
        let Some(&i) = self.doc.comment_index.get(cid) else {
            return;
        };
        if self.doc.comments[i].start_block < 0 && !self.frag_done.contains(cid) {
            let c = &mut self.doc.comments[i];
            c.start_block = blk.index as i64;
            c.end_block = blk.index as i64;
            c.start_char = Self::pos(blk);
            c.end_char = Self::pos(blk);
            c.orphan = true;
        }
    }

    /// Parent = the smallest anchor that strictly contains the child's.
    fn build_hierarchy(&mut self) {
        let cs: Vec<usize> = (0..self.doc.comments.len())
            .filter(|&i| self.doc.comments[i].start_block >= 0)
            .collect();
        let span = |c: &Comment| {
            (
                (c.start_block, c.start_char as i64),
                (c.end_block, c.end_char as i64),
            )
        };
        let mut links = Vec::new();
        for &child in &cs {
            let (lo, hi) = span(&self.doc.comments[child]);
            let mut best: Option<(usize, (i64, i64))> = None;
            for &cand in &cs {
                if cand == child {
                    continue;
                }
                let (clo, chi) = span(&self.doc.comments[cand]);
                if clo <= lo && hi <= chi && (clo, chi) != (lo, hi) {
                    let size = (chi.0 - clo.0, chi.1 - clo.1);
                    if best.is_none_or(|(_, s)| size < s) {
                        best = Some((cand, size));
                    }
                }
            }
            if let Some((b, _)) = best {
                links.push((child, b));
            }
        }
        for (child, parent) in links {
            let pcid = self.doc.comments[parent].cid.clone();
            let ccid = self.doc.comments[child].cid.clone();
            self.doc.comments[child].parent = Some(pcid);
            self.doc.comments[parent].children.push(ccid);
        }
    }
}

fn toggles(rpr: Option<Node>) -> HashMap<String, bool> {
    let mut out = HashMap::new();
    let Some(rpr) = rpr else { return out };
    for child in kids(rpr) {
        let tag = ln(child);
        if tag == "u" {
            out.insert(tag.to_string(), !matches!(wval(child), None | Some("none")));
        } else if is_toggle(tag) {
            out.insert(tag.to_string(), on(Some(child)));
        }
    }
    out
}

fn sect_children(sect: Node) -> Vec<SectChild> {
    kids(sect)
        .map(|c| SectChild {
            tag: ln(c).to_string(),
            kind_type: get(c, W, "type").map(str::to_string),
            rid: get(c, R, "id").map(str::to_string),
            attrs: attrs(c, &[]),
            nkids: nkids(c),
            canon: canon0(c),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(
            resolve("word/document.xml", "media/a.png"),
            "word/media/a.png"
        );
        assert_eq!(
            resolve("word/document.xml", "../customXml/x.xml"),
            "customXml/x.xml"
        );
        assert_eq!(
            resolve("word/document.xml", "/word/media/a.png"),
            "word/media/a.png"
        );
        assert_eq!(resolve("", "word/document.xml"), "word/document.xml");
        assert!(bookmark_noise("_Toc123") && bookmark_noise("_GoBack") && !bookmark_noise("_Toc"));
        assert_eq!(auto_target("PAGEREF _Toc123 \\h"), "PAGEREF _Toc… \\h");
        assert!(volatile("PAGE \\* MERGEFORMAT") && !volatile("REF x"));
    }
}
