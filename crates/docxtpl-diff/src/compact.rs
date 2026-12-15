//! The changeset as compact text: one or two lines per change, grouped by
//! document section, for terminals, logs and language-model context. Labels
//! come from a fixed vocabulary and quotes are copied from the files.

use crate::changeset::{CLASSES, Change, ChangeSet, SEVERITIES};
use crate::diff::DocDiff;
use crate::outside::SUBSTANTIVE;
use crate::text::clip;

pub fn mark(action: &str) -> &'static str {
    match action {
        "add" => "+",
        "del" => "−",
        "move" => "⇄",
        _ => "~",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn tally(counts: &std::collections::BTreeMap<String, usize>, order: &[&str]) -> String {
    order
        .iter()
        .filter_map(|k| {
            counts
                .get(*k)
                .filter(|n| **n > 0)
                .map(|n| format!("{k} {n}"))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn names(list: &[String], cap: usize) -> String {
    if list.len() <= cap {
        list.join(", ")
    } else {
        format!("{}… and {} more", list[..cap].join(", "), list.len() - cap)
    }
}

fn parts(list: &[String]) -> String {
    let mut out = Vec::new();
    let mut custom = 0;
    for name in list {
        let (head, tail) = name.rsplit_once('/').unwrap_or(("", name));
        if head == "customXml" || head == "customXml/_rels" {
            custom += 1;
        } else {
            out.push(tail.to_string());
        }
    }
    if custom > 0 {
        out.push(format!("customXml ({custom})"));
    }
    out.join(", ")
}

/// The overview: what to know before reading any change.
pub fn header(d: &DocDiff, cs: &ChangeSet) -> String {
    let st = &cs.stats;
    let counts = cs.counts();
    let mut l = vec![format!(
        "docx diff · {} → {}",
        st.name_before, st.name_after
    )];
    if cs.changes.is_empty() {
        l.push("no changes".into());
    } else {
        l.push(format!(
            "{}: {}",
            plural(counts.total, "change", "changes"),
            tally(&counts.by_severity, SEVERITIES)
        ));
        l.push(format!("classes: {}", tally(&counts.by_class, CLASSES)));
    }
    l.push(format!(
        "document: {} → {} paragraphs · {} → {} comments{}",
        st.paragraphs_before,
        st.paragraphs_after,
        st.comments_before,
        st.comments_after,
        if st.body_identical {
            " · body text identical"
        } else {
            ""
        }
    ));
    let inv = &d.inventory;
    if inv.tags_before > 0 || inv.tags_after > 0 {
        let v = &inv.variables;
        let mut bits = vec![format!(
            "{} → {} tags, {} → {} variables",
            inv.tags_before, inv.tags_after, v.total_before, v.total_after
        )];
        if !v.added.is_empty() {
            bits.push(format!("added: {}", names(&v.added, 25)));
        }
        if !v.removed.is_empty() {
            bits.push(format!("removed: {}", names(&v.removed, 25)));
        }
        l.push(format!("jinja: {}", bits.join(" · ")));
        for p in inv.problems.iter().filter(|p| p.new) {
            l.push(format!(
                "  warning: {} — {}",
                p.detail,
                if p.location.is_empty() {
                    "document"
                } else {
                    &p.location
                }
            ));
        }
    }
    if st.tracked_changes {
        l.push(
            "warning: the files hold tracked changes; the comparison reads them as accepted".into(),
        );
    }
    if !st.ignored_parts.is_empty() {
        l.push(format!(
            "outside the comparison (file metadata that differs): {}",
            parts(&st.ignored_parts)
        ));
    }
    l.join("\n")
}

/// How to cite where a change is, without its section (a heading above).
pub fn ref_of(c: &Change) -> String {
    let w = &c.location;
    let r = if !w.number.is_empty() {
        format!("item {}", w.number)
    } else if !w.label.is_empty() {
        w.label.clone()
    } else {
        "outside the text".into()
    };
    if w.in_table {
        format!("{r} (table)")
    } else {
        r
    }
}

/// One change in one or two lines.
pub fn item(c: &Change) -> String {
    let mut head = vec![c.id.clone(), c.label.clone(), ref_of(c)];
    if c.severity != SUBSTANTIVE {
        head.push(c.severity.into());
    }
    if !c.author.is_empty() {
        head.push(format!("by {}", c.author));
    }
    let out = format!("{} {}", mark(c.action), head.join(" · "));
    let quote = if c.quote.is_empty() {
        String::new()
    } else {
        format!("“{}”", c.quote)
    };
    let tail: Vec<&str> = [c.detail.as_str(), quote.as_str()]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect();
    if tail.is_empty() {
        out
    } else {
        format!("{out}\n  {}", tail.join(" · "))
    }
}

/// Changes grouped by section, up to `max_chars`; at least one fits.
/// Returns the text and how many changes it holds.
pub fn listing(changes: &[&Change], max_chars: usize) -> (String, usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut size = 0;
    let mut section: Option<&str> = None;
    let mut shown = 0;
    for c in changes {
        let mut block = Vec::new();
        let sec = c.location.section.as_str();
        if section != Some(sec) {
            block.push(String::new());
            block.push(format!(
                "## {}",
                if sec.is_empty() { "(no section)" } else { sec }
            ));
        }
        block.push(item(c));
        let cost: usize = block.iter().map(|x| x.chars().count() + 1).sum();
        if shown > 0 && size + cost > max_chars {
            break;
        }
        section = Some(sec);
        lines.extend(block);
        size += cost;
        shown += 1;
    }
    (lines.join("\n").trim_start_matches('\n').to_string(), shown)
}

/// Everything known about one change, still as text.
pub fn full(c: &Change) -> String {
    let mut l = vec![item(c).lines().next().unwrap_or("").to_string()];
    let fields: Vec<String> = [
        ("class", format!("{}/{}", c.cls, c.axes.join("+"))),
        ("severity", c.severity.into()),
        ("action", c.action.into()),
        (
            "section",
            if c.location.section.is_empty() {
                String::new()
            } else {
                format!("“{}”", c.location.section)
            },
        ),
        ("date", c.date.clone()),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(k, v)| format!("{k} {v}"))
    .collect();
    l.push(format!("  {}", fields.join(" · ")));
    if !c.detail.is_empty() {
        l.push(format!("  delta: {}", c.detail));
    }
    if let Some(m) = &c.moved {
        l.push(format!("  from {} to {}", m.from.label, m.to.label));
    }
    if !c.before.is_empty() || !c.after.is_empty() {
        if c.before == c.after {
            l.push(format!("  text: {}", c.before));
        } else {
            l.push(format!(
                "  before: {}",
                if c.before.is_empty() {
                    "(nothing)"
                } else {
                    &c.before
                }
            ));
            l.push(format!(
                "  after: {}",
                if c.after.is_empty() {
                    "(nothing)"
                } else {
                    &c.after
                }
            ));
        }
    }
    for p in &c.paragraphs {
        l.push(format!("  - {}: “{}”", p.label, p.quote));
    }
    if let Some(cm) = &c.comment {
        l.push(format!(
            "  comment: key {} · author {} · resolved {}",
            cm.key,
            cm.author,
            if cm.done { "yes" } else { "no" }
        ));
        if let Some(a) = cm.anchor_before.as_ref().filter(|a| **a != cm.anchor) {
            l.push(format!("    anchor before: “{a}”"));
        }
        if !cm.anchor.is_empty() {
            l.push(format!("    anchor: “{}”", clip(&cm.anchor, 600)));
        }
    }
    l.join("\n")
}

/// The whole comparison as text: overview, then every change.
pub fn text(d: &DocDiff, cs: &ChangeSet) -> String {
    let all: Vec<&Change> = cs.changes.iter().collect();
    let (body, _) = listing(&all, usize::MAX);
    if body.is_empty() {
        header(d, cs)
    } else {
        format!("{}\n\n{body}", header(d, cs))
    }
}
