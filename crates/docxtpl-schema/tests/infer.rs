use docxtpl_schema::{infer_docx, infer_source, Field, Kind};
use serde_json::json;

fn field(fields: &[Field], path: &str) -> Field {
    fields.iter().find(|f| f.path == path).cloned().unwrap_or_else(|| panic!("no field {path} in {:?}", fields.iter().map(|f| &f.path).collect::<Vec<_>>()))
}

fn kinds(source: &str) -> Vec<(String, Kind)> {
    infer_source(source).unwrap().fields().into_iter().map(|f| (f.path, f.kind)).collect()
}

#[test]
fn attributes_make_nested_objects_in_reading_order() {
    let inference = infer_source("{{ provider.name }} and {{ client.name }} in {{ client.address.city }}").unwrap();
    assert_eq!(inference.sample(), json!({"provider": {"name": null}, "client": {"name": null, "address": {"city": null}}}));
    assert_eq!(inference.schema()["properties"]["client"]["properties"]["address"], json!({
        "type": "object", "properties": {"city": {"type": ["string", "null"]}}, "additionalProperties": false,
    }));
}

#[test]
fn loops_make_lists_of_the_shape_their_items_are_read_with() {
    let source = "{% for item in order.items %}{{ item.name }}: {{ item.price|round(2) }}{% for tag in item.tags %}{{ tag }}{% endfor %}{% endfor %}";
    let inference = infer_source(source).unwrap();
    assert_eq!(inference.sample(), json!({"order": {"items": [{"name": null, "price": null, "tags": [null]}]}}));
    let fields = inference.fields();
    assert_eq!(field(&fields, "order.items").kind, Kind::List);
    assert_eq!(field(&fields, "order.items[].price").kind, Kind::Number);
    assert_eq!(field(&fields, "order.items[].tags[]").kind, Kind::Text);
    assert!(field(&fields, "order.items[].name").verbatim);
}

#[test]
fn docxtpl_row_and_paragraph_loops_are_lists_too() {
    // `{%tr %}` and `{%p %}` are rewritten to plain tags before the parse.
    let body = "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>{%tr for p in parties %}</w:t></w:r></w:p></w:tc></w:tr>\
        <w:tr><w:tc><w:p><w:r><w:t>{{ p.name }}</w:t></w:r></w:p></w:tc></w:tr>\
        <w:tr><w:tc><w:p><w:r><w:t>{%tr endfor %}</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
        <w:p><w:r><w:t>{%p if signed %}</w:t></w:r></w:p><w:p><w:r><w:t>Signed</w:t></w:r></w:p><w:p><w:r><w:t>{%p endif %}</w:t></w:r></w:p>";
    let docx = docxtplrs::package::minimal_docx(body);
    let inference = infer_docx(&docx).unwrap();
    assert_eq!(inference.sample(), json!({"parties": [{"name": null}], "signed": null}));
}

#[test]
fn comparisons_give_text_with_its_expected_values_and_numbers() {
    let source = "{% if kind == 'company' %}A{% elif kind in ['person', 'trust'] %}B{% endif %}{% if days > 30 %}late{% endif %}{% if paid == true %}ok{% endif %}";
    let inference = infer_source(source).unwrap();
    let fields = inference.fields();
    let kind = field(&fields, "kind");
    assert_eq!((kind.kind, kind.options.clone()), (Kind::Text, vec!["company".to_owned(), "person".to_owned(), "trust".to_owned()]));
    assert!(kind.condition && !kind.verbatim);
    assert_eq!(field(&fields, "days").kind, Kind::Number);
    assert_eq!(field(&fields, "paid").kind, Kind::Boolean);
    assert_eq!(inference.schema()["properties"]["kind"], json!({"type": ["string", "null"], "examples": ["company", "person", "trust"]}));
}

#[test]
fn a_value_only_tested_for_truth_is_a_flag_and_a_printed_one_is_text() {
    assert_eq!(kinds("{% if vip %}VIP{% endif %}{% if note %}{{ note }}{% endif %}"), [("vip".into(), Kind::Boolean), ("note".into(), Kind::Text)]);
}

#[test]
fn local_names_stand_for_the_paths_they_were_given() {
    let source = "{% set c = client %}{{ c.name }}{% with a = c.address %}{{ a.city }}{% endwith %}{% set total = 0 %}{{ total }}";
    assert_eq!(infer_source(source).unwrap().sample(), json!({"client": {"name": null, "address": {"city": null}}}));
}

#[test]
fn key_value_loops_make_maps() {
    let inference = infer_source("{% for name, fee in fees.items() %}{{ name }} {{ fee.amount|float }}{% endfor %}{% for k, v in extra|dictsort %}{{ v }}{% endfor %}").unwrap();
    assert_eq!(inference.schema()["properties"]["fees"], json!({
        "type": "object",
        "additionalProperties": {"type": "object", "properties": {"amount": {"type": ["number", "null"]}}, "additionalProperties": false},
    }));
    assert_eq!(inference.sample(), json!({"fees": {}, "extra": {}}));
}

#[test]
fn list_filters_read_the_attributes_of_the_items() {
    let source = "{{ people|map(attribute='name')|join(', ') }} {{ lines|sum(attribute='amount') }} {{ (rows|first).label }} {% for x in tasks|selectattr('done') %}{{ x.title }}{% endfor %} {{ notes|length }}";
    let inference = infer_source(source).unwrap();
    assert_eq!(inference.sample(), json!({
        "people": [{"name": null}], "lines": [{"amount": null}], "rows": [{"label": null}], "tasks": [{"done": null, "title": null}], "notes": [null],
    }));
}

#[test]
fn called_names_are_functions_not_data() {
    let inference = infer_source("{{ format_date(signed_on) }} {{ today() }} {{ range(3)|list }}").unwrap();
    assert_eq!(inference.functions(), ["format_date", "today"]);
    assert_eq!(inference.sample(), json!({"signed_on": null}));
}

#[test]
fn macros_and_their_arguments_are_not_data() {
    let source = "{% macro row(label, value) %}{{ label }}: {{ value }}{% endmacro %}{{ row('Name', client.name) }}";
    let inference = infer_source(source).unwrap();
    assert_eq!(inference.sample(), json!({"client": {"name": null}}));
    assert!(inference.functions().is_empty());
}

#[test]
fn only_values_printed_as_given_are_verbatim() {
    let source = "{{ a }} {{ b|default('-') }} {{ c|upper }} {{ d|truncate(5) }} {% if e %}{{ e }}{% endif %} {{ f ~ '!' }} {{ g|custom }}";
    let fields = infer_source(source).unwrap().fields();
    let verbatim: Vec<&str> = fields.iter().filter(|f| f.verbatim).map(|f| f.path.as_str()).collect();
    assert_eq!(verbatim, ["a", "b", "c", "f"]);
}

#[test]
fn defaults_and_fallbacks_mark_optional_values() {
    let fields = infer_source("{{ title|default('Untitled') }} {{ subtitle or '' }} {% if extra is defined %}{{ extra }}{% endif %}").unwrap().fields();
    assert!(["title", "subtitle", "extra"].iter().all(|path| field(&fields, path).optional));
}

#[test]
fn arithmetic_and_indexes_give_numbers_and_lists() {
    let inference = infer_source("{{ price * quantity }} {{ items[0].name }} {{ label + ' (copy)' }} {{ matrix[i] }}").unwrap();
    assert_eq!(inference.sample(), json!({"price": null, "quantity": null, "items": [{"name": null}], "label": null, "matrix": {}, "i": null}));
}

#[test]
fn every_name_the_engine_reports_is_in_the_schema() {
    let inference = infer_source("{% for x in rows recursive %}{{ loop(x.children) }}{% endfor %}{{ caller is defined }}").unwrap();
    let names: Vec<&str> = inference.roots().map(|(name, _)| name).collect();
    assert_eq!(names, ["rows"]);
}

#[test]
fn values_passed_to_a_macro_take_the_shape_the_macro_reads() {
    let source = "{% macro card(person, show_email=false) %}{{ person.name }}{% if show_email %}{{ person.email }}{% endif %}{% for phone in person.phones %}{{ phone }}{% endfor %}{% endmacro %}\
        {{ card(client) }}{{ card(person=witness, show_email=true) }}";
    let inference = infer_source(source).unwrap();
    assert_eq!(inference.sample(), json!({
        "client": {"name": null, "email": null, "phones": [null]},
        "witness": {"name": null, "email": null, "phones": [null]},
    }));
}

#[test]
fn recursive_macros_are_followed_once() {
    let source = "{% macro tree(node) %}{{ node.label }}{% for child in node.children %}{{ tree(child) }}{% endfor %}{% endmacro %}{{ tree(root) }}";
    assert_eq!(infer_source(source).unwrap().sample(), json!({"root": {"label": null, "children": [null]}}));
}

#[test]
fn a_literal_searched_in_a_value_is_one_of_its_expected_values() {
    let fields = infer_source("{% if 'Yes' in answer|e %}A{% elif 'Partly' in answer %}B{% endif %}").unwrap().fields();
    assert_eq!(field(&fields, "answer").options, ["Partly", "Yes"]);
}

#[test]
fn type_tests_are_guards_and_do_not_set_a_type() {
    let inference = infer_source("{% if photo is string %}{{ photo }}{% elif photo is not mapping %}{% for p in photo %}{{ p }}{% endfor %}{% endif %}").unwrap();
    assert_eq!(field(&inference.fields(), "photo").kind, Kind::List);
}
