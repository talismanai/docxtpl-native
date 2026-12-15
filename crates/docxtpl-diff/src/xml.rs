//! Element access over roxmltree with ElementTree's reading habits, and the
//! canonical form that lets two elements compare by content: local names,
//! sorted attributes, no session ids, one spelling per value.

pub use roxmltree::Node;
use roxmltree::{Document, ParsingOptions};

pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub const V: &str = "urn:schemas-microsoft-com:vml";
pub const O: &str = "urn:schemas-microsoft-com:office:office";
pub const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
pub const CID: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";

/// Strict Open XML is the same format under other namespace names.
const STRICT: &[(&str, &str)] = &[
    ("http://purl.oclc.org/ooxml/wordprocessingml/main", W),
    ("http://purl.oclc.org/ooxml/officeDocument/relationships", R),
    (
        "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
        WP,
    ),
    ("http://purl.oclc.org/ooxml/drawingml/main", A),
];

/// A part's text, with Strict namespaces mapped to the transitional ones.
pub fn source(raw: &[u8]) -> String {
    let mut text = docxtplrs::package::decode_part(raw);
    if text.contains("purl.oclc.org/ooxml/") {
        for (old, new) in STRICT {
            text = text.replace(old, new);
        }
    }
    text
}

pub fn parse(text: &str) -> Result<Document<'_>, String> {
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: u32::MAX,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options).map_err(|e| e.to_string())
}

pub type El<'a, 'i> = Node<'a, 'i>;

pub fn ln<'a>(n: Node<'a, '_>) -> &'a str {
    n.tag_name().name()
}

pub fn is(n: Node, ns: &str, name: &str) -> bool {
    n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
}

pub fn kids<'a, 'i>(n: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(|c| c.is_element())
}

pub fn nkids(n: Node) -> usize {
    kids(n).count()
}

pub fn find<'a, 'i>(n: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    kids(n).find(|c| is(*c, ns, name))
}

pub fn find_w<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    find(n, W, name)
}

pub fn find_path<'a, 'i>(n: Node<'a, 'i>, path: &[&str]) -> Option<Node<'a, 'i>> {
    let mut cur = n;
    for p in path {
        cur = find_w(cur, p)?;
    }
    Some(cur)
}

/// The element and every element below it, in document order.
pub fn iter_named<'a, 'i>(
    n: Node<'a, 'i>,
    ns: &'a str,
    name: &'a str,
) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.descendants()
        .filter(move |c| c.is_element() && is(*c, ns, name))
}

pub fn get<'a>(n: Node<'a, '_>, ns: &str, name: &str) -> Option<&'a str> {
    n.attribute((ns, name))
}

pub fn wval<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    get(n, W, "val")
}

/// ElementTree's `el.text`: the text before the first child element.
pub fn text<'a>(n: Node<'a, '_>) -> &'a str {
    match n.first_child() {
        Some(c) if c.is_text() => c.text().unwrap_or(""),
        _ => "",
    }
}

/// All text below the element.
pub fn itertext(n: Node) -> String {
    n.descendants()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect()
}

/// `<w:b/>` is on; `w:val` 0, false or off is off.
pub fn on(el: Option<Node>) -> bool {
    match el {
        None => false,
        Some(e) => !matches!(wval(e), Some("0" | "false" | "off")),
    }
}

pub fn int(v: Option<&str>) -> Option<i64> {
    v.and_then(|s| s.trim().parse().ok())
}

/// One spelling per value: true/on are 1, false/off are 0, hex colours upper.
pub fn value(v: &str) -> String {
    match v {
        "true" | "on" => "1".into(),
        "false" | "off" => "0".into(),
        _ if v.len() == 6 && v.chars().all(|c| c.is_ascii_hexdigit()) => v.to_ascii_uppercase(),
        _ => v.into(),
    }
}

const ATTR_NOISE: &[&str] = &["paraId", "textId"];

/// The attributes that say something: no rsid, no ids Word regenerates, no
/// names the caller lists.
pub fn attrs(el: Node, noise: &[&str]) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for a in el.attributes() {
        let name = a.name();
        if name.starts_with("rsid") || ATTR_NOISE.contains(&name) || noise.contains(&name) {
            continue;
        }
        out.insert(name.to_string(), value(a.value()));
    }
    out
}

pub fn joined(attrs: &std::collections::BTreeMap<String, String>) -> String {
    attrs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The earlier state of a tracked change (`pPrChange`...) and the ends of
/// tracked ranges, which carry only id, author and date.
pub fn dropped(name: &str) -> bool {
    if name.ends_with("Change") {
        return true;
    }
    let Some(head) = name
        .strip_suffix("Start")
        .or_else(|| name.strip_suffix("End"))
    else {
        return false;
    };
    let Some(head) = head.strip_suffix("Range") else {
        return false;
    };
    let head = head.strip_prefix("customXml").unwrap_or(head);
    matches!(head, "Ins" | "Del" | "MoveFrom" | "MoveTo")
        || (matches!(head, "moveFrom" | "moveTo") && !name.starts_with("customXml"))
}

/// On/off properties: `<w:keepNext/>` and `w:val="true"` say the same thing.
pub const ONOFF: &[&str] = &[
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "widowControl",
    "suppressLineNumbers",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "b",
    "i",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "vanish",
    "specVanish",
    "oMath",
    "titlePg",
    "formProt",
    "noEndnote",
    "bidiVisual",
    "cantSplit",
    "tblHeader",
    "hidden",
    "noWrap",
    "tcFitText",
    "hideMark",
    "evenAndOddHeaders",
    "mirrorMargins",
    "gutterAtTop",
    "autoHyphenation",
    "trackRevisions",
    "bookFoldPrinting",
    "doNotHyphenateCaps",
];

pub fn wrap(inner: &str) -> String {
    if inner.is_empty() {
        String::new()
    } else {
        format!("[{inner}]")
    }
}

/// An element in canonical form: the same content gives the same string.
pub fn canon(el: Node, drop: &[&str], attr_noise: &[&str]) -> String {
    let mut found = attrs(el, attr_noise);
    if found.get("val").map(String::as_str) == Some("1") && ONOFF.contains(&ln(el)) {
        found.remove("val");
    }
    let head = joined(&found);
    let inner: Vec<String> = kids(el)
        .filter(|c| !drop.contains(&ln(*c)) && !dropped(ln(*c)))
        .map(|c| format!("{}{}", ln(c), wrap(&canon(c, drop, attr_noise))))
        .collect();
    let inner = inner.join(";");
    let body = if inner.is_empty() {
        String::new()
    } else {
        format!("{{{inner}}}")
    };
    let t = crate::text::strip(text(el)).to_string();
    [head, body, t]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn canon0(el: Node) -> String {
    canon(el, &[], &[])
}

/// A short stable digest of anything with a debug form.
pub fn sig<T: std::fmt::Debug>(parts: T) -> String {
    let s = format!("{parts:?}");
    docxtplrs::package::sha1_hex(s.as_bytes())[..12].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_names() {
        for n in [
            "pPrChange",
            "customXmlInsRangeStart",
            "customXmlDelRangeEnd",
            "moveFromRangeStart",
            "moveToRangeEnd",
        ] {
            assert!(dropped(n), "{n}");
        }
        for n in [
            "ins",
            "insRangeStart",
            "moveFrom",
            "bookmarkStart",
            "customXmlmoveFromRangeStart",
        ] {
            assert!(!dropped(n), "{n}");
        }
    }

    #[test]
    fn canonical_form() {
        let x = format!(
            r#"<w:p xmlns:w="{W}" w:rsidR="00A"><w:pPr w:val="true"><w:b w:val="1"/><w:color w:val="ff0000"/></w:pPr> t </w:p>"#
        );
        let d = parse(&x).unwrap();
        assert_eq!(
            canon0(d.root_element()),
            "{pPr[val=1 {b;color[val=FF0000]}]}"
        );
    }
}
