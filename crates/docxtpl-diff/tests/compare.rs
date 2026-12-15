//! Behaviour of the comparison on synthetic documents built in the test.

use docxtpl_diff::{Change, Comparison, Mode, Options, compare};
use docxtplrs::package::{Package, minimal_docx};

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml" xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid""#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A paragraph with a stable paraId and plain runs.
fn p(id: &str, text: &str) -> String {
    format!(r#"<w:p w14:paraId="{id}"><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

struct Doc {
    body: String,
    parts: Vec<(String, String)>,
    rels: Vec<(String, String, String, bool)>,
}

impl Doc {
    fn new(body: impl Into<String>) -> Doc {
        Doc {
            body: body.into(),
            parts: Vec::new(),
            rels: Vec::new(),
        }
    }
    fn part(mut self, name: &str, xml: impl Into<String>) -> Doc {
        self.parts.push((name.into(), xml.into()));
        self
    }
    /// A relationship of the main part.
    fn rel(mut self, id: &str, kind: &str, target: &str, external: bool) -> Doc {
        self.rels
            .push((id.into(), kind.into(), target.into(), external));
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let mut pkg = Package::from_bytes(&minimal_docx("")).expect("package");
        let doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{}<w:sectPr/></w:body></w:document>"#,
            self.body
        );
        pkg.set("word/document.xml", doc.into_bytes());
        for (name, xml) in &self.parts {
            pkg.set(name, xml.clone().into_bytes());
        }
        let rels: String = self
            .rels
            .iter()
            .map(|(id, kind, target, external)| {
                let mode = if *external {
                    r#" TargetMode="External""#
                } else {
                    ""
                };
                format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"{mode}/>"#)
            })
            .collect();
        pkg.set("word/_rels/document.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#).into_bytes());
        pkg.to_bytes().expect("bytes")
    }
}

fn run(a: &Doc, b: &Doc) -> Comparison {
    run_with(a, b, &Options::default())
}

fn run_with(a: &Doc, b: &Doc, options: &Options) -> Comparison {
    let cmp = compare(&a.bytes(), &b.bytes(), options).expect("compare");
    // Every quote is copied, literally, from one of the two documents.
    let texts: Vec<String> = [&cmp.diff().a, &cmp.diff().b]
        .iter()
        .flat_map(|d| d.blocks.iter().map(|b| b.text.clone()))
        .collect();
    for c in cmp.changes() {
        if let Some(q) = c.quote.strip_suffix('…').or(Some(c.quote.as_str()))
            && c.cls != "comment"
            && !q.is_empty()
            && c.location.block >= 0
        {
            let collapsed: Vec<String> = texts
                .iter()
                .map(|t| docxtpl_diff::text::collapse(t))
                .collect();
            assert!(
                collapsed.iter().any(|t| t.contains(q)) || c.quote.contains('['),
                "quote not in the documents: {q:?}"
            );
        }
    }
    cmp
}

fn summary(cmp: &Comparison) -> Vec<(String, String, String, String, String)> {
    cmp.changes()
        .iter()
        .map(|c: &Change| {
            (
                c.id.clone(),
                c.cls.to_string(),
                c.subclass.clone(),
                c.severity.to_string(),
                c.action.to_string(),
            )
        })
        .collect()
}

fn one(cmp: &Comparison) -> &Change {
    assert_eq!(cmp.changes().len(), 1, "{:#?}", summary(cmp));
    &cmp.changes()[0]
}

fn row(
    id: &str,
    cls: &str,
    sub: &str,
    sev: &str,
    action: &str,
) -> (String, String, String, String, String) {
    (id.into(), cls.into(), sub.into(), sev.into(), action.into())
}

#[test]
fn identical_documents_have_no_changes() {
    let d = Doc::new(p("00000001", "Same text.") + &p("00000002", "Second."));
    let cmp = run(&d, &d);
    assert!(cmp.changes().is_empty());
    assert!(cmp.stats().body_identical);
    assert!(cmp.text().contains("no changes"));
}

#[test]
fn text_axes_and_severities() {
    let a = Doc::new(
        p("0000000A", "The fee is due in 30 days.")
            + &p("0000000B", "Pay  now")
            + &p("0000000C", "Signed by THE PARTIES")
            + &p("0000000D", "não, pague")
            + &p("0000000E", "está aqui"),
    );
    let b = Doc::new(
        p("0000000A", "The fee is due in 90 days.")
            + &p("0000000B", "Pay now")
            + &p("0000000C", "Signed by the parties")
            + &p("0000000D", "não pague")
            + &p("0000000E", "esta aqui"),
    );
    let cmp = run(&a, &b);
    assert_eq!(
        summary(&cmp),
        vec![
            row("p:0000000A:word", "text", "word", "substantive", "mod"),
            row(
                "p:0000000B:whitespace",
                "text",
                "whitespace",
                "cosmetic",
                "mod"
            ),
            row("p:0000000C:case", "text", "case", "cosmetic", "mod"),
            row(
                "p:0000000D:punctuation",
                "text",
                "punctuation",
                "substantive",
                "mod"
            ),
            row(
                "p:0000000E:accents",
                "text",
                "accents",
                "substantive",
                "mod"
            ),
        ]
    );
    assert_eq!(
        cmp.changes()[0].detail,
        "The fee is due in [-30-] [+90+] days."
    );
    assert_eq!(cmp.changes()[0].before, "The fee is due in 30 days.");
}

#[test]
fn jinja_logic_is_its_own_class() {
    let a = Doc::new(
        p(
            "00000010",
            "{% if party.kind == 'company' %}The company{% endif %} pays.",
        ) + &p("00000011", "Dear {{ client_name }},"),
    );
    let b = Doc::new(
        p(
            "00000010",
            "{% if party.kind == 'company' and signed %}The company{% endif %} pays.",
        ) + &p("00000011", "Dear {{ customer }},"),
    );
    let cmp = run(&a, &b);
    assert_eq!(
        summary(&cmp),
        vec![
            row(
                "p:00000010:condition",
                "logic",
                "condition",
                "substantive",
                "mod"
            ),
            row(
                "p:00000011:variable",
                "logic",
                "variable",
                "substantive",
                "mod"
            ),
        ]
    );
    assert_eq!(cmp.changes()[1].label, "Variable: client_name → customer");
    let inv = cmp.inventory();
    assert_eq!(inv.variables.added, vec!["customer", "signed"]);
    assert_eq!(inv.variables.removed, vec!["client_name"]);
    assert_eq!((inv.tags_before, inv.tags_after), (3, 3));
}

#[test]
fn integrity_problems_say_which_are_new() {
    let a = Doc::new(p("00000020", "{% if a %}open"));
    let b = Doc::new(
        p("00000020", "{% if a %}open {{ b ")
            + &p("00000021", "{% for x in items %}{% set y = x %}"),
    );
    let cmp = run(&a, &b);
    let kinds: Vec<(&str, bool)> = cmp
        .inventory()
        .problems
        .iter()
        .map(|p| (p.kind, p.new))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("unclosed_delimiter", true),
            ("unclosed_block", false),
            ("unclosed_block", true)
        ]
    );
    // `{{ b` never closes, so it names nothing.
    assert_eq!(cmp.inventory().variables.added, vec!["items"]);
}

#[test]
fn added_paragraphs_in_a_row_are_one_block() {
    let a = Doc::new(p("00000030", "Start.") + &p("00000031", "End."));
    let b = Doc::new(
        p("00000030", "Start.")
            + &p("00000032", "First new paragraph here.")
            + &p("00000033", "Second new paragraph here.")
            + &p("00000031", "End."),
    );
    let c = one(&run(&a, &b)).clone();
    assert_eq!(
        (c.id.as_str(), c.label.as_str(), c.action),
        ("p:00000032:paragraph", "Text block added", "add")
    );
    assert_eq!(c.nodes, vec!["u-b-2"]);
    assert_eq!(c.paragraphs.len(), 2);
    let one_added = one(&run(
        &a,
        &Doc::new(p("00000030", "Start.") + &p("00000034", "Only one.") + &p("00000031", "End.")),
    ))
    .clone();
    assert_eq!(one_added.label, "Paragraph added");
    let removed = one(&run(&b, &a)).clone();
    assert_eq!(
        (removed.label.as_str(), removed.location.side),
        ("Text block removed", "a")
    );
}

#[test]
fn moved_paragraph_and_moved_sentence() {
    let a = Doc::new(
        p("00000040", "Alpha paragraph stays first.")
            + &p("00000041", "Beta paragraph stays here.")
            + &p("00000042", "Gamma paragraph will move to the top."),
    );
    let b = Doc::new(
        p("00000042", "Gamma paragraph will move to the top.")
            + &p("00000040", "Alpha paragraph stays first.")
            + &p("00000041", "Beta paragraph stays here."),
    );
    let c = one(&run(&a, &b)).clone();
    assert_eq!(
        (c.id.as_str(), c.label.as_str(), c.action),
        ("p:00000042:move", "Paragraph moved", "move")
    );
    assert_eq!(c.moved.as_ref().map(|m| m.kind), Some("paragraph"));

    let a = Doc::new(
        p(
            "00000050",
            "The first clause stays exactly where it was. It defines the parties to this agreement. This sentence about late payment interest moves elsewhere.",
        ) + &p(
            "00000051",
            "Second paragraph stays put in its place. It covers the duration of the contract.",
        ),
    );
    let b = Doc::new(
        p(
            "00000050",
            "The first clause stays exactly where it was. It defines the parties to this agreement.",
        ) + &p(
            "00000051",
            "Second paragraph stays put in its place. It covers the duration of the contract. This sentence about late payment interest moves elsewhere.",
        ),
    );
    let cmp = run(&a, &b);
    assert_eq!(
        summary(&cmp),
        vec![row(
            "p:00000050:move",
            "structure",
            "move",
            "substantive",
            "move"
        )]
    );
    assert_eq!(cmp.changes()[0].label, "Sentence moved");
    let html = cmp.render(Mode::Unified).html;
    assert!(
        html.contains(r#"class="mv-out""#)
            && html.contains(r#"class="mv-in""#)
            && html.contains("moved to")
    );
}

#[test]
fn formatting_is_one_gesture_with_its_axes() {
    let a = Doc::new(r#"<w:p w14:paraId="00000060"><w:r><w:t>Bold soon</w:t></w:r></w:p>"#);
    let b = Doc::new(
        r#"<w:p w14:paraId="00000060"><w:r><w:rPr><w:b/><w:u w:val="single"/></w:rPr><w:t>Bold soon</w:t></w:r></w:p>"#,
    );
    let c = one(&run(&a, &b)).clone();
    assert_eq!(
        (c.cls, c.subclass.as_str(), c.severity),
        ("format", "bold", "cosmetic")
    );
    assert_eq!(c.axes, vec!["bold", "underline"]);
    assert_eq!(c.label, "Format: bold and underline");
    assert_eq!(c.detail, "+ bold, underline");

    let indented = Doc::new(
        r#"<w:p w14:paraId="00000060"><w:pPr><w:ind w:left="1134"/></w:pPr><w:r><w:t>Bold soon</w:t></w:r></w:p>"#,
    );
    let c = one(&run(&a, &indented)).clone();
    assert_eq!(
        (c.subclass.as_str(), c.detail.as_str()),
        ("indentation", "left indent default → 2cm")
    );
}

#[test]
fn word_noise_is_not_a_change() {
    let a = Doc::new(
        r#"<w:p w14:paraId="00000070" w:rsidR="00AB12CD"><w:r w:rsidR="00AB12CD"><w:t>Same words</w:t></w:r></w:p>"#,
    );
    let b = Doc::new(
        r#"<w:p w14:paraId="00000070" w:rsidR="00FF0000"><w:proofErr w:type="spellStart"/><w:bookmarkStart w:id="0" w:name="_GoBack"/><w:r><w:t>Same</w:t></w:r><w:r><w:rPr><w:lang w:val="pt-BR"/></w:rPr><w:t xml:space="preserve"> words</w:t></w:r><w:bookmarkEnd w:id="0"/><w:proofErr w:type="spellEnd"/></w:p>"#,
    );
    assert!(run(&a, &b).changes().is_empty());
}

fn with_comment(text: &str, comment: &str, cid: &str, durable: &str) -> Doc {
    let body = format!(
        r#"<w:p w14:paraId="00000080"><w:r><w:t xml:space="preserve">Before </w:t></w:r><w:commentRangeStart w:id="{cid}"/><w:r><w:t>{text}</w:t></w:r><w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r><w:r><w:t xml:space="preserve"> after.</w:t></w:r></w:p>"#
    );
    Doc::new(body)
        .part("word/comments.xml", format!(r#"<w:comments {NS}><w:comment w:id="{cid}" w:author="Ana" w:date="2024-01-02T10:00:00Z"><w:p w14:paraId="0C000001"><w:r><w:t>{comment}</w:t></w:r></w:p></w:comment></w:comments>"#))
        .part("word/commentsIds.xml", format!(r#"<w16cid:commentsIds {NS}><w16cid:commentId w16cid:paraId="0C000001" w16cid:durableId="{durable}"/></w16cid:commentsIds>"#))
        .rel("rId1", "comments", "comments.xml", false)
        .rel("rId2", "commentsIds", "commentsIds.xml", false)
}

#[test]
fn comments_match_by_durable_id_and_classify() {
    let a = with_comment("the anchored words", "Check this", "3", "1A2B3C4D");
    // Word renumbers `w:id` on save; the durableId keeps the identity.
    let b = with_comment("the anchored words", "Check this again", "9", "1A2B3C4D");
    let cmp = run(&a, &b);
    assert_eq!(
        summary(&cmp),
        vec![row(
            "c:1A2B3C4D:text",
            "comment",
            "text",
            "substantive",
            "mod"
        )]
    );
    assert_eq!(cmp.changes()[0].target, "cmt-b-9");

    let plain = Doc::new(p("00000080", "Before the anchored words after."));
    let added = one(&run(&plain, &a)).clone();
    assert_eq!(
        (added.id.as_str(), added.label.as_str(), added.action),
        ("c:1A2B3C4D:comment", "Comment added", "add")
    );
    let html = run(&plain, &a).render(Mode::Unified).html;
    assert!(html.contains(r#"class="cmt cmt-add""#) && html.contains(r#"class="anch anch-add""#));
}

#[test]
fn caller_identity_matches_comments_whose_text_changed() {
    let a = with_comment("words", "{{deadline:When is it due?}}", "1", "00000001");
    let b = with_comment(
        "words",
        "{{deadline:Enter the payment date printed on the invoice}}",
        "2",
        "00000002",
    );
    // Without an identity, new durableId and new text: removed plus added.
    let actions: Vec<&str> = run(&a, &b).changes().iter().map(|c| c.action).collect();
    assert_eq!(actions, vec!["del", "add"]);
    let tag = regex_lite_tag();
    let options = Options {
        comment_identity: Some(Box::new(tag)),
        ..Options::default()
    };
    let cmp = run_with(&a, &b, &options);
    assert_eq!(
        summary(&cmp),
        vec![row(
            "c:00000002:text",
            "comment",
            "text",
            "substantive",
            "mod"
        )]
    );
    assert_eq!(cmp.changes()[0].quote, "deadline");
}

fn regex_lite_tag() -> impl Fn(&str) -> Option<String> {
    |text: &str| {
        let t = text.trim();
        let inner = t.strip_prefix("{{")?.strip_suffix("}}")?;
        let (tag, _) = inner.split_once(':')?;
        Some(tag.trim().to_string())
    }
}

#[test]
fn footnote_link_and_header() {
    let note = |t: &str| {
        format!(
            r#"<w:footnotes {NS}><w:footnote w:id="1"><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        )
    };
    let body = r#"<w:p w14:paraId="00000090"><w:r><w:t>See note</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#;
    let a = Doc::new(body)
        .part("word/footnotes.xml", note("Old note text"))
        .rel("rId1", "footnotes", "footnotes.xml", false);
    let b = Doc::new(body)
        .part("word/footnotes.xml", note("New note text"))
        .rel("rId1", "footnotes", "footnotes.xml", false);
    let c = one(&run(&a, &b)).clone();
    assert_eq!(
        (c.id.as_str(), c.cls, c.label.as_str()),
        ("p:00000090:note", "text", "Footnote changed")
    );
    assert_eq!(c.detail, "[-Old-] [+New+] note text");

    let link = |rid: &str| {
        format!(
            r#"<w:p w14:paraId="00000091"><w:hyperlink r:id="{rid}"><w:r><w:t>site</w:t></w:r></w:hyperlink></w:p>"#
        )
    };
    let a = Doc::new(link("rId9")).rel("rId9", "hyperlink", "https://example.com/a", true);
    let b = Doc::new(link("rId9")).rel("rId9", "hyperlink", "https://example.com/b", true);
    let c = one(&run(&a, &b)).clone();
    assert_eq!(
        (c.id.as_str(), c.label.as_str(), c.detail.as_str()),
        (
            "p:00000091:link",
            "Link changed",
            "https://example.com/a → https://example.com/b"
        )
    );
}

#[test]
fn headers_are_compared() {
    let header = |t: &str| format!(r#"<w:hdr {NS}><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:hdr>"#);
    let build = |t: &str| {
        let mut d = Doc::new(p("000000A0", "Body."))
            .part("word/header1.xml", header(t))
            .rel("rId9", "header", "header1.xml", false);
        d.body = format!(
            r#"{}<w:sectPr><w:headerReference w:type="default" r:id="rId9"/></w:sectPr>"#,
            d.body
        );
        d
    };
    let cmp = run(&build("Company letterhead"), &build("New letterhead"));
    let c = one(&cmp);
    assert_eq!(
        (c.id.as_str(), c.label.as_str(), c.location.label.as_str()),
        ("d:header", "Header changed", "header (default)")
    );
}

#[test]
fn package_parts_and_properties() {
    let props = |v: &str| {
        format!(
            r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="2" name="status"><vt:lpwstr>{v}</vt:lpwstr></property><property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="3" name="sync"><vt:lpwstr>{v}</vt:lpwstr></property></Properties>"#
        )
    };
    let a = Doc::new(p("000000B0", "Text."))
        .part("docProps/custom.xml", props("draft"))
        .part("word/extra.xml", "<x>1</x>");
    let b = Doc::new(p("000000B0", "Text."))
        .part("docProps/custom.xml", props("final"))
        .part("word/extra.xml", "<x>2</x>");
    let options = Options {
        ignored_properties: vec!["sync".into()],
        ..Options::default()
    };
    let cmp = run_with(&a, &b, &options);
    assert_eq!(
        summary(&cmp),
        vec![
            row("d:property", "property", "property", "metadata", "mod"),
            row("d:part", "structure", "part", "substantive", "mod"),
        ]
    );
    assert_eq!(cmp.changes()[0].detail, "status: draft → final");
    assert_eq!(cmp.stats().ignored_parts, vec!["docProps/custom.xml#sync"]);
}

#[test]
fn outputs_are_deterministic_and_complete() {
    let a = Doc::new(p("000000C0", "One {{ x }} two.") + &p("000000C1", "Gone paragraph."));
    let b = Doc::new(p("000000C0", "One {{ y }} three."));
    let first = run(&a, &b).to_json();
    let second = run(&a, &b).to_json();
    assert_eq!(first, second);
    let cmp = run(&a, &b);
    let text = cmp.text();
    for c in cmp.changes() {
        assert!(text.contains(&c.id), "{text}");
    }
    let page = cmp.html_page(Mode::Side);
    assert!(
        page.starts_with("<!doctype html>")
            && page.contains("scell scell-a")
            && page.contains("<del>")
    );
    assert!(page.contains(r#"class="jinja jinja-output""#));
}

#[test]
fn unreadable_inputs_are_errors() {
    let good = Doc::new(p("000000D0", "x")).bytes();
    assert!(compare(b"not a zip", &good, &Options::default()).is_err());
    let mut pkg = Package::from_bytes(&good).expect("package");
    pkg.set(
        "word/document.xml",
        br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#
            .to_vec(),
    );
    let no_body = pkg.to_bytes().expect("bytes");
    let err = compare(&good, &no_body, &Options::default())
        .err()
        .expect("error");
    assert!(err.to_string().contains("no document body"), "{err}");
}

#[test]
fn redline_marks_changes_in_the_later_version() {
    let pic = r#"<w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="10" cy="10"/><wp:docPr id="1" name="p"/></wp:inline></w:drawing></w:r>"#;
    let a = Doc::new(
        format!(
            r#"<w:p w14:paraId="000000E0"><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Pay within 30 days</w:t></w:r>{pic}<w:r><w:t xml:space="preserve"> of receipt.</w:t></w:r></w:p>"#
        ) + &p("000000E1", "This whole paragraph goes away.")
            + &p("000000E2", "Closing words."),
    );
    let b = Doc::new(
        format!(
            r#"<w:p w14:paraId="000000E0"><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Pay within 90 days</w:t></w:r>{pic}<w:r><w:t xml:space="preserve"> of receipt.</w:t></w:r></w:p>"#
        ) + &p("000000E2", "Closing words.")
            + &p("000000E3", "A brand new paragraph."),
    );
    let cmp = run(&a, &b);
    let marked = cmp.redline().expect("redline");
    let xml = Package::from_bytes(&marked)
        .expect("package")
        .get_string("word/document.xml")
        .expect("main part");
    // The edited word: old struck through in red, new on green, both bold.
    assert!(xml.contains(r#"<w:r><w:rPr><w:b/><w:strike/><w:shd w:val="clear" w:color="auto" w:fill="FED7D7"/></w:rPr><w:t xml:space="preserve">30</w:t></w:r>"#), "{xml}");
    assert!(xml.contains(r#"<w:rPr><w:b/><w:shd w:val="clear" w:color="auto" w:fill="C6F6D5"/></w:rPr><w:t xml:space="preserve">90</w:t>"#), "{xml}");
    // The picture is kept, in its place.
    assert_eq!(xml.matches("<w:drawing>").count(), 1);
    // The removed paragraph is back, struck through, before the paragraph that followed it.
    let removed = xml
        .find("This whole paragraph goes away.")
        .expect("removed paragraph");
    assert!(removed < xml.find("Closing words.").expect("kept paragraph"));
    // The new paragraph is on green.
    assert!(xml.contains(r#"<w:shd w:val="clear" w:color="auto" w:fill="C6F6D5"/></w:rPr><w:t xml:space="preserve">A brand new paragraph.</w:t>"#));
    // Comparing the marked document with the later version shows only the removed text coming back.
    let again = compare(&marked, &b.bytes(), &Options::default()).expect("compare marked");
    assert!(again.changes().iter().all(|c| c.cls != "logic"));
}
