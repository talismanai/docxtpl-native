//! Infer the shape of the data a DOCX template reads.
//!
//! The template's Jinja is parsed into a syntax tree and walked once. Each
//! use of a value is evidence about its type:
//!
//! - `{{ client.name }}` makes `client` an object with a text `name`;
//! - `{% for item in order.items %}{{ item.price }}` makes `items` a list of
//!   objects with a `price`;
//! - `{% if kind == 'company' %}` makes `kind` text and records `company` as
//!   one of its expected values;
//! - `{{ total|round(2) }}`, `{% if days > 30 %}` and `a + b` make numbers;
//! - `{% if signed %}` alone makes a flag;
//! - `{% for key, value in fees.items() %}` makes a map with dynamic keys.
//!
//! Local names (`set`, `with`, loop targets, macro arguments) are followed to
//! the context path they stand for, so `{% set c = client %}{{ c.name }}`
//! still describes `client.name`. Names that the template only calls, such as
//! `format_date(x)`, are reported as functions and left out of the data.
//!
//! The result is a [JSON Schema](Inference::schema), a [sample
//! context](Inference::sample) with every value left unfilled, and a [flat
//! list of fields](Inference::fields). It is an inference: a value the
//! template only passes to a filter it does not know, or reads through a
//! dynamic key, is reported as text or as a map; the real data may differ.

use docxtplrs::template::TplCore;
use minijinja::machinery::ast::{self, CallArg, CompareOpKind, Expr, Stmt};
use minijinja::machinery::parse;
use minijinja::value::ValueKind;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

mod uses {
    /// Printed by `{{ }}`, directly or through a filter that keeps the value.
    pub const PRINTED: u16 = 1;
    /// Used as text: compared with a string, or passed to a text filter.
    pub const TEXT: u16 = 1 << 1;
    /// Used as a number: arithmetic, a numeric comparison or filter.
    pub const NUMBER: u16 = 1 << 2;
    /// Compared with `true` or `false`, or tested as a boolean.
    pub const BOOL: u16 = 1 << 3;
    /// Tested for truth alone (`{% if x %}`).
    pub const TRUTHY: u16 = 1 << 4;
    /// Has attributes read from it.
    pub const OBJECT: u16 = 1 << 5;
    /// Iterated, indexed by number, or passed to a list filter.
    pub const LIST: u16 = 1 << 6;
    /// Read through dynamic keys or iterated as key-value pairs.
    pub const MAP: u16 = 1 << 7;
    /// Only measured (`|length`): a list unless other evidence says text.
    pub const SIZED: u16 = 1 << 8;
    /// Given a fallback (`|default`, `is defined`, `or`).
    pub const OPTIONAL: u16 = 1 << 9;
    /// Decides a branch: tested, compared, or filtered on.
    pub const CONDITION: u16 = 1 << 10;
    /// Changed by an operation before use, so it is not printed as given.
    pub const TRANSFORMED: u16 = 1 << 11;
}
use uses::*;

/// The type a field resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Number,
    Boolean,
    Object,
    List,
    /// An object read through keys the template does not name.
    Map,
}

/// What the template does with one value.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    uses: u16,
    properties: Vec<(String, Shape)>,
    items: Option<Box<Shape>>,
    values: Option<Box<Shape>>,
    options: BTreeSet<String>,
}

impl Shape {
    fn property(&mut self, name: &str) -> &mut Shape {
        let index = match self.properties.iter().position(|(key, _)| key == name) {
            Some(index) => index,
            None => {
                self.properties.push((name.to_owned(), Shape::default()));
                self.properties.len() - 1
            }
        };
        &mut self.properties[index].1
    }

    /// The type the evidence points to; text when there is none.
    pub fn kind(&self) -> Kind {
        let u = self.uses;
        if u & LIST != 0 || self.items.is_some() {
            Kind::List
        } else if !self.properties.is_empty() || u & OBJECT != 0 {
            Kind::Object
        } else if self.values.is_some() || u & MAP != 0 {
            Kind::Map
        } else if u & TEXT != 0 || !self.options.is_empty() {
            Kind::Text
        } else if u & NUMBER != 0 {
            Kind::Number
        } else if u & BOOL != 0 {
            Kind::Boolean
        } else if u & PRINTED != 0 {
            Kind::Text
        } else if u & SIZED != 0 {
            Kind::List
        } else if u & TRUTHY != 0 {
            Kind::Boolean
        } else {
            Kind::Text
        }
    }

    /// Strings the template compares this value with.
    pub fn options(&self) -> impl Iterator<Item = &str> {
        self.options.iter().map(String::as_str)
    }

    fn schema(&self) -> Value {
        match self.kind() {
            Kind::Text => {
                let mut schema = json!({"type": ["string", "null"]});
                if !self.options.is_empty() {
                    schema["examples"] = self.options.iter().cloned().collect();
                }
                schema
            }
            Kind::Number => json!({"type": ["number", "null"]}),
            Kind::Boolean => json!({"type": ["boolean", "null"]}),
            Kind::List => {
                let items = self.items.as_deref().map_or_else(|| json!({"type": ["string", "null"]}), Shape::schema);
                json!({"type": "array", "items": items})
            }
            Kind::Object => {
                let properties: Map<String, Value> = self.properties.iter().map(|(name, shape)| (name.clone(), shape.schema())).collect();
                let additional = self.values.as_deref().map_or(Value::Bool(false), Shape::schema);
                json!({"type": "object", "properties": properties, "additionalProperties": additional})
            }
            Kind::Map => {
                let values = self.values.as_deref().map_or_else(|| json!({"type": ["string", "null"]}), Shape::schema);
                json!({"type": "object", "additionalProperties": values})
            }
        }
    }

    fn sample(&self) -> Value {
        match self.kind() {
            // A value not filled in yet is `null`, which the data can also
            // hold; an empty string is a value someone typed.
            Kind::Text | Kind::Number | Kind::Boolean => Value::Null,
            Kind::List => Value::Array(vec![self.items.as_deref().map_or(Value::Null, Shape::sample)]),
            Kind::Object => Value::Object(self.properties.iter().map(|(name, shape)| (name.clone(), shape.sample())).collect()),
            Kind::Map => Value::Object(Map::new()),
        }
    }

    fn fields(&self, path: &str, out: &mut Vec<Field>) {
        let kind = self.kind();
        out.push(Field {
            path: path.to_owned(),
            kind,
            options: self.options.iter().cloned().collect(),
            printed: self.uses & PRINTED != 0,
            condition: self.uses & CONDITION != 0,
            optional: self.uses & OPTIONAL != 0,
            verbatim: kind == Kind::Text && self.uses & PRINTED != 0 && self.uses & (CONDITION | TRANSFORMED) == 0,
        });
        match kind {
            Kind::List => {
                if let Some(items) = &self.items {
                    items.fields(&format!("{path}[]"), out);
                }
            }
            Kind::Object | Kind::Map => {
                for (name, shape) in &self.properties {
                    shape.fields(&format!("{path}.{name}"), out);
                }
                if let Some(values) = &self.values {
                    values.fields(&format!("{path}{{}}"), out);
                }
            }
            _ => {}
        }
    }
}

/// One field of the inferred data, with its path written as `a.b` for an
/// attribute, `a[]` for the items of a list and `a{}` for the values of a map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Field {
    pub path: String,
    pub kind: Kind,
    /// Strings the template compares the value with.
    pub options: Vec<String>,
    /// Printed by `{{ }}`.
    pub printed: bool,
    /// Decides a branch: tested, compared or filtered on.
    pub condition: bool,
    /// Has a fallback in the template.
    pub optional: bool,
    /// Text that is only printed, unchanged: replacing it with another string
    /// changes what the document shows and nothing else.
    pub verbatim: bool,
}

/// The data a template reads, as inferred from its Jinja.
#[derive(Clone, Debug, Default)]
pub struct Inference {
    roots: Vec<(String, Shape)>,
    functions: Vec<String>,
}

impl Inference {
    /// The top-level names and what the template does with each, in the
    /// order the template first reads them.
    pub fn roots(&self) -> impl Iterator<Item = (&str, &Shape)> {
        self.roots.iter().map(|(name, shape)| (name.as_str(), shape))
    }

    /// Names the template calls as functions, which the data cannot supply
    /// as JSON.
    pub fn functions(&self) -> &[String] {
        &self.functions
    }

    /// A JSON Schema of the context.
    pub fn schema(&self) -> Value {
        let properties: Map<String, Value> = self.roots.iter().map(|(name, shape)| (name.clone(), shape.schema())).collect();
        json!({"type": "object", "properties": properties, "additionalProperties": false})
    }

    /// A context with every value left unfilled: `null` for text, numbers
    /// and flags, one item per list and no keys per map.
    pub fn sample(&self) -> Value {
        Value::Object(self.roots.iter().map(|(name, shape)| (name.clone(), shape.sample())).collect())
    }

    /// Every field, depth first.
    pub fn fields(&self) -> Vec<Field> {
        let mut out = Vec::new();
        for (name, shape) in &self.roots {
            shape.fields(name, &mut out);
        }
        out
    }

    /// The schema, the sample, the fields and the functions, as one JSON
    /// object.
    pub fn to_json(&self) -> Value {
        json!({"schema": self.schema(), "sample": self.sample(), "fields": self.fields(), "functions": self.functions})
    }
}

/// Infer the data of a DOCX template, from the same Jinja source the
/// engine's `undeclared_variables` analyzes: the body, headers and footers.
pub fn infer_docx(docx: &[u8]) -> Result<Inference, String> {
    let mut core = TplCore::new(docx.to_vec());
    infer_core(&mut core)
}

/// Infer the data of the template a core holds.
pub fn infer_core(core: &mut TplCore) -> Result<Inference, String> {
    let source = core.analysis_source()?;
    let names: HashSet<String> = core.undeclared_variables(None, true)?.into_iter().collect();
    infer_with(&source, &names)
}

/// Infer the data of a Jinja source.
pub fn infer_source(source: &str) -> Result<Inference, String> {
    let env = minijinja::Environment::new();
    let names = env.template_from_str(source).map_err(|e| e.to_string())?.undeclared_variables(false);
    infer_with(source, &names)
}

fn infer_with(source: &str, undeclared: &HashSet<String>) -> Result<Inference, String> {
    let tree = parse(source, "<template>", Default::default(), Default::default()).map_err(|e| e.to_string())?;
    let mut walker = Walker::default();
    walker.scopes.push(HashMap::new());
    walker.stmt(&tree);
    let Walker { mut roots, called, .. } = walker;
    // The engine's analyzer decides which names come from the context; the
    // walk only adds what each one is.
    let is_data = |name: &str| undeclared.contains(name) && !BUILTINS.contains(&name) && !name.starts_with("__dtpl_");
    let functions: Vec<String> = called.into_iter().filter(|name| is_data(name) && !roots.iter().any(|(root, _)| root == name)).collect();
    roots.retain(|(name, _)| is_data(name));
    let mut missing: Vec<&String> = undeclared.iter().filter(|name| is_data(name) && !functions.contains(name) && !roots.iter().any(|(root, _)| root == *name)).collect();
    missing.sort();
    roots.extend(missing.into_iter().map(|name| (name.clone(), Shape::default())));
    Ok(Inference { roots, functions })
}

#[derive(Clone, Debug, PartialEq)]
enum Seg {
    Prop(String),
    Item,
    Value,
}

#[derive(Clone, Debug, PartialEq)]
struct Path {
    root: String,
    segs: Vec<Seg>,
}

impl Path {
    fn child(&self, seg: Seg) -> Path {
        let mut segs = self.segs.clone();
        segs.push(seg);
        Path { root: self.root.clone(), segs }
    }
}

/// The abstract value of an expression.
#[derive(Clone, Debug)]
enum Val {
    /// A value of the context.
    Path(Path),
    /// A sequence whose items are the values at this path.
    Items(Path),
    /// Key-value pairs whose values are the values at this path.
    Pairs(Path),
    Str(String),
    Strs(Vec<String>),
    Number,
    Text,
    Bool,
    Unknown,
}

/// What one iteration binds.
enum Element {
    One(Val),
    Pair(Val, Val),
}

const BUILTINS: &[&str] = &["range", "dict", "namespace", "lipsum", "cycler", "joiner", "debug", "loop", "caller", "varargs", "kwargs", "self"];
const KEEP_FILTERS: &[&str] = &["e", "escape", "safe", "forceescape", "string", "upper", "lower", "title", "capitalize", "trim"];
const TEXT_FILTERS: &[&str] = &["upper", "lower", "title", "capitalize", "trim", "replace", "truncate", "wordwrap", "center", "indent", "striptags", "urlize", "urlencode", "split", "lines"];
const NUMBER_FILTERS: &[&str] = &["int", "float", "round", "abs", "filesizeformat"];
const TEXT_METHODS: &[&str] = &["upper", "lower", "title", "capitalize", "strip", "lstrip", "rstrip", "split", "splitlines", "replace", "startswith", "endswith", "format", "count", "find", "zfill", "center", "ljust", "rjust", "isdigit", "isalpha", "isnumeric", "isupper", "islower"];

/// How many macro calls one inference follows into the macro's body.
const MACRO_EXPANSIONS: usize = 10_000;

#[derive(Default)]
struct Walker<'a> {
    roots: Vec<(String, Shape)>,
    scopes: Vec<HashMap<String, Val>>,
    called: BTreeSet<String>,
    macros: HashMap<&'a str, &'a ast::Macro<'a>>,
    /// Macros being expanded, innermost last: a recursive call is not
    /// followed again.
    expanding: Vec<&'a str>,
    expansions: usize,
}

impl<'a> Walker<'a> {
    fn root(&mut self, name: &str) -> &mut Shape {
        let index = match self.roots.iter().position(|(root, _)| root == name) {
            Some(index) => index,
            None => {
                self.roots.push((name.to_owned(), Shape::default()));
                self.roots.len() - 1
            }
        };
        &mut self.roots[index].1
    }

    fn node(&mut self, path: &Path) -> &mut Shape {
        let mut shape = self.root(&path.root);
        for seg in &path.segs {
            shape = match seg {
                Seg::Prop(name) => {
                    shape.uses |= OBJECT;
                    shape.property(name)
                }
                Seg::Item => {
                    shape.uses |= LIST;
                    shape.items.get_or_insert_with(Default::default)
                }
                Seg::Value => {
                    shape.uses |= MAP;
                    shape.values.get_or_insert_with(Default::default)
                }
            };
        }
        shape
    }

    fn mark(&mut self, val: &Val, flags: u16) {
        if let Val::Path(path) | Val::Items(path) = val {
            self.node(path).uses |= flags;
        }
    }

    fn option(&mut self, val: &Val, option: &str) {
        if let Val::Path(path) = val {
            let node = self.node(path);
            node.uses |= TEXT;
            node.options.insert(option.to_owned());
        }
    }

    fn truthy(&mut self, val: &Val) {
        self.mark(val, TRUTHY | CONDITION);
    }

    fn lookup(&mut self, name: &str) -> Val {
        for scope in self.scopes.iter().rev() {
            if let Some(val) = scope.get(name) {
                return val.clone();
            }
        }
        if BUILTINS.contains(&name) || name.starts_with("__dtpl_") {
            return Val::Unknown;
        }
        self.root(name);
        Val::Path(Path { root: name.to_owned(), segs: Vec::new() })
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|scope| scope.contains_key(name))
    }

    fn bind(&mut self, name: &str, val: Val) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_owned(), val);
        }
    }

    fn scoped(&mut self, bindings: Vec<(String, Val)>, f: impl FnOnce(&mut Self)) {
        self.scopes.push(bindings.into_iter().collect());
        f(self);
        self.scopes.pop();
    }

    fn stmts(&mut self, body: &'a [Stmt<'a>]) {
        for stmt in body {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &'a Stmt<'a>) {
        match stmt {
            Stmt::Template(t) => self.stmts(&t.children),
            Stmt::EmitExpr(e) => {
                let val = self.expr(&e.expr);
                self.mark(&val, PRINTED);
            }
            Stmt::ForLoop(f) => {
                let iter = self.expr(&f.iter);
                let element = self.iterate(&iter);
                let mut bindings = vec![("loop".to_owned(), Val::Unknown)];
                self.targets(&f.target, element, &mut bindings);
                self.scoped(bindings, |w| {
                    if let Some(filter) = &f.filter_expr {
                        let val = w.expr(filter);
                        w.truthy(&val);
                    }
                    w.stmts(&f.body);
                });
                self.stmts(&f.else_body);
            }
            Stmt::IfCond(c) => {
                let val = self.expr(&c.expr);
                self.truthy(&val);
                self.stmts(&c.true_body);
                self.stmts(&c.false_body);
            }
            Stmt::WithBlock(w) => {
                let mut bindings = Vec::new();
                for (target, value) in &w.assignments {
                    let val = self.expr(value);
                    self.targets(target, Element::One(val), &mut bindings);
                }
                self.scoped(bindings, |w2| w2.stmts(&w.body));
            }
            Stmt::Set(s) => {
                let val = self.expr(&s.expr);
                let mut bindings = Vec::new();
                self.targets(&s.target, Element::One(val), &mut bindings);
                for (name, val) in bindings {
                    self.bind(&name, val);
                }
            }
            Stmt::SetBlock(s) => {
                self.scoped(Vec::new(), |w| w.stmts(&s.body));
                if let Some(filter) = &s.filter {
                    self.expr(filter);
                }
                let mut bindings = Vec::new();
                self.targets(&s.target, Element::One(Val::Text), &mut bindings);
                for (name, val) in bindings {
                    self.bind(&name, val);
                }
            }
            Stmt::AutoEscape(a) => {
                self.expr(&a.enabled);
                self.stmts(&a.body);
            }
            Stmt::FilterBlock(f) => {
                self.expr(&f.filter);
                self.stmts(&f.body);
            }
            Stmt::Macro(m) => {
                self.bind(m.name, Val::Unknown);
                self.macros.insert(m.name, m);
                self.macro_body(m);
            }
            Stmt::CallBlock(c) => {
                self.call(&c.call);
                self.macro_body(&c.macro_decl);
            }
            Stmt::Do(d) => {
                self.call(&d.call);
            }
            _ => {}
        }
    }

    fn macro_body(&mut self, m: &'a ast::Macro<'a>) {
        for default in &m.defaults {
            self.expr(default);
        }
        let mut bindings: Vec<(String, Val)> = ["varargs", "kwargs", "caller"].iter().map(|name| (name.to_string(), Val::Unknown)).collect();
        for arg in &m.args {
            if let Expr::Var(v) = arg {
                bindings.push((v.id.to_owned(), Val::Unknown));
            }
        }
        self.scoped(bindings, |w| w.stmts(&m.body));
    }

    /// Walk a macro's body with its arguments bound to what a call passes, so
    /// a value handed to a macro takes the shape the macro reads it with.
    fn expand(&mut self, m: &'a ast::Macro<'a>, call_args: &'a [CallArg<'a>], vals: Vec<Val>) {
        if self.expanding.contains(&m.name) || self.expansions >= MACRO_EXPANSIONS {
            return;
        }
        self.expansions += 1;
        let names: Vec<&str> = m.args.iter().filter_map(|arg| if let Expr::Var(v) = arg { Some(v.id) } else { None }).collect();
        let mut bound: HashMap<String, Val> = names.iter().map(|name| (name.to_string(), Val::Unknown)).collect();
        let mut position = 0;
        for (arg, val) in call_args.iter().zip(vals) {
            match arg {
                CallArg::Pos(_) => {
                    if let Some(name) = names.get(position) {
                        bound.insert(name.to_string(), val);
                    }
                    position += 1;
                }
                CallArg::Kwarg(name, _) if names.contains(name) => {
                    bound.insert(name.to_string(), val);
                }
                _ => {}
            }
        }
        for name in ["varargs", "kwargs", "caller"] {
            bound.insert(name.to_owned(), Val::Unknown);
        }
        self.expanding.push(m.name);
        self.scoped(bound.into_iter().collect(), |w| w.stmts(&m.body));
        self.expanding.pop();
    }

    /// Bind a loop, `set` or `with` target to what it receives.
    fn targets(&mut self, target: &'a Expr<'a>, element: Element, out: &mut Vec<(String, Val)>) {
        match target {
            Expr::Var(v) => out.push((v.id.to_owned(), match element {
                Element::One(val) => val,
                Element::Pair(..) => Val::Unknown,
            })),
            Expr::List(list) => match element {
                Element::Pair(key, value) if list.items.len() == 2 => {
                    self.targets(&list.items[0], Element::One(key), out);
                    self.targets(&list.items[1], Element::One(value), out);
                }
                Element::One(Val::Path(path)) => {
                    // Unpacking a list item: each name is an item of it.
                    for item in &list.items {
                        self.targets(item, Element::One(Val::Path(path.child(Seg::Item))), out);
                    }
                }
                _ => {
                    for item in &list.items {
                        self.targets(item, Element::One(Val::Unknown), out);
                    }
                }
            },
            // `ns.total = ...` writes a namespace, not the context.
            _ => {}
        }
    }

    fn iterate(&mut self, val: &Val) -> Element {
        match val {
            Val::Path(path) => {
                let item = path.child(Seg::Item);
                self.node(&item);
                Element::One(Val::Path(item))
            }
            Val::Items(path) => Element::One(Val::Path(path.clone())),
            Val::Pairs(path) => Element::Pair(Val::Text, Val::Path(path.clone())),
            Val::Strs(_) | Val::Str(_) => Element::One(Val::Text),
            _ => Element::One(Val::Unknown),
        }
    }

    fn expr(&mut self, expr: &'a Expr<'a>) -> Val {
        match expr {
            Expr::Var(v) => self.lookup(v.id),
            Expr::Const(c) => match c.value.kind() {
                ValueKind::String => Val::Str(c.value.as_str().unwrap_or_default().to_owned()),
                ValueKind::Number => Val::Number,
                ValueKind::Bool => Val::Bool,
                _ => Val::Unknown,
            },
            Expr::Slice(s) => {
                let base = self.expr(&s.expr);
                for bound in [&s.start, &s.stop, &s.step].into_iter().flatten() {
                    let val = self.expr(bound);
                    self.mark(&val, NUMBER | TRANSFORMED);
                }
                self.mark(&base, TRANSFORMED);
                base
            }
            Expr::UnaryOp(u) => {
                let val = self.expr(&u.expr);
                match u.op {
                    ast::UnaryOpKind::Not => {
                        self.truthy(&val);
                        Val::Bool
                    }
                    _ => {
                        self.mark(&val, NUMBER | TRANSFORMED);
                        Val::Number
                    }
                }
            }
            Expr::BinOp(b) => self.binop(b),
            Expr::Concat(c) => {
                for value in &c.values {
                    let val = self.expr(value);
                    self.mark(&val, PRINTED);
                }
                Val::Text
            }
            Expr::Compare(c) => {
                let mut left = self.expr(&c.expr);
                for op in &c.ops {
                    let right = self.expr(&op.expr);
                    self.compare(&left, &right, op.op);
                    left = right;
                }
                Val::Bool
            }
            Expr::IfExpr(i) => {
                let test = self.expr(&i.test_expr);
                self.truthy(&test);
                let yes = self.expr(&i.true_expr);
                let no = i.false_expr.as_ref().map(|e| self.expr(e));
                match (yes, no) {
                    (yes @ Val::Path(_), _) => yes,
                    (_, Some(no @ Val::Path(_))) => no,
                    (yes, _) => yes,
                }
            }
            Expr::Filter(f) => self.filter(f),
            Expr::Test(t) => self.test(t),
            Expr::GetAttr(g) => {
                let base = self.expr(&g.expr);
                self.attr(&base, g.name)
            }
            Expr::GetItem(g) => {
                let base = self.expr(&g.expr);
                if let Expr::Const(c) = &g.subscript_expr {
                    if let Some(name) = c.value.as_str() {
                        return self.attr(&base, name);
                    }
                    if c.value.kind() == ValueKind::Number {
                        return self.child(&base, Seg::Item);
                    }
                }
                let key = self.expr(&g.subscript_expr);
                let seg = if matches!(key, Val::Number) { Seg::Item } else { Seg::Value };
                self.mark(&key, TRANSFORMED);
                self.child(&base, seg)
            }
            Expr::Call(c) => self.call(c),
            Expr::List(l) => {
                let vals: Vec<Val> = l.items.iter().map(|item| self.expr(item)).collect();
                let strs: Vec<String> = vals.iter().filter_map(|v| if let Val::Str(s) = v { Some(s.clone()) } else { None }).collect();
                if !vals.is_empty() && strs.len() == vals.len() { Val::Strs(strs) } else { Val::Unknown }
            }
            Expr::Map(m) => {
                for (key, value) in m.keys.iter().zip(&m.values) {
                    self.expr(key);
                    self.expr(value);
                }
                Val::Unknown
            }
        }
    }

    fn child(&mut self, base: &Val, seg: Seg) -> Val {
        match base {
            Val::Path(path) => {
                let child = path.child(seg);
                self.node(&child);
                Val::Path(child)
            }
            _ => Val::Unknown,
        }
    }

    fn attr(&mut self, base: &Val, name: &str) -> Val {
        self.child(base, Seg::Prop(name.to_owned()))
    }

    fn binop(&mut self, b: &'a ast::BinOp<'a>) -> Val {
        use ast::BinOpKind::*;
        let left = self.expr(&b.left);
        let right = self.expr(&b.right);
        match b.op {
            ScAnd => {
                self.truthy(&left);
                self.truthy(&right);
                right
            }
            ScOr => {
                // `x or 'fallback'`: x is printed when present.
                self.mark(&left, OPTIONAL);
                self.truthy(&right);
                left
            }
            Eq | Ne | Lt | Lte | Gt | Gte => {
                let op = match b.op {
                    Eq => CompareOpKind::Eq,
                    Ne => CompareOpKind::Ne,
                    Lt => CompareOpKind::Lt,
                    Lte => CompareOpKind::Lte,
                    Gt => CompareOpKind::Gt,
                    _ => CompareOpKind::Gte,
                };
                self.compare(&left, &right, op);
                Val::Bool
            }
            In => {
                self.member(&left, &right);
                Val::Bool
            }
            Add if is_text(&left) || is_text(&right) => {
                self.mark(&left, TEXT | TRANSFORMED);
                self.mark(&right, TEXT | TRANSFORMED);
                Val::Text
            }
            Mul if is_text(&left) || is_text(&right) => {
                let count = if is_text(&left) { &right } else { &left };
                self.mark(count, NUMBER | TRANSFORMED);
                Val::Text
            }
            Rem if is_text(&left) => {
                self.mark(&right, PRINTED);
                Val::Text
            }
            _ => {
                self.mark(&left, NUMBER | TRANSFORMED);
                self.mark(&right, NUMBER | TRANSFORMED);
                Val::Number
            }
        }
    }

    fn compare(&mut self, left: &Val, right: &Val, op: CompareOpKind) {
        self.mark(left, CONDITION);
        self.mark(right, CONDITION);
        match op {
            CompareOpKind::In => return self.member(left, right),
            CompareOpKind::NotIn => return self.member(left, right),
            _ => {}
        }
        for (a, b) in [(left, right), (right, left)] {
            match b {
                Val::Str(s) => {
                    if matches!(op, CompareOpKind::Eq | CompareOpKind::Ne) {
                        self.option(a, s);
                    } else {
                        self.mark(a, TEXT);
                    }
                }
                Val::Number => self.mark(a, NUMBER),
                Val::Bool => self.mark(a, BOOL),
                _ => {}
            }
        }
    }

    fn member(&mut self, needle: &Val, haystack: &Val) {
        self.mark(needle, CONDITION);
        self.mark(haystack, CONDITION);
        match haystack {
            Val::Strs(options) => {
                for option in options {
                    self.option(needle, option);
                }
            }
            Val::Str(_) => self.mark(needle, TEXT),
            // `'Yes' in answer`: the literal is a value the answer is
            // expected to hold (or contain).
            Val::Path(_) => {
                if let Val::Str(option) = needle {
                    self.option(haystack, option);
                }
            }
            _ => {}
        }
    }

    fn args(&mut self, args: &'a [CallArg<'a>]) -> Vec<Val> {
        args.iter().map(|arg| match arg {
            CallArg::Pos(e) | CallArg::Kwarg(_, e) | CallArg::PosSplat(e) | CallArg::KwargSplat(e) => self.expr(e),
        }).collect()
    }

    fn filter(&mut self, f: &'a ast::Filter<'a>) -> Val {
        let base = match &f.expr {
            Some(e) => self.expr(e),
            None => Val::Unknown,
        };
        let attribute = str_arg(&f.args, None, "attribute");
        let first = str_arg(&f.args, Some(0), "");
        let name = f.name;
        match name {
            "default" | "d" => {
                self.mark(&base, OPTIONAL);
                let args = self.args(&f.args);
                if let Some(Val::Path(_)) = args.first() {
                    self.mark(&args[0], PRINTED);
                }
                base
            }
            "pyformat" | "format" => {
                for arg in self.args(&f.args) {
                    self.mark(&arg, PRINTED);
                }
                Val::Text
            }
            "length" | "count" => {
                self.mark(&base, SIZED | TRANSFORMED);
                Val::Number
            }
            "join" => {
                self.args(&f.args);
                let items = self.items_of(&base, attribute);
                self.mark(&items, PRINTED);
                Val::Text
            }
            "sum" => {
                self.args(&f.args);
                let items = self.items_of(&base, attribute);
                self.mark(&items, NUMBER | TRANSFORMED);
                Val::Number
            }
            "map" => {
                self.args(&f.args);
                let items = self.items_of(&base, attribute);
                if let Some(filter) = first.filter(|_| attribute.is_none()) {
                    if TEXT_FILTERS.contains(&filter) {
                        self.mark(&items, TEXT);
                    } else if NUMBER_FILTERS.contains(&filter) {
                        self.mark(&items, NUMBER | TRANSFORMED);
                    }
                }
                match items {
                    Val::Path(path) => Val::Items(path),
                    other => other,
                }
            }
            "first" | "last" | "random" | "min" | "max" => {
                self.args(&f.args);
                let item = self.child(&base, Seg::Item);
                if let Some(attribute) = attribute {
                    let value = self.attr(&item, attribute);
                    self.mark(&value, TRANSFORMED);
                }
                item
            }
            "sort" | "unique" | "list" | "reverse" | "batch" | "slice" | "select" | "reject" => {
                self.args(&f.args);
                let item = self.child(&base, Seg::Item);
                if let Some(attribute) = attribute {
                    let value = self.attr(&item, attribute);
                    self.mark(&value, TRANSFORMED);
                }
                base
            }
            "selectattr" | "rejectattr" | "groupby" => {
                let args = self.args(&f.args);
                let item = self.child(&base, Seg::Item);
                if let Some(attribute) = first.or(attribute) {
                    let value = self.attr(&item, attribute);
                    match (str_arg(&f.args, Some(1), ""), args.get(2)) {
                        (Some("eq" | "equalto" | "==" | "ne" | "!="), Some(arg)) => self.compare(&value, arg, CompareOpKind::Eq),
                        // `selectattr('done')` tests the attribute for truth.
                        (None, _) if name != "groupby" => self.truthy(&value),
                        _ => self.mark(&value, CONDITION),
                    }
                }
                if name == "groupby" { Val::Unknown } else { base }
            }
            "dictsort" | "items" => {
                self.args(&f.args);
                self.mark(&base, MAP);
                match &base {
                    Val::Path(path) => {
                        let values = path.child(Seg::Value);
                        self.node(&values);
                        Val::Pairs(values)
                    }
                    _ => Val::Unknown,
                }
            }
            "attr" => {
                self.args(&f.args);
                match first {
                    Some(attribute) => self.attr(&base, attribute),
                    None => Val::Unknown,
                }
            }
            "bool" => {
                self.truthy(&base);
                Val::Bool
            }
            _ => {
                self.args(&f.args);
                if KEEP_FILTERS.contains(&name) {
                    if TEXT_FILTERS.contains(&name) {
                        self.mark(&base, TEXT);
                    }
                    base
                } else if TEXT_FILTERS.contains(&name) {
                    self.mark(&base, TEXT | TRANSFORMED);
                    Val::Text
                } else if NUMBER_FILTERS.contains(&name) {
                    self.mark(&base, NUMBER | TRANSFORMED);
                    if name == "filesizeformat" { Val::Text } else { Val::Number }
                } else {
                    // A filter this inference does not know, often one the
                    // application registers: the value goes through it.
                    self.mark(&base, TRANSFORMED);
                    Val::Unknown
                }
            }
        }
    }

    /// The items of a sequence, or one attribute of each item.
    fn items_of(&mut self, base: &Val, attribute: Option<&str>) -> Val {
        let item = match base {
            Val::Items(path) => Val::Path(path.clone()),
            _ => self.child(base, Seg::Item),
        };
        match attribute {
            Some(attribute) => self.attr(&item, attribute),
            None => item,
        }
    }

    fn test(&mut self, t: &'a ast::Test<'a>) -> Val {
        let base = self.expr(&t.expr);
        let args = self.args(&t.args);
        let flags = match t.name {
            "defined" | "undefined" | "none" => OPTIONAL,
            "odd" | "even" | "divisibleby" => NUMBER,
            "startingwith" | "endingwith" => TEXT,
            // `x is string`, `x is mapping`: guards for data that can take
            // several types, often negated; they say nothing about which.
            "eq_true" | "eq_false" | "true" | "false" => BOOL,
            "eq" | "equalto" | "==" | "ne" | "!=" | "sameas" => {
                if let Some(arg) = args.first() {
                    self.compare(&base, arg, CompareOpKind::Eq);
                }
                0
            }
            "in" => {
                if let Some(arg) = args.first() {
                    self.member(&base, arg);
                }
                0
            }
            "gt" | "lt" | "ge" | "le" | ">" | "<" | ">=" | "<=" => {
                if let Some(arg) = args.first() {
                    self.compare(&base, arg, CompareOpKind::Gt);
                }
                0
            }
            _ => 0,
        };
        self.mark(&base, flags | CONDITION);
        Val::Bool
    }

    fn call(&mut self, c: &'a ast::Call<'a>) -> Val {
        match &c.expr {
            Expr::Var(v) => {
                let args = self.args(&c.args);
                if let Some(m) = self.macros.get(v.id).copied().filter(|_| self.is_local(v.id)) {
                    self.expand(m, &c.args, args);
                    return Val::Unknown;
                }
                if v.id == "range" {
                    for arg in &args {
                        self.mark(arg, NUMBER | TRANSFORMED);
                    }
                    return Val::Unknown;
                }
                if !self.is_local(v.id) && !BUILTINS.contains(&v.id) && !v.id.starts_with("__dtpl_") {
                    self.called.insert(v.id.to_owned());
                }
                Val::Unknown
            }
            Expr::GetAttr(g) => {
                let base = self.expr(&g.expr);
                let args = self.args(&c.args);
                let method = g.name;
                match method {
                    "items" | "values" => {
                        self.mark(&base, MAP);
                        match &base {
                            Val::Path(path) => {
                                let values = path.child(Seg::Value);
                                self.node(&values);
                                if method == "items" { Val::Pairs(values) } else { Val::Items(values) }
                            }
                            _ => Val::Unknown,
                        }
                    }
                    "keys" => {
                        self.mark(&base, MAP);
                        Val::Unknown
                    }
                    "get" => match str_arg(&c.args, Some(0), "") {
                        Some(key) => {
                            let value = self.attr(&base, key);
                            self.mark(&value, OPTIONAL);
                            if let Some(fallback) = args.get(1) {
                                self.mark(fallback, PRINTED);
                            }
                            value
                        }
                        None => self.child(&base, Seg::Value),
                    },
                    "join" if matches!(base, Val::Str(_)) => {
                        if let Some(items) = args.first() {
                            let items = self.items_of(items, None);
                            self.mark(&items, PRINTED);
                        }
                        Val::Text
                    }
                    "format" if matches!(base, Val::Str(_)) => {
                        for arg in &args {
                            self.mark(arg, PRINTED);
                        }
                        Val::Text
                    }
                    "append" | "extend" | "insert" | "pop" | "remove" | "clear" => {
                        self.mark(&base, LIST);
                        Val::Unknown
                    }
                    "strip" | "lstrip" | "rstrip" | "upper" | "lower" | "title" | "capitalize" if args.is_empty() => {
                        self.mark(&base, TEXT);
                        base
                    }
                    _ if TEXT_METHODS.contains(&method) => {
                        self.mark(&base, TEXT | TRANSFORMED);
                        if method.starts_with("is") || method.ends_with("with") { Val::Bool } else { Val::Text }
                    }
                    // A method of an application object: not plain data.
                    _ => Val::Unknown,
                }
            }
            other => {
                self.expr(other);
                self.args(&c.args);
                Val::Unknown
            }
        }
    }
}

fn is_text(val: &Val) -> bool {
    matches!(val, Val::Str(_) | Val::Text)
}

/// A string literal passed at a position or under a keyword.
fn str_arg<'a>(args: &'a [CallArg<'a>], position: Option<usize>, keyword: &str) -> Option<&'a str> {
    let expr = match position {
        Some(index) => args.iter().filter(|arg| matches!(arg, CallArg::Pos(_))).nth(index).map(|arg| match arg {
            CallArg::Pos(e) => e,
            _ => unreachable!(),
        }),
        None => args.iter().find_map(|arg| match arg {
            CallArg::Kwarg(name, e) if *name == keyword => Some(e),
            _ => None,
        }),
    }?;
    match expr {
        Expr::Const(c) => c.value.as_str(),
        _ => None,
    }
}
