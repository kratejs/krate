//! Content collections: `krate/content`.
//!
//! A collection is a directory of `.md`/`.mdx` entries with a frontmatter
//! schema (`content` in krate.config.ts; the docs plugin contributes its
//! own). Entries are rendered once per build, in parallel, and validated
//! against their schema; an invalid entry fails the build.
//!
//! Pages read collections through `getCollection(name)`, a host module the
//! build evaluator calls: each entry is `{ slug, path, body, html, data }`
//! with `body`, `html`, `data` and every data field read through getters
//! that record what the page read ([`Reads`]). A page's cached output stays
//! valid while what it read is unchanged ([`Content::digest`]), so editing
//! one entry's body rebuilds the pages that show that body, not every page
//! that lists the collection.
//!
//! In the browser `krate/content` is a module with the entries and the
//! fields client code names (see [`ContentProvider::client_module`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use krate_config::gotype::Any;
use krate_diag::Diagnostic;
use krate_eval::{Abort, Evaluator, HostCall, HostFunction, Value as JsValue};
use krate_markdown::{Heading, Map, Value};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::markdown::MarkdownEnv;

/// The specifiers of the content module.
pub const SPECIFIERS: &[&str] = &["krate/content", "@krate/content"];

/// A frontmatter field type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    String,
    Number,
    Boolean,
    Strings,
    Numbers,
    /// An ISO 8601 date or date-time string.
    Date,
    Any,
}

impl FieldType {
    fn parse(s: &str) -> Self {
        match s.trim() {
            "string" => FieldType::String,
            "number" => FieldType::Number,
            "boolean" | "bool" => FieldType::Boolean,
            "string[]" => FieldType::Strings,
            "number[]" => FieldType::Numbers,
            "date" => FieldType::Date,
            _ => FieldType::Any,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FieldType::String => "string",
            FieldType::Number => "number",
            FieldType::Boolean => "boolean",
            FieldType::Strings => "string[]",
            FieldType::Numbers => "number[]",
            FieldType::Date => "date",
            FieldType::Any => "any",
        }
    }

    fn ts(self) -> &'static str {
        match self {
            FieldType::String | FieldType::Date => "string",
            FieldType::Number => "number",
            FieldType::Boolean => "boolean",
            FieldType::Strings => "string[]",
            FieldType::Numbers => "number[]",
            FieldType::Any => "unknown",
        }
    }

    fn accepts(self, v: &Value) -> bool {
        match self {
            FieldType::Any => true,
            FieldType::String => matches!(v, Value::Str(_)),
            FieldType::Date => matches!(v, Value::Str(s) if is_iso_date(s)),
            FieldType::Number => matches!(v, Value::Int(_) | Value::Float(_)),
            FieldType::Boolean => matches!(v, Value::Bool(_)),
            FieldType::Strings => {
                matches!(v, Value::List(l) if l.iter().all(|i| matches!(i, Value::Str(_))))
            }
            FieldType::Numbers => matches!(v, Value::List(l)
                if l.iter().all(|i| matches!(i, Value::Int(_) | Value::Float(_)))),
        }
    }
}

/// One schema field.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub ty: FieldType,
    pub required: bool,
    /// Allowed values of a string field.
    pub values: Vec<String>,
    /// The value an entry without the field gets.
    pub default: Option<Value>,
}

/// A collection's declaration.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CollectionConfig {
    /// Relative to the project root.
    pub dir: String,
    /// Empty: no validation.
    pub schema: BTreeMap<String, Field>,
}

/// The collections of a project: `content` from the config, plus those
/// plugins contribute (the docs plugin's "docs"); configured ones win.
pub fn collections(cfg: &krate_config::Config) -> BTreeMap<String, CollectionConfig> {
    let mut out = BTreeMap::new();
    if let Some(map) = &cfg.content.0 {
        for (name, v) in map {
            let Some(obj) = v.as_object() else { continue };
            let dir = obj
                .get("dir")
                .and_then(Any::as_str)
                .filter(|d| !d.is_empty())
                .map_or_else(|| format!("src/content/{name}"), str::to_owned);
            let schema = obj.get("schema").map(parse_schema).unwrap_or_default();
            out.insert(name.clone(), CollectionConfig { dir, schema });
        }
    }
    if let Some(docs) = crate::docs::DocsOptions::from_config(cfg) {
        out.entry("docs".into())
            .or_insert_with(|| CollectionConfig {
                dir: docs.content_dir.clone(),
                schema: crate::docs::schema(),
            });
    }
    out
}

fn any_to_value(a: &Any) -> Value {
    match a {
        Any::Null => Value::Null,
        Any::Bool(b) => Value::Bool(*b),
        Any::Number(n) if n.fract() == 0.0 && n.abs() < 9e15 => Value::Int(*n as i64),
        Any::Number(n) => Value::Float(*n),
        Any::String(s) => Value::Str(s.clone()),
        Any::Array(items) => Value::List(items.iter().map(any_to_value).collect()),
        Any::Object(m) => Value::Map(
            m.iter()
                .map(|(k, v)| (k.clone(), any_to_value(v)))
                .collect(),
        ),
    }
}

/// `{ title: "string", order: { type: "number", required: true } }`.
fn parse_schema(raw: &Any) -> BTreeMap<String, Field> {
    let Some(obj) = raw.as_object() else {
        return BTreeMap::new();
    };
    obj.iter()
        .map(|(name, v)| {
            let field = match v {
                Any::String(t) => Field {
                    ty: FieldType::parse(t),
                    required: false,
                    values: Vec::new(),
                    default: None,
                },
                Any::Object(o) => Field {
                    ty: o
                        .get("type")
                        .and_then(Any::as_str)
                        .map_or(FieldType::Any, FieldType::parse),
                    required: matches!(o.get("required"), Some(Any::Bool(true)))
                        || matches!(o.get("optional"), Some(Any::Bool(false))),
                    values: o
                        .get("enum")
                        .and_then(Any::as_array)
                        .map(|l| {
                            l.iter()
                                .filter_map(|i| i.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default(),
                    default: o.get("default").map(any_to_value),
                },
                _ => Field {
                    ty: FieldType::Any,
                    required: false,
                    values: Vec::new(),
                    default: None,
                },
            };
            (name.clone(), field)
        })
        .collect()
}

/// `2024-01-31`, or a date-time with a real calendar date.
fn is_iso_date(s: &str) -> bool {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 10
        || !b[..4].iter().all(u8::is_ascii_digit)
        || b[4] != b'-'
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || b[7] != b'-'
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let (y, m, d): (i64, u32, u32) = (
        s[..4].parse().unwrap_or(0),
        s[5..7].parse().unwrap_or(0),
        s[8..10].parse().unwrap_or(0),
    );
    let days_in = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        _ => return false,
    };
    if d == 0 || d > days_in {
        return false;
    }
    let rest = &s[10..];
    if rest.is_empty() {
        return true;
    }
    // [T ]HH:MM[:SS[.fff]][Z|+HH[:]MM]
    let rb = rest.as_bytes();
    if !(rb[0] == b'T' || rb[0] == b' ') || rb.len() < 6 {
        return false;
    }
    let t = &rest[1..];
    let tb = t.as_bytes();
    if !(tb.len() >= 5
        && tb[..2].iter().all(u8::is_ascii_digit)
        && tb[2] == b':'
        && tb[3..5].iter().all(u8::is_ascii_digit))
    {
        return false;
    }
    let mut i = 5;
    if tb.get(i) == Some(&b':') {
        if !(tb.len() >= i + 3 && tb[i + 1..i + 3].iter().all(u8::is_ascii_digit)) {
            return false;
        }
        i += 3;
        if tb.get(i) == Some(&b'.') {
            let n = tb[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if n == 0 {
                return false;
            }
            i += 1 + n;
        }
    }
    let zone = &t[i..];
    if zone.is_empty() || zone == "Z" {
        return true;
    }
    let zb = zone.as_bytes();
    (zb[0] == b'+' || zb[0] == b'-')
        && match zb.len() {
            5 => zb[1..].iter().all(u8::is_ascii_digit),
            6 => {
                zb[1..3].iter().all(u8::is_ascii_digit)
                    && zb[3] == b':'
                    && zb[4..].iter().all(u8::is_ascii_digit)
            }
            _ => false,
        }
}

/// The schema errors of an entry's data, in field-name order.
pub fn validate(schema: &BTreeMap<String, Field>, data: &Map) -> Vec<String> {
    let mut errs = Vec::new();
    for (name, field) in schema {
        let v = data.get(name).filter(|v| !matches!(v, Value::Null));
        let Some(v) = v else {
            if field.required {
                errs.push(format!("missing required field {}", json(name)));
            }
            continue;
        };
        if !field.ty.accepts(v) {
            if let (Value::Str(s), FieldType::Date) = (v, field.ty) {
                errs.push(format!(
                    "field {} must be an ISO date such as 2024-01-31 or 2024-01-31T09:30:00Z (got {})",
                    json(name),
                    json(s)
                ));
            } else {
                errs.push(format!(
                    "field {} must be {} (got {})",
                    json(name),
                    field.ty.name(),
                    js_type(v)
                ));
            }
            continue;
        }
        if !field.values.is_empty()
            && let Value::Str(s) = v
            && !field.values.contains(s)
        {
            errs.push(format!(
                "field {} must be one of {} (got {})",
                json(name),
                field.values.join(", "),
                json(s)
            ));
        }
    }
    errs
}

fn json(s: &str) -> String {
    krate_markdown::frontmatter::json_string(s)
}

fn js_type(v: &Value) -> &'static str {
    match v {
        Value::Str(_) => "string",
        Value::Int(_) | Value::Float(_) => "number",
        Value::Bool(_) => "boolean",
        Value::List(_) => "array",
        Value::Map(_) => "map[string]interface {}",
        Value::Null => "<nil>",
    }
}

/// A collection entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The path below the collection directory, without extension
    /// (`guides/advanced`).
    pub slug: String,
    /// The source, relative to the project root.
    pub path: String,
    pub data: Map,
    /// The Markdown after the frontmatter, as written.
    pub body: String,
    pub html: String,
    pub headings: Vec<Heading>,
    /// Local files the entry's HTML depends on (images).
    pub inputs: Vec<PathBuf>,
    /// The compiled document (segments for pages that render it).
    pub doc: Arc<krate_markdown::Document>,
}

/// A loaded collection, entries ordered by slug.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Collection {
    pub config: CollectionConfig,
    pub entries: Vec<Arc<Entry>>,
}

/// The content of a build (`Send + Sync`).
#[derive(Debug, Default)]
pub struct Content {
    pub collections: BTreeMap<String, Collection>,
    /// Rendered entries by directory (shared by collections of one
    /// directory), before schema defaults.
    by_dir: BTreeMap<PathBuf, Vec<Arc<Entry>>>,
}

impl Content {
    /// Loads and validates every collection. Entries of a directory two
    /// collections share are rendered once.
    pub fn load(
        root: &Path,
        configs: &BTreeMap<String, CollectionConfig>,
        env: &MarkdownEnv,
    ) -> (Content, Vec<Diagnostic>) {
        let mut diagnostics = Vec::new();
        let mut rendered: BTreeMap<PathBuf, Vec<Arc<Entry>>> = BTreeMap::new();
        for cfg in configs.values() {
            let dir = root.join(&cfg.dir);
            if rendered.contains_key(&dir) {
                continue;
            }
            let (entries, d) = load_dir(root, &dir, env);
            diagnostics.extend(d);
            rendered.insert(dir, entries);
        }
        let mut collections = BTreeMap::new();
        for (name, cfg) in configs {
            let dir = root.join(&cfg.dir);
            let mut entries = Vec::new();
            for e in rendered.get(&dir).into_iter().flatten() {
                let mut data = e.data.clone();
                for (k, f) in &cfg.schema {
                    if let Some(d) = &f.default
                        && !data.contains_key(k)
                    {
                        data.insert(k.clone(), d.clone());
                    }
                }
                for err in validate(&cfg.schema, &data) {
                    diagnostics.push(
                        Diagnostic::error(format!("{name}: {}: {err}", e.path))
                            .with_span(e.path.clone(), 0, 0)
                            .with_hint(
                                "fix the frontmatter, or relax the collection schema in krate.config.ts",
                            ),
                    );
                }
                entries.push(if data == e.data {
                    e.clone()
                } else {
                    Arc::new(Entry {
                        data,
                        ..(**e).clone()
                    })
                });
            }
            collections.insert(
                name.clone(),
                Collection {
                    config: cfg.clone(),
                    entries,
                },
            );
        }
        (
            Content {
                collections,
                by_dir: rendered,
            },
            diagnostics,
        )
    }

    /// The rendered entries of a directory one of the collections reads.
    pub fn entries_in(&self, dir: &Path) -> Option<&[Arc<Entry>]> {
        self.by_dir.get(dir).map(Vec::as_slice)
    }

    /// Renders the entries of a directory no collection reads.
    pub fn load_entries(
        root: &Path,
        dir: &Path,
        env: &MarkdownEnv,
    ) -> (Vec<Arc<Entry>>, Vec<Diagnostic>) {
        load_dir(root, dir, env)
    }

    pub fn is_empty(&self) -> bool {
        self.collections.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Collection> {
        self.collections.get(name)
    }

    /// Every source file content was read from (entries and their images).
    pub fn inputs(&self) -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        for c in self.collections.values() {
            for e in &c.entries {
                out.extend(e.inputs.iter().cloned());
            }
        }
        out
    }

    /// A digest of what a compilation read: the membership of each
    /// collection it listed and each field it read. Equal digests mean
    /// the compilation would read the same values.
    pub fn digest(&self, reads: &Reads) -> String {
        let mut h = blake3::Hasher::new();
        for name in &reads.members {
            h.update(name.as_bytes());
            h.update(&[0]);
            match self.collections.get(name) {
                Some(c) => {
                    for e in &c.entries {
                        h.update(e.slug.as_bytes());
                        h.update(&[1]);
                        h.update(e.path.as_bytes());
                        h.update(&[2]);
                    }
                }
                None => {
                    h.update(b"\xffmissing");
                }
            }
        }
        for (coll, slug, field) in &reads.fields {
            h.update(coll.as_bytes());
            h.update(&[0]);
            h.update(slug.as_bytes());
            h.update(&[0]);
            h.update(field.as_bytes());
            h.update(&[0]);
            // load_dir orders entries by unique slug. Do not scan the
            // entire collection again for each tracked field.
            let entry = self.collections.get(coll).and_then(|c| {
                let index = c.entries.binary_search_by(|e| e.slug.cmp(slug)).ok()?;
                c.entries.get(index)
            });
            match entry {
                None => {
                    h.update(b"\xffmissing");
                }
                Some(e) => {
                    let v = field_text(e, field);
                    h.update(v.as_bytes());
                }
            }
            h.update(&[3]);
        }
        h.finalize().to_hex().to_string()
    }

    /// `.krate/types/content.d.ts`: the entry shapes and slug unions.
    pub fn types_dts(&self) -> String {
        let mut b = String::from(
            "// AUTO-GENERATED by Krate - do not edit.\n// Regenerate with `krate build` (or `krate types`).\n\n",
        );
        if self.collections.is_empty() {
            b.push_str("export interface ContentTypes {}\n");
            return b;
        }
        for (name, c) in &self.collections {
            let iface = exported_name(name);
            b.push_str(&format!("export interface {iface}Data {{\n"));
            write_fields(&mut b, &c.config.schema, "  ");
            b.push_str("}\n\n");
            b.push_str(&format!(
                "export interface {iface}Entry {{\n  slug: string;\n  path: string;\n  body: string;\n  html: string;\n  data: {iface}Data;\n}}\n\n"
            ));
        }
        b.push_str("export interface ContentTypes {\n");
        for name in self.collections.keys() {
            b.push_str(&format!(
                "  {}: {}Entry;\n",
                prop_key(name),
                exported_name(name)
            ));
        }
        b.push_str("}\n\n");
        for (name, c) in &self.collections {
            b.push_str(&format!("export type {}Slug =\n", exported_name(name)));
            if c.entries.is_empty() {
                b.push_str("  string;\n\n");
                continue;
            }
            for e in &c.entries {
                b.push_str(&format!("  | {}\n", ts_string(&e.slug)));
            }
            b.push_str("  ;\n\n");
        }
        b
    }

    /// `src/krate-content.d.ts`: an ambient `krate/content` module.
    pub fn module_dts(&self) -> String {
        let mut b = String::from(
            "// AUTO-GENERATED by Krate - do not edit.\n// Ambient types for the codegen'd `krate/content` module.\n\n",
        );
        let mut ifaces = String::new();
        let mut entry_names = Vec::new();
        for (name, c) in &self.collections {
            let iface = exported_name(name);
            ifaces.push_str(&format!("  export interface {iface}Data {{\n"));
            // Two spaces, as `.krate/types/content.d.ts` writes them: the
            // file is byte-compatible with what earlier releases generated.
            write_fields(&mut ifaces, &c.config.schema, "  ");
            ifaces.push_str("  }\n");
            ifaces.push_str(&format!(
                "  export interface {iface}Entry {{\n    slug: string;\n    path: string;\n    body: string;\n    html: string;\n    data: {iface}Data;\n  }}\n"
            ));
            entry_names.push(format!("{iface}Entry"));
        }
        b.push_str("declare module \"krate/content\" {\n");
        b.push_str(&ifaces);
        if self.collections.is_empty() {
            b.push_str("  export function getCollection(name: string): unknown[];\n");
        } else {
            for (i, n) in self.collections.keys().enumerate() {
                b.push_str(&format!(
                    "  export function getCollection(name: {}): {}[];\n",
                    ts_string(n),
                    entry_names[i]
                ));
            }
            b.push_str(&format!(
                "  export function getCollection(name: string): ({})[];\n",
                entry_names.join(" | ")
            ));
            for (i, n) in self.collections.keys().enumerate() {
                b.push_str(&format!(
                    "  export const {}: {}[];\n",
                    const_name(n),
                    entry_names[i]
                ));
            }
        }
        b.push_str("}\n\n");
        b.push_str("declare module \"@krate/content\" {\n  export * from \"krate/content\";\n}\n");
        b
    }
}

/// The text a field read depends on.
fn field_text(e: &Entry, field: &str) -> String {
    match field {
        "body" => e.body.clone(),
        "html" => e.html.clone(),
        "data" => e.data.keys().cloned().collect::<Vec<_>>().join("\0"),
        f => match f.strip_prefix("data.") {
            Some(k) => e
                .data
                .get(k)
                .map_or_else(|| "\u{fffd}undefined".to_owned(), Value::to_json),
            None => String::new(),
        },
    }
}

fn write_fields(b: &mut String, schema: &BTreeMap<String, Field>, indent: &str) {
    if schema.is_empty() {
        b.push_str(&format!("{indent}[key: string]: unknown;\n"));
        return;
    }
    for (name, f) in schema {
        let opt = if f.required || f.default.is_some() {
            ""
        } else {
            "?"
        };
        let ty = if f.ty == FieldType::String && !f.values.is_empty() {
            f.values
                .iter()
                .map(|v| ts_string(v))
                .collect::<Vec<_>>()
                .join(" | ")
        } else {
            f.ty.ts().to_owned()
        };
        b.push_str(&format!("{indent}{}{opt}: {ty};\n", prop_key(name)));
    }
}

fn split_ident(name: &str) -> Vec<&str> {
    name.split(['-', '_', ' ', '.'])
        .filter(|p| !p.is_empty())
        .collect()
}

fn upper_first(p: &str) -> String {
    let mut c = p.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// A collection name as a PascalCase identifier.
pub fn exported_name(name: &str) -> String {
    let s: String = split_ident(name).into_iter().map(upper_first).collect();
    if s.is_empty() { "Content".into() } else { s }
}

/// A collection name as a camelCase identifier (its named export).
pub fn const_name(name: &str) -> String {
    let parts = split_ident(name);
    let Some(first) = parts.first() else {
        return "collection".into();
    };
    let mut s = (*first).to_owned();
    for p in &parts[1..] {
        s.push_str(&upper_first(p));
    }
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{s}")
    } else {
        s
    }
}

fn is_identifier(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f == '_' || f == '$' || f.is_ascii_alphabetic())
        && c.all(|ch| ch == '_' || ch == '$' || ch.is_ascii_alphanumeric())
}

fn prop_key(name: &str) -> String {
    if is_identifier(name) {
        name.to_owned()
    } else {
        ts_string(name)
    }
}

fn ts_string(s: &str) -> String {
    let mut b = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => b.push_str("\\\\"),
            '"' => b.push_str("\\\""),
            '\n' => b.push_str("\\n"),
            '\r' => b.push_str("\\r"),
            '\t' => b.push_str("\\t"),
            c => b.push(c),
        }
    }
    b.push('"');
    b
}

/// The entries of one directory, rendered in parallel, ordered by slug.
fn load_dir(root: &Path, dir: &Path, env: &MarkdownEnv) -> (Vec<Arc<Entry>>, Vec<Diagnostic>) {
    let mut files = Vec::new();
    walk(dir, &mut files);
    files.sort();
    let mut diagnostics = Vec::new();
    let mut seen: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut candidates = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(dir)
            .unwrap_or(&f)
            .to_string_lossy()
            .replace('\\', "/");
        let slug = rel
            .strip_suffix(".mdx")
            .or_else(|| rel.strip_suffix(".md"))
            .unwrap_or(&rel)
            .to_owned();
        if let Some(prev) = seen.get(&slug) {
            diagnostics.push(
                Diagnostic::error(format!(
                    "{}: slug {} is also used by {}",
                    rel_to(root, &f),
                    json(&slug),
                    rel_to(root, prev)
                ))
                .with_hint("rename one file; entries are addressed by slug, so the second would be unreachable"),
            );
            continue;
        }
        seen.insert(slug.clone(), f.clone());
        candidates.push((slug, f));
    }
    let results: Vec<(Option<Entry>, Vec<Diagnostic>)> = candidates
        .par_iter()
        .map(|(slug, f)| {
            let src = match std::fs::read_to_string(f) {
                Ok(s) => s,
                Err(e) => {
                    return (
                        None,
                        vec![Diagnostic::error(format!(
                            "reading {}: {e}",
                            rel_to(root, f)
                        ))],
                    );
                }
            };
            let (doc, inputs) = env.compile(f, &src);
            let diags = crate::markdown::doc_diagnostics(root, f, &doc);
            let html = env.html(f, &doc);
            let mut inputs = inputs;
            inputs.insert(0, f.clone());
            (
                Some(Entry {
                    slug: slug.clone(),
                    path: rel_to(root, f),
                    data: doc.frontmatter.clone().unwrap_or_default(),
                    body: doc.body.clone(),
                    html,
                    headings: doc.headings.clone(),
                    inputs,
                    doc: Arc::new(doc),
                }),
                diags,
            )
        })
        .collect();
    let mut entries = Vec::new();
    for (e, d) in results {
        diagnostics.extend(d);
        if let Some(e) = e {
            entries.push(Arc::new(e));
        }
    }
    entries.sort_by(|a, b| a.slug.cmp(&b.slug));
    (entries, diagnostics)
}

fn rel_to(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// `.md`/`.mdx` files under `dir`, hidden files and directories skipped.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out),
            Ok(_) => {
                let ext = p
                    .extension()
                    .map(|x| x.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if ext == "md" || ext == "mdx" {
                    out.push(p);
                }
            }
            Err(_) => {}
        }
    }
}

/// What a compilation read from the collections.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reads {
    /// Collections whose entry list it read.
    pub members: BTreeSet<String>,
    /// (collection, slug, field): `body`, `html`, `data` (the key set) or
    /// `data.<key>`.
    pub fields: BTreeSet<(String, String, String)>,
}

impl Reads {
    pub fn is_empty(&self) -> bool {
        self.members.is_empty() && self.fields.is_empty()
    }

    pub fn extend(&mut self, other: &Reads) {
        self.members.extend(other.members.iter().cloned());
        self.fields.extend(other.fields.iter().cloned());
    }
}

/// `krate/content` for the build: host modules per compilation, and the
/// module the browser loads.
#[derive(Debug)]
pub struct ContentProvider {
    pub content: Arc<Content>,
    /// What each compilation read, by key (a page's HTML file, or
    /// `params:<source>`).
    reads: Arc<Mutex<BTreeMap<String, Reads>>>,
}

impl ContentProvider {
    pub fn new(content: Arc<Content>) -> Self {
        ContentProvider {
            content,
            reads: Arc::default(),
        }
    }

    /// What the compilation with this key read (empty when it read
    /// nothing).
    pub fn reads(&self, key: &str) -> Reads {
        self.reads
            .lock()
            .expect("reads")
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    /// The browser's `krate/content`: the collections client code names,
    /// with the fields it names (slug and path always).
    pub fn browser_module(&self, names: &BTreeSet<String>) -> String {
        let mut s = String::from("// Content collections the client code reads.\n");
        let mut consts = Vec::new();
        for (name, c) in &self.content.collections {
            if !names.contains(name) && !names.contains(&const_name(name)) {
                continue;
            }
            let cn = const_name(name);
            s.push_str(&format!("const {cn} = ["));
            for e in &c.entries {
                s.push_str(&format!("{{slug:{},path:{}", json(&e.slug), json(&e.path)));
                if names.contains("body") {
                    s.push_str(&format!(",body:{}", json(&e.body)));
                }
                if names.contains("html") {
                    s.push_str(&format!(",html:{}", json(&e.html)));
                }
                let data: Map = e
                    .data
                    .iter()
                    .filter(|(k, _)| names.contains(*k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                s.push_str(&format!(",data:{}}},", Value::Map(data).to_json()));
            }
            s.push_str("];\n");
            consts.push((name.clone(), cn));
        }
        s.push_str("const collections = {");
        for (name, cn) in &consts {
            s.push_str(&format!("{}:{cn},", prop_key(name)));
        }
        s.push_str("};\nexport function getCollection(name) {\n  return (collections[name] || []).slice();\n}\n");
        for (_, cn) in &consts {
            s.push_str(&format!("export {{ {cn} }};\n"));
        }
        s
    }
}

impl krate_bundler::HostProvider for ContentProvider {
    fn largest_collection(&self) -> usize {
        self.content
            .collections
            .values()
            .map(|c| c.entries.len())
            .max()
            .unwrap_or(0)
    }

    fn specifiers(&self) -> &[&'static str] {
        SPECIFIERS
    }

    fn globals(&self) -> &[(&'static str, &'static str)] {
        &[("getCollection", "krate/content")]
    }

    fn for_page(&self, key: &str) -> Box<dyn krate_ir::HostModules> {
        Box::new(ContentHost {
            content: self.content.clone(),
            reads: Rc::new(RefCell::new(Reads::default())),
            sink: self.reads.clone(),
            key: key.to_owned(),
        })
    }

    fn client_module(&self, _specifier: &str, names: &BTreeSet<String>) -> Option<String> {
        Some(self.browser_module(names))
    }

    fn eval_module(&self, _specifier: &str) -> Option<String> {
        let mut names: BTreeSet<String> = ["body", "html"].map(String::from).into();
        for (name, c) in &self.content.collections {
            names.insert(name.clone());
            for e in &c.entries {
                names.extend(e.data.keys().cloned());
            }
        }
        Some(self.browser_module(&names))
    }
}

/// `krate/content` for one compilation.
struct ContentHost {
    content: Arc<Content>,
    reads: Rc<RefCell<Reads>>,
    sink: Arc<Mutex<BTreeMap<String, Reads>>>,
    key: String,
}

impl Drop for ContentHost {
    fn drop(&mut self) {
        let reads = std::mem::take(&mut *self.reads.borrow_mut());
        let mut sink = self.sink.lock().expect("reads");
        sink.entry(self.key.clone()).or_default().extend(&reads);
    }
}

impl krate_ir::HostModules for ContentHost {
    fn is_host_module(&self, specifier: &str) -> bool {
        SPECIFIERS.contains(&specifier)
    }

    fn export<'a>(
        &self,
        _specifier: &str,
        name: &str,
        ev: &mut Evaluator<'a, '_>,
    ) -> Option<JsValue<'a>> {
        match name {
            "getCollection" => Some(ev.host_function(Rc::new(GetCollection {
                content: self.content.clone(),
                reads: self.reads.clone(),
            }))),
            "default" | "*" => {
                let f = ev.host_function(Rc::new(GetCollection {
                    content: self.content.clone(),
                    reads: self.reads.clone(),
                }));
                let mut entries = vec![("getCollection".to_owned(), f)];
                for c in self.content.collections.keys() {
                    let arr = collection_value(ev, &self.content, c, &self.reads);
                    entries.push((const_name(c), arr));
                }
                Some(ev.object(entries))
            }
            other => {
                let coll = self
                    .content
                    .collections
                    .keys()
                    .find(|c| const_name(c) == other)?
                    .clone();
                Some(collection_value(ev, &self.content, &coll, &self.reads))
            }
        }
    }
}

/// `getCollection(name)`.
struct GetCollection {
    content: Arc<Content>,
    reads: Rc<RefCell<Reads>>,
}

impl<'a> HostFunction<'a> for GetCollection {
    fn name(&self) -> &str {
        "getCollection"
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[JsValue<'a>],
    ) -> Result<JsValue<'a>, Abort<'a>> {
        let name = match args.first() {
            Some(JsValue::String(s)) => s.to_string(),
            Some(JsValue::Unknown) | None => {
                return Err(cx.decline("getCollection of an unknown name"));
            }
            Some(_) => return cx.array(Vec::new()),
        };
        Ok(collection_value(
            cx.evaluator(),
            &self.content,
            &name,
            &self.reads,
        ))
    }
}

/// The array of a collection's entries (empty for an unknown name).
fn collection_value<'a>(
    ev: &mut Evaluator<'a, '_>,
    content: &Arc<Content>,
    name: &str,
    reads: &Rc<RefCell<Reads>>,
) -> JsValue<'a> {
    reads.borrow_mut().members.insert(name.to_owned());
    let Some(c) = content.collections.get(name) else {
        return ev.array(Vec::new());
    };
    let coll: Arc<str> = Arc::from(name);
    let items = c
        .entries
        .iter()
        .map(|e| {
            let getter = |ev: &mut Evaluator<'a, '_>, field: EntryField| {
                ev.host_function(Rc::new(FieldGetter {
                    entry: e.clone(),
                    coll: coll.clone(),
                    field,
                    reads: reads.clone(),
                }))
            };
            let body = getter(ev, EntryField::Body);
            let html = getter(ev, EntryField::Html);
            let data = getter(ev, EntryField::Data);
            ev.object_with_getters(
                vec![
                    ("slug".into(), JsValue::str(e.slug.clone())),
                    ("path".into(), JsValue::str(e.path.clone())),
                ],
                vec![
                    ("body".into(), body),
                    ("html".into(), html),
                    ("data".into(), data),
                ],
            )
        })
        .collect();
    ev.array(items)
}

#[derive(Clone)]
enum EntryField {
    Body,
    Html,
    Data,
    Key(String),
}

/// A getter of an entry field that records the read.
struct FieldGetter {
    entry: Arc<Entry>,
    coll: Arc<str>,
    field: EntryField,
    reads: Rc<RefCell<Reads>>,
}

impl<'a> HostFunction<'a> for FieldGetter {
    // The build snapshot is immutable. Reading a field records a dependency
    // in a set, so repeated reads have the same effect as a single read.
    fn is_stable_getter(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "get"
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        _args: &[JsValue<'a>],
    ) -> Result<JsValue<'a>, Abort<'a>> {
        let record = |f: String| {
            self.reads.borrow_mut().fields.insert((
                self.coll.to_string(),
                self.entry.slug.clone(),
                f,
            ));
        };
        Ok(match &self.field {
            EntryField::Body => {
                record("body".into());
                JsValue::str(self.entry.body.clone())
            }
            EntryField::Html => {
                record("html".into());
                JsValue::str(self.entry.html.clone())
            }
            EntryField::Data => {
                record("data".into());
                let ev = cx.evaluator();
                let getters = self
                    .entry
                    .data
                    .keys()
                    .map(|k| {
                        let g = ev.host_function(Rc::new(FieldGetter {
                            entry: self.entry.clone(),
                            coll: self.coll.clone(),
                            field: EntryField::Key(k.clone()),
                            reads: self.reads.clone(),
                        }));
                        (k.clone(), g)
                    })
                    .collect();
                ev.object_with_getters(Vec::new(), getters)
            }
            EntryField::Key(k) => {
                record(format!("data.{k}"));
                match self.entry.data.get(k) {
                    Some(v) => to_js(cx.evaluator(), v),
                    None => JsValue::Undefined,
                }
            }
        })
    }
}

/// A frontmatter value as a JavaScript value.
fn to_js<'a>(ev: &mut Evaluator<'a, '_>, v: &Value) -> JsValue<'a> {
    match v {
        Value::Null => JsValue::Null,
        Value::Bool(b) => JsValue::Bool(*b),
        Value::Int(i) => JsValue::Number(*i as f64),
        Value::Float(f) => JsValue::Number(*f),
        Value::Str(s) => JsValue::str(s.clone()),
        Value::List(items) => {
            let items = items.iter().map(|i| to_js(ev, i)).collect();
            ev.array(items)
        }
        Value::Map(m) => {
            let entries = m.iter().map(|(k, v)| (k.clone(), to_js(ev, v))).collect();
            ev.object(entries)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates() {
        for ok in [
            "2024-01-31",
            "2024-02-29",
            "2024-01-31T09:30",
            "2024-01-31T09:30:00Z",
            "2024-01-31 09:30:00.5+02:00",
            "2024-01-31T09:30:00-0500",
        ] {
            assert!(is_iso_date(ok), "{ok}");
        }
        for bad in [
            "2023-02-29",
            "2024-13-01",
            "24-01-01",
            "2024-01-31T9:30",
            "2024-01-31Tx",
            "nope",
        ] {
            assert!(!is_iso_date(bad), "{bad}");
        }
    }

    #[test]
    fn validation_messages() {
        let mut schema = BTreeMap::new();
        schema.insert(
            "title".to_owned(),
            Field {
                ty: FieldType::String,
                required: true,
                values: vec![],
                default: None,
            },
        );
        schema.insert(
            "date".to_owned(),
            Field {
                ty: FieldType::Date,
                required: false,
                values: vec![],
                default: None,
            },
        );
        schema.insert(
            "status".to_owned(),
            Field {
                ty: FieldType::String,
                required: false,
                values: vec!["draft".into(), "published".into()],
                default: None,
            },
        );
        let mut data = Map::new();
        data.insert("date".into(), Value::Str("2024-02-30".into()));
        data.insert("status".into(), Value::Str("x".into()));
        assert_eq!(
            validate(&schema, &data),
            vec![
                "field \"date\" must be an ISO date such as 2024-01-31 or 2024-01-31T09:30:00Z (got \"2024-02-30\")".to_owned(),
                "field \"status\" must be one of draft, published (got \"x\")".to_owned(),
                "missing required field \"title\"".to_owned(),
            ]
        );
    }

    #[test]
    fn names() {
        assert_eq!(exported_name("blog-posts"), "BlogPosts");
        assert_eq!(const_name("blog-posts"), "blogPosts");
        assert_eq!(const_name("2024"), "_2024");
    }
}
