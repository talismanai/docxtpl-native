//! Check DOCX files from the command line.
//!
//! ```text
//! cargo run --release -p docxtpl-check --example check -- FILE.docx... [options]
//!   --template              also check each file's Jinja (check_template)
//!   --context FILE.json     data for the template checks that read values
//!   --rendered-from T.docx  check FILE as a document T rendered (check_rendered)
//!   --heading PREFIX        heading style name prefix (repeatable)
//!   --json                  one JSON array of findings per file
//! ```

use docxtpl_check::{Options, check_document, check_rendered, check_template};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut files = Vec::new();
    let mut options = Options::default();
    let (mut template, mut json) = (false, false);
    let mut context: Option<serde_json::Value> = None;
    let mut rendered_from: Option<Vec<u8>> = None;
    let mut i = 0;
    while i < args.len() {
        let value = || args.get(i + 1).cloned().unwrap_or_else(|| panic!("{} needs a value", args[i]));
        match args[i].as_str() {
            "--template" => template = true,
            "--json" => json = true,
            "--heading" => { options.heading_style_prefixes.push(value()); i += 1; }
            "--context" => { context = Some(serde_json::from_slice(&std::fs::read(value()).expect("context")).expect("context JSON")); i += 1; }
            "--rendered-from" => { rendered_from = Some(std::fs::read(value()).expect("template")); i += 1; }
            file => files.push(file.to_owned()),
        }
        i += 1;
    }
    for file in files {
        let docx = std::fs::read(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
        let mut findings = match &rendered_from {
            Some(source) => check_rendered(&docx, source, &options),
            None => check_document(&docx, &options),
        }.unwrap_or_else(|e| panic!("{file}: {e}"));
        if template {
            findings.extend(check_template(&docx, context.as_ref(), &options).unwrap_or_else(|e| panic!("{file}: {e}")));
        }
        if json {
            println!("{}", serde_json::to_string(&findings).expect("JSON"));
            continue;
        }
        println!("{file}: {} findings", findings.len());
        for f in findings {
            let origin = if f.in_template { " (in the template)" } else { "" };
            println!("  {:?} {} {}#{}: {}{origin}\n      {:?}", f.severity, f.code, f.part, f.paragraph, f.message, f.excerpt);
        }
    }
}
