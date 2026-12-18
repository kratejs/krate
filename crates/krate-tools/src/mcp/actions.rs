//! Server action discovery for list_actions and get_server_action_by_id
//! (Go's build.ListActions: discoverActionSources, parseActionExports and
//! the inline action names of inlineaction.Hoist).

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// One server action (Go's ActionInfo).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub id: String,
    pub export: String,
    pub source: String,
}

/// Go's inlineaction.ID.
pub fn action_id(rel: &str, export: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("krate:action:v1:{}\0{export}", rel.replace('\\', "/")).as_bytes());
    let sum = h.finalize();
    let hex: String = sum[..9].iter().map(|b| format!("{b:02x}")).collect();
    format!("a{hex}")
}

const SKIP_DIRS: &[&str] = &["node_modules", ".git", ".krate", "dist", "public", "vendor"];

fn is_source_file(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("tsx" | "ts" | "mts" | "jsx" | "js" | "mjs" | "cjs")
    )
}

fn source_type(path: &str) -> SourceType {
    SourceType::from_path(path)
        .unwrap_or_default()
        .with_jsx(true)
}

/// Where a "use server" directive sits in a module.
enum Directive {
    First,
    Misplaced,
    None,
}

/// Go's useServerDirective: a module-level "use server" string statement.
fn module_directive(prog: &Program<'_>) -> Directive {
    for d in &prog.directives {
        if d.directive.trim() == "use server" {
            return Directive::First;
        }
    }
    for (i, s) in prog.body.iter().enumerate() {
        if let Statement::ExpressionStatement(e) = s
            && let Expression::StringLiteral(l) = &e.expression
            && l.value.as_str().unwrap_or("").trim() == "use server"
        {
            return if i == 0 && prog.directives.is_empty() {
                Directive::First
            } else {
                Directive::Misplaced
            };
        }
    }
    Directive::None
}

fn body_is_use_server(body: Option<&FunctionBody<'_>>) -> bool {
    body.is_some_and(|b| {
        b.directives
            .first()
            .is_some_and(|d| d.directive.trim().trim_matches(['"', '\'']) == "use server")
    })
}

/// Finds inline actions in source order without descending into one.
struct InlineFinder {
    names: Vec<String>,
}

impl<'a> Visit<'a> for InlineFinder {
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        if body_is_use_server(f.body.as_deref()) {
            let name = if f.r#type == FunctionType::FunctionDeclaration {
                f.id.as_ref()
                    .map(|i| i.name.to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            self.names.push(name);
            return;
        }
        walk::walk_function(self, f, flags);
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        if matches!(&f.body, ArrowFunctionBody::FunctionBody(b) if body_is_use_server(Some(b))) {
            self.names.push(String::new());
            return;
        }
        walk::walk_arrow_function_expression(self, f);
    }
}

/// Literals, objects, arrays, templates and classes are never callable
/// (Go's neverCallable).
fn never_callable(e: &Expression<'_>) -> bool {
    match e {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ClassExpression(_) => true,
        Expression::ParenthesizedExpression(p) => never_callable(&p.expression),
        _ => false,
    }
}

/// Go's parseActionExports, names only: every export of a module-level
/// "use server" file.
fn action_exports(src: &str, rel: &str) -> Result<Vec<String>, String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(rel)).parse();
    if ret.diagnostics.has_errors() {
        return Err(format!("{rel}: the module does not parse"));
    }
    let not_fn = |what: &str, name: &str| {
        format!(
            "{rel}: server action module exports {what} {}; every export must be a function",
            super::policy::quote(name)
        )
    };
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: String| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    for s in &ret.program.body {
        match s {
            Statement::ExportAllDeclaration(_) => {
                return Err(format!(
                    "{rel}: a \"use server\" module cannot use `export *` or `export * as`"
                ));
            }
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => add(f
                    .id
                    .as_ref()
                    .map_or("default".into(), |i| i.name.to_string())),
                Declaration::VariableDeclaration(v) => {
                    for decl in &v.declarations {
                        let BindingPattern::BindingIdentifier(id) = &decl.id else {
                            return Err(format!(
                                "{rel}: server action module exports a destructured binding; every export must be a named function"
                            ));
                        };
                        if decl.init.as_ref().is_some_and(never_callable) {
                            return Err(not_fn("non-function", &id.name));
                        }
                        add(id.name.to_string());
                    }
                }
                Declaration::ClassDeclaration(c) => {
                    let n =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default();
                    return Err(not_fn("the class", &n));
                }
                Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => {
                }
                _ => {
                    return Err(format!(
                        "{rel}: server action module exports a non-function declaration"
                    ));
                }
            },
            Statement::ExportNamedDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for spec in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    add(spec.exported.name().to_string());
                }
            }
            Statement::ExportFromDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for spec in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    add(spec.exported.name().to_string());
                }
            }
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    let n =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default();
                    return Err(not_fn("the class", &n));
                }
                ExportDefaultDeclarationKind::FunctionDeclaration(_) => add("default".into()),
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                k => {
                    if let Some(e) = k.as_expression()
                        && never_callable(e)
                    {
                        return Err(not_fn("a non-function default", "default"));
                    }
                    add("default".into());
                }
            },
            _ => {}
        }
    }
    if out.is_empty() {
        return Err(format!(
            "server action file {rel} has \"use server\" but exports no functions"
        ));
    }
    Ok(out)
}

/// The inline action exports of a file (Go's Hoist naming:
/// inline_<index>[_<declared name>]).
fn inline_exports(src: &str, rel: &str) -> Vec<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(rel)).parse();
    if ret.diagnostics.has_errors() {
        return Vec::new();
    }
    let mut f = InlineFinder { names: Vec::new() };
    f.visit_program(&ret.program);
    f.names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let suffix: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if suffix.is_empty() {
                format!("inline_{i}")
            } else {
                format!("inline_{i}_{suffix}")
            }
        })
        .collect()
}

/// Go's ListActions: every action of the project, sorted by source and
/// export.
pub fn list_actions(root: &Path, out_dir: &Path) -> Result<Vec<ActionInfo>, String> {
    let out_abs = if out_dir.is_absolute() {
        out_dir.to_path_buf()
    } else {
        root.join(out_dir)
    };
    let mut files = Vec::new();
    walk_dir(root, root, &out_abs, &mut files);
    files.sort();
    let mut out = Vec::new();
    let mut misplaced = Vec::new();
    for abs in files {
        let Ok(src) = std::fs::read_to_string(&abs) else {
            continue;
        };
        if !src.contains("use server") {
            continue;
        }
        let rel = abs
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &src, source_type(&rel)).parse();
        let directive = if !ret.diagnostics.has_errors() {
            module_directive(&ret.program)
        } else {
            Directive::None
        };
        match directive {
            Directive::First => {
                for name in action_exports(&src, &rel)? {
                    out.push(ActionInfo {
                        id: action_id(&rel, &name),
                        export: name,
                        source: rel.clone(),
                    });
                }
            }
            Directive::Misplaced => misplaced.push(abs.to_string_lossy().into_owned()),
            Directive::None => {
                for name in inline_exports(&src, &rel) {
                    out.push(ActionInfo {
                        id: action_id(&rel, &name),
                        export: name,
                        source: rel.clone(),
                    });
                }
            }
        }
    }
    if !misplaced.is_empty() {
        return Err(format!(
            "\"use server\" must be the first statement in {}",
            misplaced.join(", ")
        ));
    }
    out.sort_by(|a, b| (&a.source, &a.export).cmp(&(&b.source, &b.export)));
    Ok(out)
}

fn walk_dir(root: &Path, dir: &Path, out_abs: &Path, files: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else {
            continue;
        };
        if ft.is_dir() {
            let name = e.file_name();
            if SKIP_DIRS.contains(&name.to_string_lossy().as_ref()) || p == out_abs {
                continue;
            }
            walk_dir(root, &p, out_abs, files);
        } else if is_source_file(&p) {
            files.push(p);
        }
    }
}

/// Go's packageName.
pub(super) fn package_name(spec: &str) -> String {
    let spec = spec.strip_prefix("node:").unwrap_or(spec);
    let parts: Vec<&str> = spec.split('/').collect();
    if spec.starts_with('@') && parts.len() >= 2 {
        format!("{}/{}", parts[0], parts[1])
    } else {
        parts[0].to_string()
    }
}

const STYLE_EXTS: &[&str] = &[".css", ".scss", ".sass", ".less", ".styl"];
const ASSET_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".avif", ".ico", ".woff", ".woff2", ".ttf",
    ".otf", ".mp4", ".webm", ".mp3", ".wav", ".json", ".txt",
];

impl super::service::Service {
    fn actions(&self) -> Result<Vec<ActionInfo>, String> {
        let cfg = self.config()?;
        list_actions(&self.root, Path::new(&cfg.out_dir))
    }

    /// The npm packages a module imports (Go's analyzeModule imports of
    /// kind "package"), in import order.
    fn module_packages(&self, rel: &str) -> Vec<String> {
        let Ok(src) = std::fs::read_to_string(self.root.join(rel)) else {
            return Vec::new();
        };
        let aliases: Vec<String> = self
            .config()
            .map(|c| {
                c.path_aliases
                    .0
                    .iter()
                    .map(|a| a.prefix.trim_end_matches('*').to_string())
                    .collect()
            })
            .unwrap_or_default();
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &src, source_type(rel)).parse();
        let mut out = Vec::new();
        for s in &ret.program.body {
            let spec = match s {
                Statement::ImportDeclaration(d) => d.source.value.as_str(),
                Statement::ExportFromDeclaration(d) => d.source.value.as_str(),
                Statement::ExportAllDeclaration(d) => d.source.value.as_str(),
                _ => continue,
            };
            let spec = spec.unwrap_or("");
            let spec = spec.split('?').next().unwrap_or(spec);
            let lower = spec.to_ascii_lowercase();
            if spec.starts_with('.')
                || STYLE_EXTS
                    .iter()
                    .chain(ASSET_EXTS)
                    .any(|e| lower.ends_with(e))
                || aliases
                    .iter()
                    .any(|a| !a.is_empty() && spec.starts_with(a.as_str()))
            {
                continue;
            }
            out.push(package_name(spec));
        }
        out
    }

    pub(super) fn list_actions_tool(&self, a: &serde_json::Value) -> super::tools::ToolResult {
        use super::tools::{error, go_map, json_result};
        use serde_json::json;
        let mut acts = match self.actions() {
            Ok(a) => a,
            Err(e) => return error(format!("scanning server actions: {e}")),
        };
        let q = super::tools::arg_str(a, "query").to_lowercase();
        if !q.is_empty() {
            acts.retain(|x| {
                format!("{} {} {}", x.export, x.source, x.id)
                    .to_lowercase()
                    .contains(&q)
            });
        }
        let (page, next) = match super::project::paginate(&acts, a, 100, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("total", json!(acts.len())),
            ("actions", json!(page)),
            ("nextCursor", json!(next)),
            (
                "note",
                json!(
                    "every export of a file whose first statement is \"use server\" is an action, served at POST /__krate/action/<id>"
                ),
            ),
        ]))
    }

    pub(super) fn get_action_by_id(&self, a: &serde_json::Value) -> super::tools::ToolResult {
        use super::tools::{error, go_map, json_result};
        use serde_json::json;
        let id = match super::tools::require_str(a, "id") {
            Ok(i) => i,
            Err(r) => return r,
        };
        let id = id.trim();
        let id = id.strip_prefix("/__krate/action/").unwrap_or(id);
        let acts = match self.actions() {
            Ok(a) => a,
            Err(e) => return error(format!("scanning server actions: {e}")),
        };
        let Some(act) = acts.iter().find(|x| x.id == id) else {
            return error(format!(
                "no server action with id {} ({} actions in the project); call list_actions",
                super::policy::quote(id),
                acts.len()
            ));
        };
        let mut res = vec![
            ("id", json!(act.id)),
            ("export", json!(act.export)),
            ("source", json!(act.source)),
            ("endpoint", json!(format!("/__krate/action/{}", act.id))),
        ];
        let pkgs = self.module_packages(&act.source);
        if !pkgs.is_empty() {
            res.push(("usesPackages", json!(pkgs)));
        }
        if let Ok(text) = std::fs::read_to_string(self.root.join(&act.source)) {
            let pat = format!(
                r"(?m)^\s*export\s+(?:async\s+)?(?:function\*?|const|let|var)\s+{}\b",
                regex::escape(&act.export)
            );
            if let Ok(re) = regex::Regex::new(&pat)
                && let Some(m) = re.find(&text)
            {
                res.push(("line", json!(text[..m.start()].matches('\n').count() + 1)));
            }
        }
        json_result(go_map(res))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_inline_names_follow_go() {
        assert_eq!(action_id("src/a.ts", "save").len(), 19);
        assert!(action_id("src/a.ts", "save").starts_with('a'));
        let src = "export default function Page() {\n  async function save(f) { 'use server'; }\n  return <form action={async () => { 'use server'; }} />;\n}\n";
        assert_eq!(inline_exports(src, "p.tsx"), ["inline_0_save", "inline_1"]);
        let mods = "'use server';\nexport async function a() {}\nexport const b = async () => {};\nexport { a as c };\n";
        assert_eq!(action_exports(mods, "m.ts").unwrap(), ["a", "b", "c"]);
        assert!(action_exports("'use server';\nexport const x = 1;\n", "m.ts").is_err());
    }
}
