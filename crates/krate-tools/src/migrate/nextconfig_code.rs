//! Computed next.config values carried into krate.config.ts as code (Go's
//! nextconfig_code.go): the preamble statements they need, the markers that
//! stand for them in the encoded JSON, and the evaluation that disables a
//! piece that does not run.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use krate_config::json::Json;
use oxc_ast::ast::{Declaration, ImportDeclarationSpecifier, Program, Statement};
use oxc_span::GetSpan;

use super::gojson::string;
use super::jsscan::{dedent, identifiers, indent_lines};
use super::nextconfig::{NextConfigData, NextHeaderRule, patterns_json};
use super::types::ManualItem;
use super::util::{fp, jss, re};

/// A fragment of next.config copied into krate.config.ts as code.
#[derive(Clone, Debug, Default)]
pub(crate) struct CodePiece {
    pub label: String,
    pub text: String,
    /// The error that made the generated config fail; the piece is then
    /// written as a comment.
    pub disabled: String,
    temp_off: bool,
    /// The rule's static part, written when the code fails to evaluate.
    pub fallback: Option<Box<NextHeaderRule>>,
}

impl CodePiece {
    pub(crate) fn new(label: String, text: String) -> Self {
        CodePiece {
            label,
            text,
            ..Default::default()
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.disabled.is_empty() && !self.temp_off
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StmtKind {
    Skip,
    Import,
    Decl,
    Effect,
}

#[derive(Clone, Debug)]
struct PreStmt {
    kind: StmtKind,
    names: Vec<String>,
    text: String,
    idents: HashSet<String>,
    blank_before: bool,
}

/// next.config's top-level statements, so the ones a code piece needs can
/// be copied into krate.config.ts.
#[derive(Clone, Debug, Default)]
pub(crate) struct PreambleSource {
    stmts: Vec<PreStmt>,
    /// Local name to the type it names in a dropped `import type` from next.
    next_types: BTreeMap<String, String>,
}

fn dropped_import_source(src: &str) -> bool {
    src == "next" || src.starts_with("next/") || src == "@next/env"
}

re!(TYPE_IMPORT, r"^\s*import\s+type\b");
re!(
    TYPE_ONLY_DECL,
    r"^\s*(?:export\s+)?(?:declare\s+|type\s+\w|interface\s+\w)"
);
re!(LOAD_ENV_CALL, r"\bloadEnvConfig\b");
re!(
    NEXT_TYPE_IMPORT,
    r#"(?m)^\s*import\s+type\s*\{([^}]*)\}\s*from\s*['"]([^'"]+)['"]"#
);

fn decl_names(d: &Declaration<'_>) -> Option<Vec<String>> {
    match d {
        Declaration::VariableDeclaration(v) => Some(
            v.declarations
                .iter()
                .flat_map(|d| {
                    d.id.get_binding_identifiers()
                        .into_iter()
                        .map(|id| id.name.as_str().to_string())
                })
                .collect(),
        ),
        Declaration::FunctionDeclaration(f) => {
            Some(f.id.iter().map(|id| id.name.as_str().to_string()).collect())
        }
        Declaration::ClassDeclaration(c) => {
            Some(c.id.iter().map(|id| id.name.as_str().to_string()).collect())
        }
        _ => None,
    }
}

fn leading_blank_line(s: &str) -> bool {
    let mut nl = 0;
    for c in s.chars() {
        match c {
            '\n' => nl += 1,
            ' ' | '\t' | '\r' => {}
            _ => return nl >= 2,
        }
    }
    nl >= 2
}

fn split_trailing_comments(raw: &str) -> (String, String) {
    let lines: Vec<&str> = raw.split('\n').collect();
    let mut cut = lines.len();
    for i in (0..lines.len()).rev() {
        let l = lines[i].trim();
        if l.is_empty() || l.starts_with("//") || (l.starts_with("/*") && l.ends_with("*/")) {
            cut = i;
            continue;
        }
        break;
    }
    let tail = lines[cut..].join("\n");
    let tail = tail.trim();
    (
        lines[..cut].join("\n"),
        if tail.is_empty() {
            String::new()
        } else {
            format!("{tail}\n")
        },
    )
}

impl PreambleSource {
    /// Splits prog's top-level statements; the statement holding the config
    /// object at config_offset and the default export are not preamble.
    pub(crate) fn new(src: &str, prog: &Program<'_>, config_offset: usize) -> Option<Self> {
        // Go's parser drops type-only imports from the program body.
        let body: Vec<&Statement<'_>> = prog
            .body
            .iter()
            .filter(|s| !matches!(s, Statement::ImportDeclaration(i) if i.import_kind.is_type()))
            .collect();
        let starts: Vec<usize> = body.iter().map(|s| s.span().start as usize).collect();
        if starts.windows(2).any(|w| w[1] < w[0]) {
            return None;
        }
        let mut ps = PreambleSource::default();
        for m in NEXT_TYPE_IMPORT.captures_iter(src) {
            if !dropped_import_source(&m[2]) {
                continue;
            }
            for spec in m[1].split(',') {
                let s = spec.trim();
                let f: Vec<&str> = s
                    .strip_prefix("type ")
                    .unwrap_or(s)
                    .split_whitespace()
                    .collect();
                match f.len() {
                    1 => {
                        ps.next_types.insert(f[0].into(), f[0].into());
                    }
                    3 if f[1] == "as" => {
                        ps.next_types.insert(f[2].into(), f[0].into());
                    }
                    _ => {}
                }
            }
        }
        let mut carry = String::new();
        let mut prev_rest = String::new();
        for (i, s) in body.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(src.len());
            if starts[i] > end || end > src.len() {
                return None;
            }
            let raw = &src[starts[i]..end];
            let (text, tail) = split_trailing_comments(raw);
            let mut st = PreStmt {
                kind: StmtKind::Skip,
                names: Vec::new(),
                text: format!("{carry}{text}")
                    .trim_end_matches([' ', '\t', '\r', '\n'])
                    .to_string(),
                idents: HashSet::new(),
                blank_before: leading_blank_line(&prev_rest),
            };
            carry = tail;
            prev_rest = raw[text.len()..].to_string();
            let holds_config = config_offset >= starts[i] && config_offset < end;
            match s {
                Statement::ImportDeclaration(n) => {
                    if !(TYPE_IMPORT.is_match(&text) || dropped_import_source(&jss(n.source.value)))
                    {
                        st.kind = StmtKind::Import;
                        for sp in n.specifiers.iter().flatten() {
                            match sp {
                                ImportDeclarationSpecifier::ImportDefaultSpecifier(d) => {
                                    st.names.push(d.local.name.as_str().to_string())
                                }
                                ImportDeclarationSpecifier::ImportNamespaceSpecifier(d) => {
                                    st.names.push(d.local.name.as_str().to_string())
                                }
                                ImportDeclarationSpecifier::ImportSpecifier(d) => {
                                    st.names.push(d.local.name.as_str().to_string())
                                }
                            }
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(_) => {}
                Statement::ExportDeclaration(n) => {
                    if !holds_config && let Some(names) = decl_names(&n.declaration) {
                        st.kind = StmtKind::Decl;
                        st.names = names;
                    }
                }
                Statement::ExportNamedDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportAllDeclaration(_) => {}
                Statement::VariableDeclaration(_)
                | Statement::FunctionDeclaration(_)
                | Statement::ClassDeclaration(_) => {
                    if !holds_config && let Some(names) = s.as_declaration().and_then(decl_names) {
                        st.kind = StmtKind::Decl;
                        st.names = names;
                    }
                }
                _ => {
                    if !(holds_config
                        || LOAD_ENV_CALL.is_match(&text)
                        || TYPE_ONLY_DECL.is_match(&text))
                    {
                        st.kind = StmtKind::Effect;
                    }
                }
            }
            if st.kind == StmtKind::Decl
                && (TYPE_ONLY_DECL.is_match(&text) || LOAD_ENV_CALL.is_match(&text))
            {
                st.kind = StmtKind::Skip;
            }
            if st.kind != StmtKind::Skip {
                st.idents = identifiers(&st.text);
            }
            ps.stmts.push(st);
        }
        Some(ps)
    }

    /// Whether a top-level statement other than the config declares name.
    pub(crate) fn declares(&self, name: &str) -> bool {
        self.stmts
            .iter()
            .filter(|s| matches!(s.kind, StmtKind::Decl | StmtKind::Import))
            .any(|s| s.names.iter().any(|n| n == name))
    }

    /// Whether a statement other than name's declaration or an import
    /// mentions it.
    pub(crate) fn mutated_elsewhere(&self, name: &str) -> bool {
        self.stmts.iter().any(|st| {
            if matches!(st.kind, StmtKind::Skip | StmtKind::Import) || !st.idents.contains(name) {
                return false;
            }
            !(st.kind == StmtKind::Decl && st.names.iter().any(|n| n == name))
        })
    }

    /// The imports and statements the code texts need, in source order.
    pub(crate) fn build(&self, texts: &[String]) -> String {
        if texts.is_empty() {
            return String::new();
        }
        let mut needed: HashSet<String> = HashSet::new();
        for t in texts {
            needed.extend(identifiers(t));
        }
        let mut include = vec![false; self.stmts.len()];
        let mut declared: HashSet<String> = HashSet::new();
        let mut changed = true;
        while changed {
            changed = false;
            for (i, st) in self.stmts.iter().enumerate() {
                if include[i] {
                    continue;
                }
                let take = match st.kind {
                    StmtKind::Decl => st.names.iter().any(|n| needed.contains(n)),
                    StmtKind::Effect => st.idents.iter().any(|id| declared.contains(id)),
                    _ => false,
                };
                if !take {
                    continue;
                }
                include[i] = true;
                changed = true;
                if st.kind == StmtKind::Decl {
                    declared.extend(st.names.iter().cloned());
                }
                needed.extend(st.idents.iter().cloned());
            }
        }
        let mut imports = Vec::new();
        let mut rest = String::new();
        for (i, st) in self.stmts.iter().enumerate() {
            if st.kind == StmtKind::Import {
                if st.names.iter().any(|n| needed.contains(n)) {
                    imports.push(st.text.clone());
                }
            } else if include[i] {
                if !rest.is_empty() {
                    rest.push('\n');
                    if st.blank_before {
                        rest.push('\n');
                    }
                }
                rest.push_str(&st.text);
            }
        }
        imports.extend(self.krate_type_imports(&include));
        let mut parts = Vec::new();
        if !imports.is_empty() {
            parts.push(imports.join("\n"));
        }
        if !rest.is_empty() {
            parts.push(rest);
        }
        parts.join("\n\n")
    }

    fn krate_type_imports(&self, include: &[bool]) -> Vec<String> {
        let mut used = BTreeSet::new();
        for (i, st) in self.stmts.iter().enumerate() {
            if !include[i] {
                continue;
            }
            for local in self.next_types.keys() {
                if st.idents.contains(local) {
                    used.insert(local.clone());
                }
            }
        }
        used.into_iter()
            .map(|local| {
                if self.next_types.get(&local).map(String::as_str) == Some("NextConfig") {
                    let spec = if local == "KrateConfig" {
                        "KrateConfig".to_string()
                    } else {
                        format!("KrateConfig as {local}")
                    };
                    format!("import type {{ {spec} }} from '@krate/core';")
                } else {
                    format!("type {local} = any; // a next type with no Krate counterpart")
                }
            })
            .collect()
    }

    /// Every name build(texts) binds.
    pub(crate) fn bound_names(&self, texts: &[String]) -> Vec<String> {
        let built = self.build(texts);
        if built.is_empty() {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        for st in &self.stmts {
            if matches!(st.kind, StmtKind::Decl | StmtKind::Import) && built.contains(&st.text) {
                seen.extend(st.names.iter().cloned());
            }
        }
        seen.into_iter().collect()
    }
}

re!(
    CODE_MARKER,
    r#"(?m)^([ \t]*)"__krate_code_(\d+)__",?[ \t]*$"#
);

fn code_marker(i: usize) -> String {
    format!("__krate_code_{i}__")
}

/// Replaces each marker line with its piece's code, or a comment when the
/// piece is disabled.
pub(crate) fn expand_code_markers(body: &str, pieces: &[&CodePiece]) -> String {
    CODE_MARKER
        .replace_all(body, |c: &regex::Captures| {
            let m = &c[0];
            let idx: usize = c[2].parse().unwrap_or(usize::MAX);
            let indent = &c[1];
            let Some(p) = pieces.get(idx) else {
                return m.to_string();
            };
            let comma = if m.trim().ends_with(',') { "," } else { "" };
            if !p.active() {
                if p.disabled.is_empty() {
                    return String::new();
                }
                let mut b = format!("{indent}// krate migrate: {} was not carried over; it failed to evaluate here:\n", p.label);
                for l in p.disabled.trim().split('\n') {
                    b.push_str(&format!("{indent}//   {}\n", l.trim_end_matches([' ', '\t', '\r'])));
                }
                for l in dedent(&p.text).split('\n') {
                    b.push_str(&format!("{indent}// {}\n", l.trim_end_matches([' ', '\t', '\r'])));
                }
                return b.trim_end_matches('\n').to_string();
            }
            format!("{indent}{}{comma}", indent_lines(&dedent(&p.text), indent))
        })
        .into_owned()
}

pub(crate) fn active_texts(pieces: &[&CodePiece]) -> Vec<String> {
    pieces
        .iter()
        .filter(|p| p.active())
        .map(|p| p.text.clone())
        .collect()
}

/// The code pieces in marker order: header rules, then remotePatterns.
pub(crate) fn code_pieces(n: &NextConfigData) -> Vec<&CodePiece> {
    n.headers
        .iter()
        .filter_map(|r| r.code.as_ref())
        .chain(n.image_code.iter())
        .collect()
}

fn code_pieces_mut(n: &mut NextConfigData) -> Vec<&mut CodePiece> {
    n.headers
        .iter_mut()
        .filter_map(|r| r.code.as_mut())
        .chain(n.image_code.iter_mut())
        .collect()
}

/// The code pieces behind one config key.
pub(crate) fn key_pieces<'n>(n: &'n NextConfigData, key: &str) -> Vec<&'n CodePiece> {
    if key == "images" {
        return n.image_code.iter().collect();
    }
    n.headers.iter().filter_map(|r| r.code.as_ref()).collect()
}

/// The headers array: static rules, and a marker for each code piece.
pub(crate) fn headers_value(n: &NextConfigData) -> Json {
    let mut out = Vec::new();
    let mut idx = 0;
    for r in &n.headers {
        if let Some(code) = &r.code {
            match (&code.fallback, code.disabled.is_empty()) {
                (Some(fb), false) => out.push(fb.json()),
                _ => out.push(string(code_marker(idx))),
            }
            idx += 1;
            continue;
        }
        out.push(r.json());
    }
    Json::Array(out)
}

/// The images object (sorted keys), or None.
pub(crate) fn images_value(n: &NextConfigData) -> Option<Json> {
    if n.images.is_empty() && n.image_code.is_empty() {
        return None;
    }
    let mut out = n.images.clone();
    if !n.image_code.is_empty() {
        let base = n.headers.iter().filter(|r| r.code.is_some()).count();
        let mut list = match patterns_json(&n.remote_patterns) {
            Json::Array(a) => a,
            _ => Vec::new(),
        };
        for i in 0..n.image_code.len() {
            list.push(string(code_marker(base + i)));
        }
        out.insert("remotePatterns".into(), Json::Array(list));
    }
    Some(Json::Object(out.into_iter().collect()))
}

/// The process.env krate.config.ts sees when the migrator checks it.
pub(crate) fn config_verify_env(root: &str, env_dir: &str) -> BTreeMap<String, String> {
    let dir = if env_dir.is_empty() {
        root.to_string()
    } else {
        fp::join(&[root, env_dir])
    };
    let mut env = krate_config::Environ::from_process();
    let files = env.load(&dir, "production").unwrap_or_default();
    env.merge(&files)
}

re!(
    CORE_IMPORT,
    r#"import \{ defineConfig \} from ['"]@krate/core['"];?"#
);

pub(crate) type Render<'r> = &'r dyn Fn(&NextConfigData) -> Result<Vec<u8>, String>;

/// Evaluates the generated config; when it fails, each code piece is tried
/// alone and the failing ones are disabled and reported.
pub(crate) fn verify_carried(
    root: &str,
    next: &mut NextConfigData,
    env: &BTreeMap<String, String>,
    render: Render<'_>,
) -> (Vec<ManualItem>, Option<krate_config::Config>) {
    let eval = |next: &NextConfigData| -> Result<Option<krate_config::Config>, String> {
        let content = render(next)?;
        if content.is_empty() {
            return Ok(None);
        }
        let src = CORE_IMPORT
            .replace_all(
                &String::from_utf8_lossy(&content),
                "const defineConfig = (c: any) => c;",
            )
            .into_owned();
        krate_config::load::evaluate_source(root, &src, env.clone())
            .map(Some)
            .map_err(|e| e.message)
    };
    if let Ok(cfg) = eval(next) {
        return (Vec::new(), cfg);
    }
    let n = code_pieces(next).len();
    let mut failed: Vec<Option<String>> = vec![None; n];
    for (i, slot) in failed.iter_mut().enumerate() {
        for (j, q) in code_pieces_mut(next).into_iter().enumerate() {
            q.temp_off = j != i;
        }
        if let Err(e) = eval(next) {
            *slot = Some(error_summary(&e));
        }
    }
    for (q, f) in code_pieces_mut(next).into_iter().zip(&failed) {
        q.temp_off = false;
        if let Some(msg) = f {
            q.disabled = msg.clone();
        }
    }
    let cfg = match eval(next) {
        Ok(c) => c,
        Err(e) => {
            let msg = error_summary(&e);
            for p in code_pieces_mut(next) {
                if p.disabled.is_empty() {
                    p.disabled = msg.clone();
                }
            }
            eval(next).ok().flatten()
        }
    };
    let mut items = Vec::new();
    for p in code_pieces(next) {
        if p.disabled.is_empty() {
            continue;
        }
        let mut reason = format!(
            "next.config {} could not be carried into krate.config.ts and is commented out there: {}",
            p.label, p.disabled
        );
        let mut hint = "krate.config.ts is evaluated by esbuild and an embedded QuickJS, so it cannot import Next.js packages (next/server, next/headers) or Node-only modules the evaluator does not shim. Move the value into a plain module and import it, or write the rule by hand".to_string();
        if p.fallback.is_some() {
            reason.push_str(" (its static headers were translated instead)");
        } else if p.label.starts_with("headers") {
            hint.push_str(". Until it runs, `krate serve` does not send these headers");
        }
        items.push(ManualItem::new("krate.config.ts", reason, hint));
    }
    (items, cfg)
}

/// The first lines of an evaluation error.
fn error_summary(err: &str) -> String {
    let msg = err.strip_prefix("evaluating config: ").unwrap_or(err);
    let lines: Vec<String> = msg
        .trim()
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("at ") && *l != "bundling entry:")
        .take(3)
        // `file:line:col: message`, the file with "/" as in the whole report.
        .map(|l| match l.split_once(": ") {
            Some((at, text)) => format!("{}: {text}", super::util::fp::to_slash(at)),
            None => l.to_owned(),
        })
        .collect();
    lines.join("\n")
}

/// The header sets of an evaluated config.
pub(crate) fn evaluated_header_sets(cfg: &krate_config::Config) -> Vec<BTreeMap<String, String>> {
    cfg.headers
        .iter()
        .map(|r| {
            r.headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .collect()
}

const SECURITY_ONLY_HEADERS: [&str; 9] = [
    "content-security-policy",
    "content-security-policy-report-only",
    "x-frame-options",
    "x-content-type-options",
    "permissions-policy",
    "referrer-policy",
    "cross-origin-opener-policy",
    "cross-origin-embedder-policy",
    "cross-origin-resource-policy",
];

/// Whether the header rules set security headers but no HSTS.
pub(crate) fn missing_hsts(rules: &[BTreeMap<String, String>]) -> bool {
    let mut security = false;
    for headers in rules {
        for k in headers.keys() {
            let lk = k.to_lowercase();
            if lk == "strict-transport-security" {
                return false;
            }
            security = security || SECURITY_ONLY_HEADERS.contains(&lk.as_str());
        }
    }
    security
}

pub(crate) const HSTS_INFO: &str =
    "Krate also sends HSTS for https baseUrl; set security.hsts: \"off\" to match Next exactly";
