//! Compile-time environment defines: `import.meta.env.X` and
//! `process.env.X` reads replaced with constant JavaScript, as Go's
//! esbuild `Define` does in every module the bundler loads.
//!
//! A read is replaced only when its whole member chain is a key of the
//! define map and `process` (for `process.env`) is not a local binding.
//! The replacement is an edit of the read's span in the module source, so
//! the rest of the module keeps its offsets (diagnostics point at the
//! source as written).

use std::collections::BTreeMap;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, MemberExpression, SimpleAssignmentTarget};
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
    let alloc = Allocator::default();
    let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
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
