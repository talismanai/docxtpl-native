//! What the template asks for, before and after: the variables it reads
//! from outside and whether its tags close. Neither is a change in one
//! paragraph; both are the first questions before publishing a new version.
//! Problems the earlier version already had are marked as inherited, so the
//! new version is not blamed for them.

use crate::jinja::{self, Problem};
use crate::model::Document;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Variables {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub total_before: usize,
    pub total_after: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Inventory {
    pub variables: Variables,
    /// Integrity problems of the new version.
    pub problems: Vec<Problem>,
    pub problems_before: usize,
    pub tags_before: usize,
    pub tags_after: usize,
}

fn segments(doc: &Document) -> Vec<(String, String)> {
    doc.blocks
        .iter()
        .filter(|b| !b.text.is_empty())
        .map(|b| (doc.label_of(b.index), b.text.clone()))
        .collect()
}

/// The variables a document asks for from outside: names the template itself
/// defines (set targets, loop variables, macro parameters) are left out.
pub fn variables(doc: &Document) -> BTreeSet<String> {
    let mut cited = BTreeSet::new();
    let mut local = BTreeSet::new();
    for blk in &doc.blocks {
        for tag in jinja::tags(&blk.text) {
            cited.extend(jinja::names(&tag).0);
            local.extend(jinja::defines(&tag));
        }
    }
    cited.difference(&local).cloned().collect()
}

pub fn build(a: &Document, b: &Document) -> Inventory {
    let (va, vb) = (variables(a), variables(b));
    let before = jinja::scan(&segments(a));
    let mut after = jinja::scan(&segments(b));
    let inherited: BTreeSet<(&str, String)> =
        before.iter().map(|p| (p.kind, p.tag.clone())).collect();
    for p in &mut after {
        p.new = !inherited.contains(&(p.kind, p.tag.clone()));
    }
    let count = |d: &Document| d.blocks.iter().map(|b| jinja::tags(&b.text).len()).sum();
    Inventory {
        variables: Variables {
            added: vb.difference(&va).cloned().collect(),
            removed: va.difference(&vb).cloned().collect(),
            total_before: va.len(),
            total_after: vb.len(),
        },
        problems: after,
        problems_before: before.len(),
        tags_before: count(a),
        tags_after: count(b),
    }
}
