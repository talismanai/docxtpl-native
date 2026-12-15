//! The sentence as the unit of reading.
//!
//! Inside a changed paragraph almost everything stays the same. The sentence
//! that holds a change keeps full ink; the other sentences step back. A full
//! stop is not enough of a boundary: long contractual sentences are split by
//! `;` and by Jinja logic tags (`{% if %}…{% else %}…{% endif %}` separates
//! the alternatives of one sentence), and a period after an abbreviation
//! (`Art. 5`, `Mr. Smith`) does not end a sentence.

use crate::jinja;
use crate::text::{is_space, is_word};

const ENDS: &[char] = &['.', '!', '?', '…', ';'];
const CLOSERS: &[char] = &['”', '"', '’', ')'];

/// Abbreviations used when the caller names none.
pub const DEFAULT_ABBREVIATIONS: &[&str] = &[
    "Mr.", "Mrs.", "Ms.", "Dr.", "Prof.", "Sr.", "Jr.", "St.", "No.", "no.", "Nos.", "nos.",
    "Art.", "art.", "Arts.", "arts.", "Sec.", "sec.", "p.", "pp.", "para.", "cf.", "e.g.", "i.e.",
    "vs.", "v.", "Inc.", "Ltd.", "Co.", "Corp.", "Fig.", "fig.", "Vol.", "vol.", "Ch.", "ch.",
];

/// Splits text into sentences.
#[derive(Debug, Clone)]
pub struct Sentences {
    abbreviations: Vec<Vec<char>>,
}

impl Default for Sentences {
    fn default() -> Self {
        Sentences::new(DEFAULT_ABBREVIATIONS.iter().map(|s| s.to_string()))
    }
}

impl Sentences {
    pub fn new(abbreviations: impl IntoIterator<Item = String>) -> Sentences {
        Sentences {
            abbreviations: abbreviations
                .into_iter()
                .map(|a| a.chars().collect())
                .collect(),
        }
    }

    fn after_abbreviation(&self, c: &[char], p: usize) -> bool {
        self.abbreviations.iter().any(|a| {
            if a.is_empty() || a.len() > p || c[p - a.len()..p] != a[..] {
                return false;
            }
            let start = p - a.len();
            // `\b` before the abbreviation.
            let before = start > 0 && is_word(c[start - 1]);
            before != is_word(a[0])
        })
    }

    /// The sentences of a text in character offsets, covering all of it.
    pub fn spans(&self, c: &[char]) -> Vec<(usize, usize)> {
        if c.is_empty() {
            return vec![(0, 0)];
        }
        let mut cuts = std::collections::BTreeSet::from([0, c.len()]);
        let mut p = 1;
        while p < c.len() {
            let breakable = is_space(c[p])
                && !is_space(c[p - 1])
                && {
                    let prev = c[p - 1];
                    ENDS.contains(&prev)
                        || (p >= 2 && CLOSERS.contains(&prev) && ENDS.contains(&c[p - 2]))
                }
                && !self.after_abbreviation(c, p);
            if breakable {
                let mut e = p;
                while e < c.len() && is_space(c[e]) {
                    e += 1;
                }
                cuts.insert(e);
                p = e;
            } else {
                p += 1;
            }
        }
        for (s, e, kind) in jinja::spans(c) {
            if kind == jinja::Kind::Logic {
                cuts.insert(s);
                cuts.insert(e);
            }
        }
        let points: Vec<usize> = cuts.into_iter().collect();
        let out: Vec<(usize, usize)> = points
            .windows(2)
            .filter(|w| w[0] < w[1])
            .map(|w| (w[0], w[1]))
            .collect();
        if out.is_empty() {
            vec![(0, c.len())]
        } else {
            out
        }
    }

    /// Each sentence, and whether a change touches it. An empty range is a
    /// deletion: nothing is left on this side, but the sentence where the
    /// text went missing is the one to read.
    pub fn hot(&self, c: &[char], ranges: &[(usize, usize)]) -> Vec<(usize, usize, bool)> {
        self.spans(c)
            .into_iter()
            .map(|(s0, s1)| {
                let touched = ranges.iter().any(|&(lo, hi)| {
                    if lo == hi {
                        s0 <= lo && lo <= s1
                    } else {
                        lo < s1 && hi > s0
                    }
                });
                (s0, s1, touched)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::chars;

    #[test]
    fn splits_sentences_and_logic() {
        let s = Sentences::default();
        let t = chars("See Art. 5 here. Then {% if x %}A{% endif %}; end");
        let got: Vec<String> = s
            .spans(&t)
            .iter()
            .map(|&(a, b)| t[a..b].iter().collect())
            .collect();
        assert_eq!(
            got,
            vec![
                "See Art. 5 here. ",
                "Then ",
                "{% if x %}",
                "A",
                "{% endif %}",
                "; ",
                "end"
            ]
        );
        let pt = Sentences::new(["art.".to_string()]);
        let t = chars("Ver art. 5. Fim");
        assert_eq!(pt.spans(&t), vec![(0, 12), (12, 15)]);
    }
}
