//! Compare two DOCX files from the command line.
//!
//! ```text
//! cargo run --release -p docxtpl-diff --example compare -- BEFORE.docx AFTER.docx [options]
//!   --format text|json|html|side      output (default: text)
//!   --abbreviations FILE               one abbreviation per line ("Art.")
//!   --heading PREFIX                   heading style name prefix (repeatable)
//!   --ignore-property NAME             custom property left out (repeatable)
//!   --comment-key REGEX                first capture group of a comment's text is its identity
//!   --redline OUT.docx                 also write the later version with the changes marked
//! ```

use docxtpl_diff::{Mode, Options, compare};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut files = Vec::new();
    let mut format = "text".to_string();
    let mut redline: Option<String> = None;
    let mut options = Options {
        heading_style_prefixes: Vec::new(),
        ..Options::default()
    };
    let mut i = 0;
    while i < args.len() {
        let value = || {
            args.get(i + 1)
                .cloned()
                .unwrap_or_else(|| panic!("{} needs a value", args[i]))
        };
        match args[i].as_str() {
            "--format" => format = value(),
            "--redline" => redline = Some(value()),
            "--abbreviations" => {
                let text = std::fs::read_to_string(value()).expect("abbreviations file");
                options.sentence_abbreviations = Some(
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect(),
                );
            }
            "--heading" => options.heading_style_prefixes.push(value()),
            "--ignore-property" => options.ignored_properties.push(value()),
            "--comment-key" => {
                let re = regex::Regex::new(&value()).expect("comment key pattern");
                options.comment_identity = Some(Box::new(move |text: &str| {
                    re.captures(text.trim())
                        .and_then(|c| c.get(1))
                        .map(|m| m.as_str().trim().to_string())
                }));
            }
            other => {
                files.push(other.to_string());
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    if options.heading_style_prefixes.is_empty() {
        options.heading_style_prefixes.push("heading".into());
    }
    let [a, b] = files.as_slice() else {
        eprintln!("usage: compare BEFORE.docx AFTER.docx [--format text|json|html|side]");
        std::process::exit(2);
    };
    let name = |p: &str| {
        std::path::Path::new(p)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    options.names = (name(a), name(b));
    let before = std::fs::read(a).expect("read BEFORE");
    let after = std::fs::read(b).expect("read AFTER");
    let started = std::time::Instant::now();
    let cmp = match compare(&before, &after, &options) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let elapsed = started.elapsed();
    match format.as_str() {
        "json" => println!(
            "{}",
            serde_json::to_string_pretty(&cmp.to_json()).unwrap_or_default()
        ),
        "html" => println!("{}", cmp.html_page(Mode::Unified)),
        "side" => println!("{}", cmp.html_page(Mode::Side)),
        _ => println!("{}", cmp.text()),
    }
    if let Some(path) = redline {
        match cmp.redline() {
            Ok(bytes) => std::fs::write(&path, bytes).expect("write the marked document"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    eprintln!("compared in {:.1} ms", elapsed.as_secs_f64() * 1000.0);
}
