use docxtpl_check::{Finding, Options, Severity, check_document, check_rendered, check_template, place_markers};
use docxtplrs::package::{Package, minimal_docx};
use serde_json::json;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn p(text: &str) -> String { format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#) }
fn heading(level: u8, text: &str) -> String {
    format!(r#"<w:p><w:pPr><w:outlineLvl w:val="{}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#, level - 1)
}
fn item(level: u8, text: &str) -> String {
    format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
}
fn empty() -> String { "<w:p/>".into() }

fn document(body: &[String]) -> Vec<u8> { minimal_docx(&body.concat()) }

fn with_part(docx: Vec<u8>, name: &str, xml: &str) -> Vec<u8> {
    let mut package = Package::from_bytes(&docx).unwrap();
    package.set(name, xml.as_bytes().to_vec());
    package.to_bytes().unwrap()
}

fn codes(findings: &[Finding]) -> Vec<(&'static str, usize)> {
    findings.iter().map(|f| (f.code, f.paragraph)).collect()
}

fn check(body: &[String]) -> Vec<Finding> { check_document(&document(body), &Options::default()).unwrap() }

#[test]
fn spacing_and_punctuation() {
    let found = check(&[
        p("Dear  client, see the contract ."),
        p("Values ,, and ;; and so.. on"),
        p("An ellipsis... and (...) are fine, as is etc.;"),
        p("Ends with a comma,"),
        p("Hello {{ name }}"),
        p("Clean text: nothing here."),
    ]);
    assert_eq!(codes(&found), [
        ("double-space", 0), ("space-before-punctuation", 0),
        ("doubled-punctuation", 1),
        ("trailing-comma", 3),
        ("leftover-jinja", 4),
    ]);
    assert_eq!(found[0].excerpt, "Dear  client, see the contract .");
    assert_eq!(found[0].message, "2 spaces in a row.");
    assert_eq!(found[1].message, "A space before `.`.");
    assert_eq!(found[2].message, "Doubled punctuation: `,,`.");
    assert_eq!(found[4].severity, Severity::Error);
    assert!(found.iter().all(|f| f.part == "word/document.xml" && !f.in_template));
}

#[test]
fn headings_without_content_and_colons_without_anything_after() {
    let found = check(&[
        heading(1, "Facts"),
        heading(2, "Contract"),
        p("The contract says:"),
        heading(2, "Payments"),
        empty(),
        heading(1, "Law"),
        p("Article 5."),
        heading(1, "Requests"),
        p("The defendant asks:"),
    ]);
    assert_eq!(codes(&found), [("colon-without-content", 2), ("empty-heading", 3), ("colon-without-content", 8)]);
    assert_eq!(found[1].excerpt, "Payments");
}

#[test]
fn runs_of_empty_paragraphs() {
    let found = check(&[p("Before"), empty(), empty(), p("Two are fine"), empty(), empty(), empty(), p("After")]);
    assert_eq!(codes(&found), [("empty-paragraphs", 4)]);
    assert_eq!(found[0].message, "3 empty paragraphs in a row after “Two are fine”.");
    assert_eq!(found[0].excerpt, "");
    let options = Options { empty_paragraphs: 2, ..Options::default() };
    let both = check_document(&document(&[p("Before"), empty(), empty(), p("After")]), &options).unwrap();
    assert_eq!(codes(&both), [("empty-paragraphs", 1)]);
    // A table between empty paragraphs breaks the run.
    let table = r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#.to_owned();
    assert!(check(&[empty(), empty(), table, empty()]).is_empty());
}

#[test]
fn parentheses_and_quotes_pair_up_to_the_next_heading() {
    let found = check(&[
        p("Options a) one, b) two and (a) three (see item 1) here."),
        p("“A quotation"),
        p("that ends here.”"),
        p("An aside (never closed"),
        heading(1, "Next"),
        p("Closed) for nothing."),
        p("“Open again"),
    ]);
    assert_eq!(codes(&found), [("unbalanced-parenthesis", 3), ("unbalanced-parenthesis", 5), ("unbalanced-quote", 6)]);
    assert_eq!(found[0].message, "`(` is never closed before the next heading.");
    assert_eq!(found[1].message, "`)` closes a parenthesis that was not opened.");
}

#[test]
fn font_or_size_changing_inside_a_paragraph() {
    let run = |font: &str, size: &str, text: &str| format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:sz w:val="{size}"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#);
    let body = [
        format!("<w:p>{}{}</w:p>", run("Arial", "24", "Most of the paragraph is Arial "), run("Courier New", "24", "but this")),
        format!("<w:p>{}{}</w:p>", run("Arial", "24", "Same font, "), run("Arial", "16", "smaller")),
        format!("<w:p>{}{}</w:p>", run("Arial", "24", "Punctuation alone"), run("Times", "24", " –")),
        format!(r#"<w:p>{}<w:r><w:rPr><w:rFonts w:ascii="Times"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>12</w:t></w:r></w:p>"#, run("Arial", "24", "A raised note mark")),
    ];
    let found = check(&body);
    assert_eq!(codes(&found), [("font-change", 0), ("font-change", 1)]);
    assert_eq!(found[0].message, "Part of the paragraph is in another font: Courier New here, Arial in the rest.");
    assert_eq!(found[1].message, "Part of the paragraph is in another size: 8 pt here, 12 pt in the rest.");
    assert_eq!(found[0].severity, Severity::Info);
}

#[test]
fn list_items_follow_the_list_punctuation() {
    let found = check(&[
        p("The requests:"),
        item(0, "first;"),
        item(0, "second"),
        item(0, "third;"),
        item(0, "sub-items follow:"),
        item(1, "one;"),
        item(1, "two."),
        item(0, "last; and"),
        p("A paragraph between lists."),
        item(0, "no semicolons here"),
        item(0, "so nothing to follow"),
    ]);
    assert_eq!(codes(&found), [("list-punctuation", 2), ("list-punctuation", 7)]);
    assert!(found[1].message.contains("last item"));
}

#[test]
fn rendered_findings_say_which_the_template_text_has() {
    let template = document(&[p("Fixed  text."), p("Dear {{ title }} {{ name }}.")]);
    let rendered = document(&[p("Fixed  text."), p("Dear  Ada.")]);
    let found = check_rendered(&rendered, &template, &Options::default()).unwrap();
    assert_eq!(found.iter().map(|f| (f.code, f.paragraph, f.in_template)).collect::<Vec<_>>(),
        [("double-space", 0, true), ("double-space", 1, false)]);
    // Runs of empty paragraphs differ by the text before them.
    let template = document(&[p("Intro"), empty(), empty(), empty(), p("{% if a %}Body{% endif %}"), p("End")]);
    let rendered = document(&[p("Intro"), empty(), empty(), empty(), p(""), empty(), empty(), p("End")]);
    let found = check_rendered(&rendered, &template, &Options::default()).unwrap();
    assert_eq!(found.iter().map(|f| (f.code, f.paragraph, f.in_template)).collect::<Vec<_>>(), [("empty-paragraphs", 1, false)]);
}

#[test]
fn text_boxes_are_read_once_after_their_paragraph() {
    let text_box = r#"<w:p><w:r><w:t>Anchor</w:t></w:r><w:r><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="wps"><w:drawing><w:txbxContent><w:p><w:r><w:t>In the  box</w:t></w:r></w:p></w:txbxContent></w:drawing></mc:Choice><mc:Fallback><w:pict><w:txbxContent><w:p><w:r><w:t>In the  box</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#;
    let docx = document(&[text_box.to_owned(), p("After  the box")]);
    let found = check_document(&docx, &Options::default()).unwrap();
    assert_eq!(codes(&found), [("double-space", 1), ("double-space", 2)]);
    // The markers land on the same paragraphs.
    let marked = place_markers(&docx, &found, "CHK").unwrap();
    let xml = Package::from_bytes(&marked).unwrap().get_string("word/document.xml").unwrap();
    let box_paragraph = xml.find("In the  box").unwrap();
    let start = xml.find(r#"w:name="CHK0""#).unwrap();
    assert!(start < box_paragraph && xml[start..box_paragraph].matches("<w:p>").count() == 0, "{xml}");
    assert!(xml.find(r#"w:name="CHK1""#).unwrap() > xml.rfind("In the  box").unwrap());
}

#[test]
fn markers_wrap_the_finding_paragraphs_in_a_copy() {
    let docx = with_part(document(&[p("One"), p("Two  spaces")]), "word/document.xml",
        &format!(r#"<w:document xmlns:w="{W}"><w:body><w:p><w:bookmarkStart w:id="7" w:name="mine"/><w:r><w:t>One</w:t></w:r><w:bookmarkEnd w:id="7"/></w:p>{}</w:body></w:document>"#, p("Two  spaces")));
    let found = check_document(&docx, &Options::default()).unwrap();
    assert_eq!(codes(&found), [("double-space", 1)]);
    let marked = place_markers(&docx, &found, "CHK").unwrap();
    let xml = Package::from_bytes(&marked).unwrap().get_string("word/document.xml").unwrap();
    let paragraph = &xml[xml.rfind("<w:p>").unwrap()..];
    for name in ["CHK0", "CHKE0"] { assert!(paragraph.contains(&format!(r#"w:name="{name}""#)), "{xml}"); }
    assert!(paragraph.contains(r#"<w:bookmarkEnd w:id="8"/>"#) && paragraph.contains(r#"<w:bookmarkEnd w:id="9"/>"#), "{xml}");
    assert!(paragraph.find("bookmarkEnd").unwrap() > paragraph.find("Two  spaces").unwrap());
    assert_eq!(xml.matches("bookmarkStart").count(), 3);
    assert_eq!(place_markers(&docx, &[], "CHK").unwrap(), docx);
}

#[test]
fn element_tags_lose_what_shares_their_element() {
    let cell = |text: &str| format!(r#"<w:tc><w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p></w:tc>"#);
    let body = [
        p("{%p if a %}"),
        p("Kept text {%p if b %} lost"),
        p("{%p if c %}{%p endif %}"),
        format!("<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>", cell("{%tr for x in xs %}"), cell("lost cell"), cell("{{ x }}"), cell("")),
        p("{%p endif %}"),
    ];
    let found = check_template(&document(&body), None, &Options::default()).unwrap();
    assert_eq!(codes(&found), [("element-tag-with-content", 1), ("element-tags-share-element", 2), ("element-tag-with-content", 3)]);
    assert!(found[0].message.contains("“Kept text lost”"), "{}", found[0].message);
    assert!(found[1].message.starts_with("2 tags in one paragraph"), "{}", found[1].message);
    assert!(found[2].message.contains("table row") && found[2].message.contains("lost cell"), "{}", found[2].message);
}

#[test]
fn a_trim_before_a_formatted_paragraph() {
    let formatted = |properties: &str, text: &str| format!(r#"<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#);
    let border = r#"<w:pBdr><w:top w:val="single" w:sz="4"/></w:pBdr>"#;
    let tabs = r#"<w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs>"#;
    let body = [
        p("{% if a -%}"),
        formatted(border, "Bordered"),
        p("{% if b -%}"),
        empty(),
        formatted(tabs, "Tabbed, after an empty paragraph the trim removes"),
        p("{% if c -%} text after the tag"),
        formatted(border, "Not joined"),
        p("{% if d -%}"),
        p("Plain"),
        formatted(r#"<w:pBdr><w:top w:val="nil"/></w:pBdr>"#, "{% endif %}{% endif %}{% endif %}{% endif %}"),
    ];
    let found = check_template(&document(&body), None, &Options::default()).unwrap();
    assert_eq!(codes(&found), [("trim-joins-formatted-paragraph", 0), ("trim-joins-formatted-paragraph", 2), ("trim-deletes-text", 5), ("trim-joins-formatted-paragraph", 5)]);
    assert!(found[0].message.contains("a border") && found[1].message.contains("tab stops"));
    assert!(found[2].message.contains("“text after the tag”"), "{}", found[2].message);
    // Text after the tag survives when no later run follows, and a later
    // tag in the same run stops the deletion.
    let kept = check_template(&document(&[p("{% if a -%} kept{% endif %}")]), None, &Options::default()).unwrap();
    assert!(kept.is_empty(), "{kept:?}");
    let runs = r#"<w:p><w:r><w:t xml:space="preserve">A {% if a -%} lost</w:t></w:r><w:r><w:t xml:space="preserve"> next{% endif %}</w:t></w:r></w:p>"#;
    assert_eq!(codes(&check_template(&document(&[runs.to_owned()]), None, &Options::default()).unwrap()), [("trim-deletes-text", 0)]);
}

#[test]
fn jinja_where_it_is_easy_to_miss_or_not_rendered() {
    let notes = |kind: &str, text: &str| format!(r#"<w:{kind}s xmlns:w="{W}"><w:{kind} w:id="1"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:{kind}></w:{kind}s>"#);
    let text_box = r#"<w:p><w:r><w:drawing><w:txbxContent><w:p><w:r><w:t>{{ boxed }}</w:t></w:r></w:p><w:p><w:r><w:t>{{ again }}</w:t></w:r></w:p></w:txbxContent></w:drawing></w:r></w:p>"#;
    let mut docx = document(&[p("{{ body }}"), text_box.to_owned()]);
    docx = with_part(docx, "word/header1.xml", &format!(r#"<w:hdr xmlns:w="{W}">{}</w:hdr>"#, p("Page {{ page }}")));
    docx = with_part(docx, "word/footnotes.xml", &notes("footnote", "{{ note }}"));
    docx = with_part(docx, "word/endnotes.xml", &notes("endnote", "{{ end }}"));
    let found = check_template(&docx, None, &Options::default()).unwrap();
    let summary: Vec<(&str, &str, Severity)> = found.iter().map(|f| (f.code, f.part.as_str(), f.severity)).collect();
    assert_eq!(summary, [
        ("jinja-in-text-box", "word/document.xml", Severity::Info),
        ("jinja-in-header", "word/header1.xml", Severity::Info),
        ("jinja-in-footnote", "word/footnotes.xml", Severity::Info),
        ("jinja-not-rendered", "word/endnotes.xml", Severity::Warning),
    ]);
    assert_eq!(found[0].paragraph, 2);
}

#[test]
fn number_filters_on_locale_text_with_data() {
    let docx = document(&[
        p("Total {{ total|float }} and {{ count|int }}"),
        p("{% for item in items %}{{ item.value|float }}{% endfor %}"),
    ]);
    assert!(check_template(&docx, None, &Options::default()).unwrap().is_empty());
    let context = json!({"total": "1.234,56", "count": 3, "items": [{"value": "10.5"}, {"value": "0,5"}]});
    let found = check_template(&docx, Some(&context), &Options::default()).unwrap();
    assert_eq!(codes(&found), [("number-filter-on-text", 0), ("number-filter-on-text", 1)]);
    assert!(found[0].message.starts_with("`total|float` converts"), "{}", found[0].message);
    assert!(found[1].message.contains("“0,5”"), "{}", found[1].message);
}

#[test]
fn similar_names_point_at_the_rarer_one() {
    let docx = document(&[
        p("{{ nome_reclamante }} and {{ nome_reclamante }}"),
        p("{{ nome_reclamate }}"),
        p("{{ parte1 }} {{ parte2 }} {{ autor }} {{ autora }} {{ capa.comarca }} {{ capa.comarac }}"),
    ]);
    let found = check_template(&docx, None, &Options::default()).unwrap();
    assert_eq!(codes(&found), [("similar-names", 1), ("similar-names", 2)]);
    let messages: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
    assert!(messages.iter().any(|m| m.starts_with("`nome_reclamate` (read once) and `nome_reclamante` (read 2 times)")), "{messages:?}");
    assert!(messages.iter().any(|m| m.contains("`capa.comarac`") && m.contains("`capa.comarca`")), "{messages:?}");
}

#[test]
fn a_template_that_does_not_compile_still_gets_the_other_checks() {
    let found = check_template(&document(&[p("{%p if a %} lost"), p("{{ broken")]), None, &Options::default()).unwrap();
    assert_eq!(codes(&found), [("element-tag-with-content", 0)]);
}

#[test]
fn heading_styles_by_name_and_prefix() {
    let styles = format!(r#"<w:styles xmlns:w="{W}"><w:style w:type="paragraph" w:styleId="H1"><w:name w:val="heading 1"/></w:style><w:style w:type="paragraph" w:styleId="T2"><w:name w:val="Título 2"/></w:style><w:style w:type="paragraph" w:styleId="Sub"><w:name w:val="My sub"/><w:basedOn w:val="T2"/></w:style></w:styles>"#);
    let styled = |id: &str, text: &str| format!(r#"<w:p><w:pPr><w:pStyle w:val="{id}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#);
    let docx = with_part(document(&[styled("H1", "One"), styled("Sub", "Two"), styled("T2", "Three")]), "word/styles.xml", &styles);
    assert!(check_document(&docx, &Options::default()).unwrap().is_empty());
    let options = Options { heading_style_prefixes: vec!["título".into()], ..Options::default() };
    assert_eq!(codes(&check_document(&docx, &options).unwrap()), [("empty-heading", 1), ("empty-heading", 2)]);
}
