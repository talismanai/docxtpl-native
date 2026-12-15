//! Puts the reader, the alignment, comments and the rest together.

use crate::align::{self, Alignment, PairOp};
use crate::comments::{self, CommentDiff};
use crate::focus::Sentences;
use crate::inline::{Op, diff_offsets};
use crate::inventory::{self, Inventory};
use crate::model::{Block, Document, ParaFmt, RunFmt};
use crate::moves::{self, SentenceMoves};
use crate::outside::{self, Outside};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A formatting change and its axes. `level` is "run" (font, bold, colour)
/// or "paragraph" (indent, spacing, alignment, style, numbering).
#[derive(Debug, Clone)]
pub struct FormatChange {
    pub a: usize,
    pub b: usize,
    pub detail: String,
    pub axes: Vec<String>,
    pub level: &'static str,
}

#[derive(Debug, Clone)]
pub struct ImageChange {
    pub a: usize,
    pub b: usize,
    pub kind: &'static str,
}

pub struct DocDiff {
    pub a: Document,
    pub b: Document,
    pub alignment: Alignment,
    pub comments: CommentDiff,
    pub format_changes: Vec<FormatChange>,
    pub image_changes: Vec<ImageChange>,
    pub inventory: Inventory,
    pub sentence_moves: SentenceMoves,
    pub outside: Vec<Outside>,
    pub ignored_parts: Vec<String>,
    /// Lists that only changed number: (numId before, numId after).
    pub renumbered: HashSet<(String, String)>,
    pub sentences: Sentences,
}

impl DocDiff {
    pub fn body_identical(&self) -> bool {
        self.alignment.pairs.iter().all(|p| p.op == PairOp::Equal)
            && self.format_changes.is_empty()
            && self.image_changes.is_empty()
    }
}

fn char_fmts(blk: &Block) -> Vec<&RunFmt> {
    let mut out = Vec::with_capacity(blk.len());
    for r in &blk.runs {
        out.extend(std::iter::repeat_n(&*r.fmt, r.len));
    }
    out
}

fn pairs_to_change(a: usize, b: usize, pairs: &[(&RunFmt, &RunFmt)]) -> Option<FormatChange> {
    if pairs.is_empty() {
        return None;
    }
    let mut axes = BTreeSet::new();
    for (fa, fb) in pairs {
        axes.extend(fb.axes_vs(fa));
    }
    if axes.is_empty() {
        return None;
    }
    let added: BTreeSet<String> = pairs.iter().flat_map(|(_, f)| f.describe()).collect();
    let removed: BTreeSet<String> = pairs.iter().flat_map(|(f, _)| f.describe()).collect();
    let only_added: Vec<&String> = added.iter().filter(|d| !removed.contains(*d)).collect();
    let only_removed: Vec<&String> = removed.iter().filter(|d| !added.contains(*d)).collect();
    let mut bits = Vec::new();
    if !only_added.is_empty() {
        bits.push(format!(
            "+ {}",
            only_added
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !only_removed.is_empty() {
        bits.push(format!(
            "- {}",
            only_removed
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let detail = if bits.is_empty() {
        "formatting changed".to_string()
    } else {
        bits.join("; ")
    };
    Some(FormatChange {
        a,
        b,
        detail,
        axes: axes.into_iter().collect(),
        level: "run",
    })
}

/// Run formatting compared character by character over the text both sides
/// share: a font change shows even in a paragraph whose words were edited,
/// and inserted text in a new run invents nothing.
fn run_format_change(a: &Block, b: &Block) -> Option<FormatChange> {
    let (ca, cb) = (char_fmts(a), char_fmts(b));
    let spans: Vec<(Op, usize, usize, usize, usize)> = if a.chars == b.chars {
        if ca == cb {
            return None;
        }
        vec![(Op::Equal, 0, a.len(), 0, b.len())]
    } else {
        diff_offsets(&a.chars, &b.chars, true).to_vec()
    };
    let mut seen: HashSet<(&RunFmt, &RunFmt)> = HashSet::new();
    let mut pairs = Vec::new();
    for (op, a0, a1, b0, b1) in spans {
        if op != Op::Equal {
            continue;
        }
        for k in 0..(a1 - a0).min(b1 - b0) {
            if a.chars[a0 + k] != b.chars[b0 + k] {
                continue;
            }
            let (fa, fb) = (ca[a0 + k], cb[b0 + k]);
            if fa == fb {
                continue;
            }
            if seen.insert((fa, fb)) {
                pairs.push((fa, fb));
            }
        }
    }
    pairs_to_change(a.index, b.index, &pairs)
}

/// Lists whose `numId` changed coherently across the whole document while
/// their definitions stayed equal: a renumbered pointer, not a change.
fn renumbered_lists(
    pairs: &[(usize, usize)],
    a: &Document,
    b: &Document,
) -> HashSet<(String, String)> {
    let mut fwd: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    let mut back: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for &(x, y) in pairs {
        if let (Some(na), Some(nb)) = (a.blocks[x].num_id.as_deref(), b.blocks[y].num_id.as_deref())
        {
            if na.is_empty() || nb.is_empty() {
                continue;
            }
            fwd.entry(na).or_default().insert(nb);
            back.entry(nb).or_default().insert(na);
        }
    }
    let mut out = HashSet::new();
    for (x, ys) in &fwd {
        for y in ys {
            if x != y
                && ys.len() == 1
                && back[y].len() == 1
                && let (Some(da), Some(db)) = (a.num_defs.get(*x), b.num_defs.get(*y))
                && da == db
            {
                out.insert((x.to_string(), y.to_string()));
            }
        }
    }
    out
}

pub fn para_fmt_pair(
    a: &Block,
    b: &Block,
    renumbered: &HashSet<(String, String)>,
) -> (ParaFmt, ParaFmt) {
    let mut fa = a.pfmt.clone();
    let fb = b.pfmt.clone();
    if let (Some(x), Some(y)) = (&fa.num_id, &fb.num_id)
        && renumbered.contains(&(x.clone(), y.clone()))
    {
        fa.num_id = fb.num_id.clone();
    }
    (fa, fb)
}

fn para_format_change(
    a: &Block,
    b: &Block,
    styles: &HashMap<String, String>,
    renumbered: &HashSet<(String, String)>,
) -> Option<FormatChange> {
    let (fa, fb) = para_fmt_pair(a, b, renumbered);
    if fa == fb {
        return None;
    }
    let axes = fb.axes_vs(&fa);
    if axes.is_empty() {
        return None;
    }
    let bits = fb.describe_vs(&fa, styles);
    let detail = if bits.is_empty() {
        "paragraph reformatted".to_string()
    } else {
        bits.join("; ")
    };
    Some(FormatChange {
        a: a.index,
        b: b.index,
        detail,
        axes: axes.into_iter().collect(),
        level: "paragraph",
    })
}

pub struct CompareSettings<'s> {
    pub sentences: Sentences,
    pub ignored_properties: &'s [String],
}

pub fn compare_docs(a: Document, b: Document, settings: CompareSettings) -> DocDiff {
    let al = align::align(&a.blocks, &b.blocks);
    let cd = comments::matching(&a, &b, &al);
    let pairs = al.matched();
    let renumbered = renumbered_lists(&pairs, &a, &b);
    let mut fmt = Vec::new();
    let mut imgs = Vec::new();
    for &(x, y) in &pairs {
        let (pa, pb) = (&a.blocks[x], &b.blocks[y]);
        if let Some(c) = run_format_change(pa, pb) {
            fmt.push(c);
        }
        if let Some(c) = para_format_change(pa, pb, &b.styles, &renumbered) {
            fmt.push(c);
        }
        let da: Vec<&str> = pa.images.iter().map(|i| i.digest.as_str()).collect();
        let db: Vec<&str> = pb.images.iter().map(|i| i.digest.as_str()).collect();
        if da != db {
            let kind = if db.len() > da.len() {
                "added"
            } else if da.len() > db.len() {
                "removed"
            } else {
                "replaced"
            };
            imgs.push(ImageChange { a: x, b: y, kind });
        }
    }
    let (out, ignored) = outside::compare(&a, &b, &al, settings.ignored_properties);
    let sentence_moves = moves::detect(&settings.sentences, &al.pairs, &a.blocks, &b.blocks);
    let inventory = inventory::build(&a, &b);
    DocDiff {
        a,
        b,
        alignment: al,
        comments: cd,
        format_changes: fmt,
        image_changes: imgs,
        inventory,
        sentence_moves,
        outside: out,
        ignored_parts: ignored,
        renumbered,
        sentences: settings.sentences,
    }
}
