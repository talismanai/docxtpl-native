//! Automatic list numbers.
//!
//! An item's number ("4.3") is not in the paragraph XML: Word keeps a pointer
//! (numId and level) and computes the number when it displays it. To cite
//! "item 4.3" instead of "paragraph 412" the count is redone here, walking
//! the document in order with one counter per level.

use crate::model::Block;
use crate::xml::{self, Node, W, find_w, iter_named, wval};
use std::collections::HashMap;

#[derive(Debug, Clone)]
struct Level {
    start: i64,
    fmt: String,
    text: String,
}

#[derive(Debug, Default)]
pub struct Numbering {
    levels: HashMap<String, HashMap<i64, Level>>,
}

fn roman(mut n: i64) -> String {
    if n <= 0 {
        return n.to_string();
    }
    const TABLE: &[(i64, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for &(v, s) in TABLE {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

fn letter(mut n: i64) -> String {
    if n <= 0 {
        return n.to_string();
    }
    let mut out = Vec::new();
    while n > 0 {
        let r = (n - 1) % 26;
        n = (n - 1) / 26;
        out.push((b'a' + r as u8) as char);
    }
    out.iter().rev().collect()
}

pub fn format_number(n: i64, fmt: &str) -> String {
    match fmt {
        "decimalZero" => format!("{n:02}"),
        "lowerLetter" => letter(n),
        "upperLetter" => letter(n).to_uppercase(),
        "lowerRoman" => roman(n),
        "upperRoman" => roman(n).to_uppercase(),
        "bullet" | "none" => String::new(),
        _ => n.to_string(),
    }
}

fn read_level(lvl: Node) -> Level {
    let val = |name: &str| find_w(lvl, name).map(|e| wval(e).unwrap_or("").to_string());
    let start = match val("start") {
        Some(v) if !v.is_empty() => v.trim().parse::<i64>().unwrap_or(1),
        _ => 1,
    };
    let fmt = val("numFmt")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "decimal".into());
    let text = val("lvlText")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "%1.".into());
    Level { start, fmt, text }
}

impl Numbering {
    pub fn from_root(root: Option<Node>) -> Numbering {
        let mut me = Numbering::default();
        let Some(root) = root else { return me };
        let mut abstracts: HashMap<String, HashMap<i64, Level>> = HashMap::new();
        for an in iter_named(root, W, "abstractNum") {
            let Some(aid) = xml::get(an, W, "abstractNumId") else {
                continue;
            };
            let mut levels = HashMap::new();
            for lvl in iter_named(an, W, "lvl") {
                let raw = xml::get(lvl, W, "ilvl")
                    .filter(|v| !v.is_empty())
                    .unwrap_or("0");
                let Ok(ilvl) = raw.trim().parse::<i64>() else {
                    continue;
                };
                levels.insert(ilvl, read_level(lvl));
            }
            abstracts.insert(aid.to_string(), levels);
        }
        for num in iter_named(root, W, "num") {
            let Some(nid) = xml::get(num, W, "numId") else {
                continue;
            };
            let Some(r) = find_w(num, "abstractNumId") else {
                continue;
            };
            let mut base = abstracts
                .get(wval(r).unwrap_or(""))
                .cloned()
                .unwrap_or_default();
            for ov in iter_named(num, W, "lvlOverride") {
                let raw = xml::get(ov, W, "ilvl")
                    .filter(|v| !v.is_empty())
                    .unwrap_or("0");
                let Ok(ilvl) = raw.trim().parse::<i64>() else {
                    continue;
                };
                if let Some(lvl) = find_w(ov, "lvl") {
                    base.insert(ilvl, read_level(lvl));
                } else if let Some(start) = find_w(ov, "startOverride")
                    && let Some(level) = base.get_mut(&ilvl)
                {
                    let raw = wval(start).filter(|v| !v.is_empty()).unwrap_or("1");
                    let Ok(n) = raw.trim().parse::<i64>() else {
                        continue;
                    };
                    level.start = n;
                }
            }
            me.levels.insert(nid.to_string(), base);
        }
        me
    }
}

/// `{block index: label}`, e.g. "4.3".
pub fn assign(blocks: &[Block], numbering: &Numbering) -> HashMap<usize, String> {
    let mut labels = HashMap::new();
    let mut counters: HashMap<&str, HashMap<i64, i64>> = HashMap::new();
    for b in blocks {
        let (Some(nid), Some(ilvl)) = (b.num_id.as_deref(), b.num_level) else {
            continue;
        };
        if nid.is_empty() {
            continue;
        }
        let Some(defs) = numbering.levels.get(nid) else {
            continue;
        };
        let Some(lvl) = defs.get(&ilvl) else { continue };
        let c = counters.entry(nid).or_default();
        let next = c.get(&ilvl).copied().unwrap_or(lvl.start - 1) + 1;
        c.insert(ilvl, next);
        let deeper: Vec<i64> = c.keys().copied().filter(|&k| k > ilvl).collect();
        for k in deeper {
            let v = defs.get(&k).map(|d| d.start - 1).unwrap_or(0);
            c.insert(k, v);
        }
        if matches!(lvl.fmt.as_str(), "bullet" | "none") {
            continue;
        }
        let mut out = lvl.text.clone();
        for k in 0..=ilvl {
            let Some(d) = defs.get(&k) else { continue };
            let n = c.get(&k).copied().unwrap_or(d.start);
            out = out.replace(&format!("%{}", k + 1), &format_number(n, &d.fmt));
        }
        let label = crate::text::strip(crate::text::strip(&out).trim_end_matches('.')).to_string();
        if !label.is_empty() {
            labels.insert(b.index, label);
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_number(27, "lowerLetter"), "aa");
        assert_eq!(format_number(14, "upperRoman"), "XIV");
        assert_eq!(format_number(3, "decimalZero"), "03");
    }
}
