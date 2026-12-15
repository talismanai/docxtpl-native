//! Print what a template reads: `cargo run -p docxtpl-schema --example infer -- TEMPLATE.docx [--format fields|sample|schema|json]`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: infer TEMPLATE.docx [--format fields|sample|schema|json]");
        std::process::exit(2);
    };
    let format = args.iter().position(|a| a == "--format").and_then(|i| args.get(i + 1)).map_or("fields", String::as_str);
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let inference = match docxtpl_schema::infer_docx(&bytes) {
        Ok(inference) => inference,
        Err(error) => {
            eprintln!("{path}: {error}");
            std::process::exit(1);
        }
    };
    let pretty = |value: serde_json::Value| println!("{}", serde_json::to_string_pretty(&value).unwrap());
    match format {
        "sample" => pretty(inference.sample()),
        "schema" => pretty(inference.schema()),
        "json" => pretty(inference.to_json()),
        _ => {
            for field in inference.fields() {
                let mut notes = Vec::new();
                if field.condition { notes.push("condition".to_owned()); }
                if field.optional { notes.push("optional".to_owned()); }
                if field.verbatim { notes.push("verbatim".to_owned()); }
                if !field.options.is_empty() { notes.push(format!("options {:?}", field.options)); }
                println!("{:<50} {:<8} {}", field.path, format!("{:?}", field.kind).to_lowercase(), notes.join(", "));
            }
            if !inference.functions().is_empty() {
                println!("functions: {}", inference.functions().join(", "));
            }
        }
    }
}
