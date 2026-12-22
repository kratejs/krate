//! Compile-time environment defines: `import.meta.env.X` and
//! `process.env.X` reads replaced with constant JavaScript, as Go's
//! esbuild `Define` does in every module the bundler loads.
//!
//! A read is replaced only when its whole member chain is a key of the
//! define map and `process` (for `process.env`) is not a local binding.
//! The replacement is an edit of the read's span in the module source, so
//! the rest of the module keeps its offsets (diagnostics point at the
//! source as written).

use std::collections::{BTreeMap, BTreeSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, MemberExpression, SimpleAssignmentTarget, Statement};
use oxc_ast_visit::Visit;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

/// Define keys (`import.meta.env.MODE`) mapped to JavaScript expressions
/// (`"production"`).
pub type Defines = BTreeMap<String, String>;

/// `source` with the define keys it reads replaced, or None when it reads
/// none of them (or does not parse).
pub fn apply(path: &str, source: &str, defines: &Defines) -> Option<String> {
    if defines.is_empty() || !(source.contains("import.meta") || source.contains("process")) {
        return None;
    }
    krate_frontend::with_allocator(|alloc| {
        let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return None;
        }
        let semantic = SemanticBuilder::new().build(&ret.program).semantic;
        let mut finder = Finder {
            scoping: semantic.scoping(),
            defines,
            edits: Vec::new(),
            writes: 0,
        };
        finder.visit_program(&ret.program);
        if finder.edits.is_empty() {
            return None;
        }
        let mut edits = finder.edits;
        edits.sort_by_key(|e| e.0);
        let mut out = String::with_capacity(source.len());
        let mut at = 0usize;
        for (start, end, value) in edits {
            if start < at {
                continue;
            }
            out.push_str(&source[at..start]);
            // Parenthesized, so `-x` or an object literal stays one operand.
            out.push('(');
            out.push_str(value);
            out.push(')');
            at = end;
        }
        out.push_str(&source[at..]);
        Some(out)
    })
}

struct Finder<'s> {
    scoping: &'s Scoping,
    defines: &'s Defines,
    edits: Vec<(usize, usize, &'s str)>,
    /// Inside an assignment target: a write is not a read to replace.
    writes: usize,
}

impl Finder<'_> {
    /// The dotted key of a member chain rooted at `import.meta` or at an
    /// unbound global identifier.
    fn key(&self, e: &MemberExpression<'_>) -> Option<String> {
        let prop = match e {
            MemberExpression::StaticMemberExpression(m) => m.property.name.to_string(),
            MemberExpression::ComputedMemberExpression(m) => match &m.expression {
                Expression::StringLiteral(s) => s.value.as_str()?.to_owned(),
                _ => return None,
            },
            MemberExpression::PrivateFieldExpression(_) => return None,
        };
        let base = match e.object() {
            Expression::ImportMeta(_) => "import.meta".to_owned(),
            Expression::Identifier(id) => {
                let global = id
                    .reference_id
                    .get()
                    .is_none_or(|r| self.scoping.get_reference(r).symbol_id().is_none());
                if !global {
                    return None;
                }
                id.name.as_str().to_owned()
            }
            other => self.key(other.as_member_expression()?)?,
        };
        Some(format!("{base}.{prop}"))
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.writes += 1;
        oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
        self.writes -= 1;
    }

    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if self.writes == 0
            && let Some(key) = self.key(it)
            && let Some((_, value)) = self.defines.get_key_value(&key)
        {
            let span = it.span();
            self.edits
                .push((span.start as usize, span.end as usize, value.as_str()));
            return;
        }
        oxc_ast_visit::walk::walk_member_expression(self, it);
    }
}

/// Go's KR8310: the `process.env` and `import.meta.env` reads of the
/// variables `names` in a module. The caller found those names where they
/// read as undefined, in the code the browser gets ([`shipped_env_reads`]) or
/// in what the static render ran ([`env_read_at`]). `generateStaticParams`
/// and `generateMetadata` run at build time with the real environment.
///
/// `source` is the module as written; reads of a key in `defines` are
/// inlined at build time and not reported.
pub fn unexposed_env_reads(
    path: &str,
    source: &str,
    defines: &Defines,
    names: &BTreeSet<String>,
) -> Vec<krate_diag::Diagnostic> {
    if names.is_empty() || !mentions_env(source) {
        return Vec::new();
    }
    let alloc = Allocator::default();
    let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return Vec::new();
    }
    let semantic = SemanticBuilder::new().build(&ret.program).semantic;
    let mut finder = EnvReads::new(semantic.scoping());
    for stmt in &ret.program.body {
        if !is_build_time_export(stmt) {
            finder.visit_statement(stmt);
        }
    }
    let lines = krate_frontend::astdoc::LineIndex::new(source);
    finder
        .reads
        .into_iter()
        .filter(|r| {
            names.contains(&r.name)
                && (r.name.is_empty() || !defines.contains_key(&format!("{}.{}", r.root, r.name)))
        })
        .map(|EnvRead { span, root, name }| {
            let (line, col) = lines.line_col(span.start as usize);
            let what = if name.is_empty() {
                root.to_owned()
            } else {
                format!("{root}.{name}")
            };
            let src_line = source.lines().nth(line - 1).unwrap_or("").trim_end_matches('\r');
            krate_diag::Diagnostic::new(
                path,
                line as i64,
                col as i64,
                format!("{what} is not exposed to the browser or to statically rendered output; it reads as undefined"),
                "name the variable with the KRATE_PUBLIC_ prefix (for example KRATE_PUBLIC_API_URL) to inline it at build time, or read it in a server component, API route or server action",
                src_line,
            )
            .with_severity(krate_diag::Severity::Warning)
            .with_code("KR8310")
            .with_env(root, &name)
        })
        .collect()
}

/// `export function generateStaticParams` / `generateMetadata` (or a
/// const of that name): code the build runs with the real environment.
fn is_build_time_export(stmt: &oxc_ast::ast::Statement<'_>) -> bool {
    use oxc_ast::ast::{Declaration, Statement};
    let Statement::ExportDeclaration(e) = stmt else {
        return false;
    };
    let is_name = |n: &str| matches!(n, "generateStaticParams" | "generateMetadata");
    match &e.declaration {
        Declaration::FunctionDeclaration(f) => f.id.as_ref().is_some_and(|i| is_name(&i.name)),
        Declaration::VariableDeclaration(v) => {
            !v.declarations.is_empty()
                && v.declarations.iter().all(|d| {
                    d.id.get_binding_identifier()
                        .is_some_and(|i| is_name(&i.name))
                })
        }
        _ => false,
    }
}

/// Whether a source may read the environment.
pub(crate) fn mentions_env(source: &str) -> bool {
    source.contains("import.meta") || source.contains("process.env")
}

/// Whether the text reads a variable by a name that is not in `defines`.
pub(crate) fn reads_private(source: &str, defines: &Defines) -> bool {
    [
        ("process", "process.env"),
        ("import.meta", "import.meta.env"),
    ]
    .into_iter()
    .any(|(word, root)| {
        source.match_indices(word).any(|(i, _)| {
            env_read_at(&source[i..]).is_some_and(|name| {
                !name.is_empty() && !defines.contains_key(&format!("{root}.{name}"))
            })
        })
    })
}

/// The variable read by the text at a `process` or `import.meta`: "" for the
/// whole object or a name the code computes. None when it is no such read.
pub(crate) fn env_read_at(text: &str) -> Option<String> {
    let rest = text
        .strip_prefix("process")
        .or_else(|| text.strip_prefix("import.meta"))?;
    let rest = member(rest, "env")?;
    Some(member_name(rest).unwrap_or_default())
}

fn member<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let rest = text.trim_start();
    let rest = rest.strip_prefix('?').unwrap_or(rest).strip_prefix('.')?;
    let rest = rest.trim_start().strip_prefix(name)?;
    (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')).then_some(rest)
}

/// The name of the member read after an object: `.X`, `?.X` or `["X"]`.
fn member_name(text: &str) -> Option<String> {
    let rest = text.trim_start();
    let rest = rest.strip_prefix('?').unwrap_or(rest);
    let dot = rest.strip_prefix('.');
    let rest = dot.unwrap_or(rest).trim_start();
    if let Some(key) = rest.strip_prefix('[') {
        let key = key.trim_start();
        let quote = key.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        return key[1..].split_once(quote).map(|(name, _)| name.to_owned());
    }
    dot?;
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(rest.len());
    (end > 0).then(|| rest[..end].to_owned())
}

/// What a marked read of the environment starts with.
const ENV_MARK: &str = "Object(\"krate:env:";

/// A browser module with its reads of the environment made what they are
/// there: undefined, or an empty object for a read of the whole. None when it
/// has none. Unlike `process.env.X` neither can have an effect, so the bundle
/// drops an unused one. With `mark` they are pure calls that say the name,
/// which are in the bundle when the reads would be ([`shipped_env_reads`]).
pub(crate) fn blank_env(
    path: &str,
    code: &str,
    defined: &[(String, String)],
    mark: bool,
) -> Option<Blanked> {
    if !mentions_env(code) {
        return None;
    }
    krate_frontend::with_allocator(|alloc| {
        let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
        let ret = oxc_parser::Parser::new(alloc, code, st).parse();
        if ret.diagnostics.has_errors() {
            return None;
        }
        let semantic = SemanticBuilder::new().build(&ret.program).semantic;
        let mut finder = EnvReads::new(semantic.scoping());
        finder.visit_program(&ret.program);
        finder.reads.retain(|r| {
            let key = format!("{}.{}", r.root, r.name);
            !defined.iter().any(|(k, _)| *k == key)
        });
        finder.reads.sort_by_key(|r| r.span.start);
        if finder.reads.is_empty() {
            return None;
        }
        let mut out = code.to_owned();
        for r in finder.reads.iter().rev() {
            let (start, end) = (r.span.start as usize, r.span.end as usize);
            // `process.env[name]` keeps its key.
            let end = match code[start..end].find("env") {
                Some(i) if r.name.is_empty() => start + i + 3,
                _ => end,
            };
            let value = match (mark, r.name.is_empty()) {
                (true, _) => format!("(/* @__PURE__ */ {ENV_MARK}{}\"))", r.name),
                (false, true) => "({})".to_owned(),
                (false, false) => "(void 0)".to_owned(),
            };
            out.replace_range(start..end, &value);
        }
        let exports =
            ret.program.body.iter().any(|s| {
                s.is_module_declaration() && !matches!(s, Statement::ImportDeclaration(_))
            });
        Some(Blanked { code: out, exports })
    })
}

/// See [`blank_env`].
pub(crate) struct Blanked {
    pub code: String,
    /// Whether the module exports anything: one that does not is imported
    /// for what it does.
    pub exports: bool,
}

/// The variables the bundled code of a marked [`blank_env`] module reads.
pub(crate) fn shipped_env_reads(code: &str) -> BTreeSet<String> {
    code.match_indices(ENV_MARK)
        .filter_map(|(i, mark)| code[i + mark.len()..].split_once('"'))
        .map(|(name, _)| name.to_owned())
        .collect()
}

struct EnvReads<'s> {
    scoping: &'s Scoping,
    reads: Vec<EnvRead>,
    /// Inside an assignment target.
    writes: usize,
}

struct EnvRead {
    span: oxc_span::Span,
    /// `process.env` or `import.meta.env`.
    root: &'static str,
    /// The variable; "" for a dynamic read or the whole object.
    name: String,
}

impl<'s> EnvReads<'s> {
    fn new(scoping: &'s Scoping) -> Self {
        EnvReads {
            scoping,
            reads: Vec::new(),
            writes: 0,
        }
    }
    /// `process.env` (with `process` a global) or `import.meta.env`.
    fn env_root(&self, e: &Expression<'_>) -> Option<&'static str> {
        let Expression::StaticMemberExpression(m) = e else {
            return None;
        };
        if m.property.name != "env" {
            return None;
        }
        match &m.object {
            Expression::ImportMeta(_) => Some("import.meta.env"),
            Expression::Identifier(id) if id.name == "process" => id
                .reference_id
                .get()
                .is_none_or(|r| self.scoping.get_reference(r).symbol_id().is_none())
                .then_some("process.env"),
            _ => None,
        }
    }
}

impl<'a> Visit<'a> for EnvReads<'_> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.writes += 1;
        oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
        self.writes -= 1;
    }

    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if self.writes == 0
            && let Some(root) = self.env_root(it.object())
        {
            let name = match it {
                MemberExpression::StaticMemberExpression(m) => m.property.name.to_string(),
                MemberExpression::ComputedMemberExpression(m) => match &m.expression {
                    Expression::StringLiteral(s) => s.value.as_str().unwrap_or("").to_owned(),
                    _ => String::new(),
                },
                MemberExpression::PrivateFieldExpression(_) => String::new(),
            };
            self.reads.push(EnvRead {
                span: it.span(),
                root,
                name,
            });
            return;
        }
        oxc_ast_visit::walk::walk_member_expression(self, it);
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        // A bare `process.env` (passed whole, spread) is a read of the object.
        if self.writes == 0
            && let Some(root) = self.env_root(it)
        {
            self.reads.push(EnvRead {
                span: it.span(),
                root,
                name: String::new(),
            });
            return;
        }
        oxc_ast_visit::walk::walk_expression(self, it);
    }
}

/// Go's `publicEnvDefines`: the build constants, then every variable with
/// a public prefix from `files` (the project's .env values) and `shell`
/// (the shell winning), each as `import.meta.env.X` and `process.env.X`.
pub fn public_env(
    dev: bool,
    base_path: &str,
    prefixes: &[String],
    files: &BTreeMap<String, String>,
    shell: &BTreeMap<String, String>,
) -> Defines {
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let mode = if dev { "development" } else { "production" };
    let js_bool = |b: bool| if b { "true" } else { "false" }.to_owned();
    let mut base = base_path.to_owned();
    if !base.ends_with('/') {
        base.push('/');
    }
    let mut defs = Defines::new();
    for prefix in ["import.meta.env.", "process.env."] {
        defs.insert(format!("{prefix}MODE"), quote(mode));
        defs.insert(format!("{prefix}DEV"), js_bool(dev));
        defs.insert(format!("{prefix}PROD"), js_bool(!dev));
        defs.insert(format!("{prefix}BASE_URL"), quote(&base));
        defs.insert(format!("{prefix}SSR"), "false".into());
        defs.insert(format!("{prefix}NODE_ENV"), quote(mode));
    }
    for (k, v) in files.iter().chain(shell) {
        if prefixes.iter().any(|p| k.starts_with(p.as_str())) {
            defs.insert(format!("import.meta.env.{k}"), quote(v));
            defs.insert(format!("process.env.{k}"), quote(v));
        }
    }
    defs
}

/// Go's `clientEnvDefines`: the public defines plus an empty `process.env`
/// for browser bundles, so other reads yield undefined instead of throwing.
pub fn client_env(public: &Defines) -> Defines {
    let mut defs = public.clone();
    defs.insert("process.env".into(), "{}".into());
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs() -> Defines {
        let files = [
            ("KRATE_PUBLIC_BASE_PATH".to_owned(), "/docs".to_owned()),
            ("SECRET".into(), "x".into()),
        ]
        .into_iter()
        .collect();
        let shell = [("KRATE_PUBLIC_BASE_PATH".to_owned(), "/".to_owned())]
            .into_iter()
            .collect();
        public_env(false, "/", &["KRATE_PUBLIC_".into()], &files, &shell)
    }

    #[test]
    fn unexposed_env_reads_are_reported_where_they_reach_the_browser() {
        let src = "export const generateMetadata = () => ({ title: process.env.TITLE });\nexport default function P() {\n  const env = process.env;\n  return <p>{import.meta.env.API_URL}{process.env['TOKEN']}</p>;\n}\n";
        let names = |list: &[&str]| {
            list.iter()
                .map(|n| (*n).to_owned())
                .collect::<BTreeSet<_>>()
        };
        let all = names(&[
            "",
            "TITLE",
            "API_URL",
            "TOKEN",
            "X",
            "KRATE_PUBLIC_BASE_PATH",
        ]);
        let d = unexposed_env_reads("p.tsx", src, &defs(), &all);
        let got: Vec<(i64, i64, &str, &str)> = d
            .iter()
            .map(|d| (d.line, d.col, d.env_root.as_str(), d.env_name.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (3, 15, "process.env", ""),
                (4, 14, "import.meta.env", "API_URL"),
                (4, 39, "process.env", "TOKEN")
            ]
        );
        assert_eq!(d[0].code.as_str(), "KR8310");
        assert!(
            d[1].message
                .starts_with("import.meta.env.API_URL is not exposed")
        );
        assert_eq!(
            d[1].source,
            "  return <p>{import.meta.env.API_URL}{process.env['TOKEN']}</p>;"
        );
        // Shadowed names are fine, and what the caller did not find.
        let none = |src: &str| unexposed_env_reads("a.tsx", src, &defs(), &all).is_empty();
        let other = unexposed_env_reads("p.tsx", src, &defs(), &names(&["OTHER"]));
        assert!(other.is_empty(), "{other:?}");
        assert!(none("export function f(process) { return process.env.X; }"));
        // Defined (public and build) names are inlined.
        assert!(none(
            "export const a = import.meta.env.MODE + process.env.KRATE_PUBLIC_BASE_PATH;"
        ));
    }

    #[test]
    fn env_reads_of_bundled_code() {
        for (text, name) in [
            ("process.env.A + 1", Some("A")),
            ("process?.env?.A_1", Some("A_1")),
            ("import.meta.env[\"B\"]", Some("B")),
            ("process.env[key]", Some("")),
            ("process.env)", Some("")),
            ("process.cwd()", None),
            ("import.meta.url", None),
            ("process.envelope", None),
        ] {
            assert_eq!(env_read_at(text).as_deref(), name, "{text}");
        }
        let source = "export const a = process.env.DB_URL ?? process.env.NODE_ENV;\nconst b = import.meta.env[\"KEY\"], c = process.env[a];\nprocess.env.W = 1;\n";
        let defined = [("process.env.NODE_ENV".to_owned(), "1".to_owned())];
        let blank = blank_env("a.ts", source, &defined, false).unwrap();
        assert!(blank.exports);
        assert_eq!(
            blank.code,
            "export const a = (void 0) ?? process.env.NODE_ENV;\nconst b = (void 0), c = ({})[a];\nprocess.env.W = 1;\n"
        );
        let marked = blank_env("a.ts", source, &defined, true).unwrap();
        let got: Vec<String> = shipped_env_reads(&marked.code).into_iter().collect();
        assert_eq!(got, ["", "DB_URL", "KEY"]);
    }

    #[test]
    fn the_shell_wins_and_only_public_names_are_defined() {
        let d = defs();
        assert_eq!(d["import.meta.env.KRATE_PUBLIC_BASE_PATH"], "\"/\"");
        assert_eq!(d["process.env.KRATE_PUBLIC_BASE_PATH"], "\"/\"");
        assert!(!d.contains_key("import.meta.env.SECRET"));
        assert_eq!(d["import.meta.env.MODE"], "\"production\"");
        assert_eq!(d["import.meta.env.PROD"], "true");
        assert_eq!(d["import.meta.env.DEV"], "false");
        assert_eq!(d["process.env.NODE_ENV"], "\"production\"");
    }

    #[test]
    fn replaces_reads_not_writes_or_locals() {
        let src = "export const B = import.meta.env.KRATE_PUBLIC_BASE_PATH;\nconst m = process.env['MODE'];\nfunction f(process) { return process.env.MODE; }\nprocess.env.MODE = 'x';\nconst s = import.meta.env.SECRET;\n";
        let out = apply("a.ts", src, &defs()).unwrap();
        assert!(out.contains("export const B = (\"/\");"), "{out}");
        assert!(out.contains("const m = (\"production\");"), "{out}");
        assert!(out.contains("return process.env.MODE;"), "{out}");
        assert!(out.contains("process.env.MODE = 'x';"), "{out}");
        assert!(out.contains("import.meta.env.SECRET"), "{out}");
        assert_eq!(apply("a.ts", "const a = 1;", &defs()), None);
    }
}
