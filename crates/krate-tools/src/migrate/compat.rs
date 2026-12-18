//! Runtime compatibility probes the migrator needs (Go's
//! jsruntime.MiddlewareNeedsNode and its compat scan, and
//! inlineaction.FirstPos): whether the middleware needs the Node runtime,
//! and the first inline "use server" function of a module.
//!
//! The middleware's module graph is followed the way the Go probe's esbuild
//! bundle does (node conditions, tsconfig aliases, `next` external, Node
//! builtins external, type-only imports elided); every JS/TS module in it is
//! scanned for unguarded references to globals the embedded runtime lacks,
//! per the ledger in packages/native/jsruntime/compat.json. Global
//! references are the unresolved references of oxc's semantic analysis.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::LazyLock;

use krate_config::json::Json;
use krate_frontend::graph::imports::ImportKind;
use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BinaryOperator, ConditionalExpression, Expression,
    Function, FunctionBody, IdentifierReference, IfStatement, LogicalExpression, MemberExpression,
    UnaryOperator, WhileStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_syntax::scope::ScopeFlags;

use super::localmodules::load_ts_aliases;
use super::util::{fp, jss};

/// API to (status, feature) from the embedded runtime ledger.
static LEDGER: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    let raw = include_str!("../../../../packages/native/jsruntime/compat.json");
    let mut out = HashMap::new();
    if let Ok(v) = krate_config::json::parse(raw.as_bytes())
        && let Some(Json::Array(rows)) = v.get("rows")
    {
        for r in rows {
            if let (Some(api), Some(status)) = (
                r.get("api").and_then(|x| x.as_str()),
                r.get("status").and_then(|x| x.as_str()),
            ) {
                out.insert(api.to_string(), status.to_string());
            }
        }
    }
    out
});

const SCAN_MAX_BYTES: u64 = 4 << 20;

fn scannable(path: &str) -> bool {
    matches!(
        fp::ext(path).to_ascii_lowercase().as_str(),
        ".js" | ".mjs" | ".cjs" | ".jsx" | ".ts" | ".mts" | ".cts" | ".tsx"
    )
}

fn source_type(path: &str) -> oxc_span::SourceType {
    oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx())
}

/// Why the middleware needs ssr.middlewareRuntime "node": the Node builtins
/// its bundle imports and the unsupported globals it uses (sorted, empty
/// when it runs in the embedded runtime or cannot be bundled).
pub(crate) fn middleware_needs_node(root: &str, entry: &str) -> Vec<String> {
    let Some((files, externals)) = bundle_inputs(root, entry) else {
        return Vec::new();
    };
    let mut reasons: BTreeSet<String> = externals
        .into_iter()
        .map(|p| format!("imports {p}"))
        .collect();
    for f in &files {
        if !scannable(f)
            || std::fs::metadata(f)
                .map(|m| m.len() > SCAN_MAX_BYTES)
                .unwrap_or(true)
        {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(f) else {
            continue;
        };
        for api in unsupported_globals(f, &src) {
            reasons.insert(format!("uses {api}"));
        }
    }
    reasons.into_iter().collect()
}

/// The files a node-platform bundle of entry reads, and the external
/// modules its import statements keep (Node builtins and cloudflare:
/// modules; next and next/* are external but not reported). None when a
/// module does not resolve or parse, where the Go probe's build fails.
fn bundle_inputs(root: &str, entry: &str) -> Option<(Vec<String>, BTreeSet<String>)> {
    let resolver = krate_frontend::Resolver::new();
    let aliases = load_ts_aliases(root);
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::from([entry.to_string()]);
    let mut files = Vec::new();
    let mut externals = BTreeSet::new();
    while let Some(path) = queue.pop_front() {
        if !seen.insert(path.clone()) {
            continue;
        }
        files.push(path.clone());
        if !scannable(&path) {
            continue;
        }
        let src = std::fs::read_to_string(&path).ok()?;
        let alloc = oxc_allocator::Allocator::default();
        let ret = oxc_parser::Parser::new(&alloc, &src, source_type(&path)).parse();
        if ret.diagnostics.has_errors() {
            return None;
        }
        let info = krate_frontend::graph::module_info(&ret.program, &src, &path);
        for rec in &info.imports {
            if rec.elided || rec.type_only || (rec.kind == ImportKind::Dynamic && rec.template) {
                continue;
            }
            let spec = rec.specifier.as_str();
            let statement = matches!(
                rec.kind,
                ImportKind::Static
                    | ImportKind::SideEffect
                    | ImportKind::ReexportAll
                    | ImportKind::ReexportNamed
            );
            if spec == "next"
                || spec.starts_with("next/")
                || spec == "server-only"
                || spec == "client-only"
                || spec == "cloudflare:workers"
            {
                continue;
            }
            if spec.starts_with("cloudflare:") || krate_frontend::resolve::is_node_builtin(spec) {
                if statement {
                    externals.insert(spec.to_string());
                }
                continue;
            }
            let mut target = String::new();
            if !spec.starts_with('.') && !spec.starts_with('/') {
                target = aliases
                    .candidates(spec)
                    .0
                    .iter()
                    .find_map(|cand| probe_file(&fp::join(&[root, cand])))
                    .unwrap_or_default();
            }
            if target.is_empty() {
                target = resolver.resolve_for_node(&path, spec);
            }
            if target.is_empty() {
                return None;
            }
            queue.push_back(target);
        }
    }
    Some((files, externals))
}

/// A module file at base: itself, with a script extension, or its index.
fn probe_file(base: &str) -> Option<String> {
    const EXTS: [&str; 8] = [".tsx", ".ts", ".jsx", ".js", ".mjs", ".cjs", ".mts", ".cts"];
    let is_file = |p: &str| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false);
    if is_file(base) {
        return Some(base.to_string());
    }
    EXTS.iter()
        .map(|e| format!("{base}{e}"))
        .chain(EXTS.iter().map(|e| format!("{base}/index{e}")))
        .find(|p| is_file(p))
}

/// The ledger APIs a module references as unguarded globals with status
/// not-supported.
pub(crate) fn unsupported_globals(path: &str, src: &str) -> Vec<String> {
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, source_type(path)).parse();
    if ret.diagnostics.has_errors() {
        return Vec::new();
    }
    let semantic = SemanticBuilder::new().build(&ret.program).semantic;
    let mut w = CompatWalker {
        semantic: &semantic,
        guards: HashMap::new(),
        seen: HashSet::new(),
        out: Vec::new(),
    };
    w.visit_program(&ret.program);
    w.out
}

struct CompatWalker<'s, 'a> {
    semantic: &'s Semantic<'a>,
    /// Enclosing feature checks per global name.
    guards: HashMap<String, usize>,
    seen: HashSet<(String, bool)>,
    out: Vec<String>,
}

/// `a.b["c"].d` (or an optional chain of it) as segments when rooted at an
/// identifier with static keys.
fn member_chain<'b, 'a>(
    e: &'b Expression<'a>,
) -> Option<(Vec<String>, &'b IdentifierReference<'a>)> {
    match e {
        Expression::Identifier(id) => Some((vec![id.name.as_str().to_string()], id)),
        Expression::ChainExpression(c) => member_chain_of(c.expression.as_member_expression()?),
        _ => member_chain_of(e.as_member_expression()?),
    }
}

fn member_chain_of<'b, 'a>(
    m: &'b MemberExpression<'a>,
) -> Option<(Vec<String>, &'b IdentifierReference<'a>)> {
    let (object, key) = match m {
        MemberExpression::StaticMemberExpression(s) => {
            (&s.object, s.property.name.as_str().to_string())
        }
        MemberExpression::ComputedMemberExpression(c) => {
            let Expression::StringLiteral(s) = &c.expression else {
                return None;
            };
            (&c.object, jss(s.value))
        }
        MemberExpression::PrivateFieldExpression(_) => return None,
    };
    let (mut segs, root) = member_chain(object)?;
    segs.push(key);
    Some((segs, root))
}

impl<'s, 'a> CompatWalker<'s, 'a> {
    /// Whether the identifier resolves to a binding (not a global).
    fn bound(&self, id: &IdentifierReference<'_>) -> bool {
        id.reference_id
            .get()
            .and_then(|r| self.semantic.scoping().get_reference(r).symbol_id())
            .is_some()
    }

    fn global_alias(&self, id: &IdentifierReference<'_>) -> bool {
        matches!(id.name.as_str(), "globalThis" | "self") && !self.bound(id)
    }

    fn reference(&mut self, segs: &[String], root: &IdentifierReference<'_>, typeof_operand: bool) {
        if segs.is_empty() || self.bound(root) {
            return;
        }
        let mut segs = segs;
        if (segs[0] == "globalThis" || segs[0] == "self") && segs.len() > 1 {
            if segs[0] == "self" {
                self.matches(&["self".to_string()], typeof_operand);
            }
            segs = &segs[1..];
        }
        self.matches(segs, typeof_operand);
    }

    fn matches(&mut self, segs: &[String], typeof_operand: bool) {
        for k in (1..=segs.len()).rev() {
            let api = segs[..k].join(".");
            let Some(status) = LEDGER.get(&api) else {
                continue;
            };
            let guarded = typeof_operand || self.guards.get(&segs[0]).copied().unwrap_or(0) > 0;
            if !self.seen.insert((api.clone(), guarded)) {
                return;
            }
            if status == "not-supported" && !guarded && !self.out.contains(&api) {
                self.out.push(api);
            }
            return;
        }
    }

    /// The global names a condition feature-checks.
    fn guard_names(&self, test: &Expression<'_>, out: &mut Vec<String>) {
        match test {
            Expression::UnaryExpression(u) => {
                if u.operator == UnaryOperator::Typeof {
                    if let Some((segs, id)) = member_chain(&u.argument) {
                        out.push(if segs.len() > 1 && self.global_alias(id) {
                            segs[1].clone()
                        } else {
                            segs[0].clone()
                        });
                    }
                    return;
                }
                self.guard_names(&u.argument, out);
            }
            Expression::BinaryExpression(b) => {
                if b.operator == BinaryOperator::In {
                    if let (Expression::StringLiteral(s), Expression::Identifier(id)) =
                        (&b.left, &b.right)
                        && self.global_alias(id)
                    {
                        out.push(jss(s.value));
                    }
                    return;
                }
                self.guard_names(&b.left, out);
                self.guard_names(&b.right, out);
            }
            Expression::LogicalExpression(l) => {
                self.guard_names(&l.left, out);
                self.guard_names(&l.right, out);
            }
            Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_) => {
                if let Some((segs, id)) = member_chain(test)
                    && self.global_alias(id)
                    && segs.len() > 1
                {
                    out.push(segs[1].clone());
                }
            }
            Expression::ParenthesizedExpression(p) => self.guard_names(&p.expression, out),
            Expression::ConditionalExpression(c) => {
                self.guard_names(&c.test, out);
                self.guard_names(&c.consequent, out);
                self.guard_names(&c.alternate, out);
            }
            Expression::CallExpression(c) => {
                for a in &c.arguments {
                    if let Some(e) = a.as_expression() {
                        self.guard_names(e, out);
                    }
                }
            }
            Expression::ChainExpression(_) => {
                if let Some((segs, id)) = member_chain(test)
                    && self.global_alias(id)
                    && segs.len() > 1
                {
                    out.push(segs[1].clone());
                }
            }
            _ => {}
        }
    }

    fn with_guards(&mut self, test: &Expression<'a>, f: impl FnOnce(&mut Self)) {
        let mut names = Vec::new();
        self.guard_names(test, &mut names);
        for n in &names {
            *self.guards.entry(n.clone()).or_default() += 1;
        }
        f(self);
        for n in &names {
            if let Some(c) = self.guards.get_mut(n) {
                *c -= 1;
            }
        }
    }
}

impl<'s, 'a> Visit<'a> for CompatWalker<'s, 'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.reference(&[it.name.as_str().to_string()], it, false);
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        match it {
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::ChainExpression(_) => {
                if let Some((segs, root)) = member_chain(it)
                    && segs.len() > 1
                {
                    self.reference(&segs, root, false);
                    return;
                }
                walk::walk_expression(self, it);
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Typeof => {
                if let Some((segs, root)) = member_chain(&u.argument) {
                    self.reference(&segs, root, true);
                    return;
                }
                walk::walk_expression(self, it);
            }
            _ => walk::walk_expression(self, it),
        }
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        self.with_guards(&it.left, |w| walk::walk_logical_expression(w, it));
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.with_guards(&it.test, |w| walk::walk_conditional_expression(w, it));
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.with_guards(&it.test, |w| walk::walk_if_statement(w, it));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.with_guards(&it.test, |w| walk::walk_while_statement(w, it));
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        walk::walk_function(self, it, flags);
    }
}

fn body_use_server_line(src: &str, body: &FunctionBody<'_>) -> Option<usize> {
    body.directives
        .iter()
        .find(|d| d.directive == "use server")
        .map(|d| 1 + src[..d.span.start as usize].matches('\n').count())
}

/// The line of the first inline "use server" directive (one inside a
/// function body) when the module itself is not "use server".
pub(crate) fn first_inline_use_server_line(src: &str) -> Option<usize> {
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if super::util::parse_failed(&ret) {
        return None;
    }
    if ret
        .program
        .directives
        .iter()
        .any(|d| d.directive == "use server")
    {
        return None;
    }
    struct V<'s> {
        src: &'s str,
        found: Option<usize>,
    }
    impl<'a> Visit<'a> for V<'_> {
        fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
            if self.found.is_some() {
                return;
            }
            if let Some(line) = it
                .body
                .as_ref()
                .and_then(|b| body_use_server_line(self.src, b))
            {
                self.found = Some(line);
                return;
            }
            walk::walk_function(self, it, flags);
        }
        fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
            if self.found.is_some() {
                return;
            }
            if let ArrowFunctionBody::FunctionBody(b) = &it.body
                && let Some(line) = body_use_server_line(self.src, b)
            {
                self.found = Some(line);
                return;
            }
            walk::walk_arrow_function_expression(self, it);
        }
    }
    let mut v = V { src, found: None };
    v.visit_program(&ret.program);
    v.found
}
