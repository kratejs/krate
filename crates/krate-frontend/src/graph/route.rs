//! Route and page exports, read the way Go reads them.
//!
//! AST readers: build/rendermode.go parsePageConfig, parseRevalidateExport,
//! parseDynamicExport, constNumber and explicitRenderMode;
//! build/servercomponents.go pageRevalidateExport; build/apimaxduration.go
//! apiMaxDurationFromProgram; build/generatestaticparams.go
//! hasGenerateStaticParams; bundler/envdiag.go isBuildTimeEnvExport.
//! Text readers (regexes over the source): build/generatestaticparams.go
//! gspExportRe, build/staticroutes.go, build/metadatachain.go,
//! build/metaliteral.go mayExportMetadata, build/metadataroutes_dynamic.go.

use std::sync::LazyLock;

use oxc_ast::ast::*;
use regex::bytes::Regex;
use serde::Serialize;

use super::directives::{line_of, unwrap_expr};
use super::imports::is_typescript_path;
use super::util::{js_str, jss};

/// Go's RenderMode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderMode {
    Ssg,
    Ssr,
    Isr,
    Streaming,
}

impl RenderMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RenderMode::Ssg => "ssg",
            RenderMode::Ssr => "ssr",
            RenderMode::Isr => "isr",
            RenderMode::Streaming => "streaming",
        }
    }
}

/// The fallback ISR window when a page opts in without `revalidate`.
pub const DEFAULT_ISR_REVALIDATE: i64 = 60;
/// The cap on `export const maxDuration`.
pub const MAX_API_DURATION_SECONDS: i64 = 3600;

/// An unsupported page config value (Go's pageConfigIssue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigIssue {
    pub line: usize,
    pub message: String,
    pub hint: String,
}

/// Go's pageConfig: `export const config = {...}` merged with the sibling
/// segment exports.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageConfig {
    pub streaming: bool,
    pub ssr: bool,
    pub isr: bool,
    pub revalidate: i64,
    pub lang: String,
    pub dynamic_params: Option<bool>,
    pub has_revalidate_export: bool,
    pub revalidate_export: i64,
    pub revalidate_forever: bool,
    pub dynamic: String,
    pub issues: Vec<ConfigIssue>,
}

/// A statically known export value. Anything else is `Dynamic`; nothing is
/// evaluated.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum StaticValue {
    Bool(bool),
    /// The literal as Go's front end spells it (see `number_text`).
    Number(String),
    String(String),
    Null,
    Array(Vec<StaticValue>),
    Object(Vec<(String, StaticValue)>),
    Function,
    Dynamic,
}

/// One recognized route export.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteExport {
    pub name: String,
    pub line: usize,
    pub value: StaticValue,
}

/// Every export name Go's route code recognizes.
pub const ROUTE_EXPORT_NAMES: [&str; 16] = [
    "config",
    "revalidate",
    "dynamic",
    "dynamicParams",
    "runtime",
    "fetchCache",
    "preferredRegion",
    "maxDuration",
    "lang",
    "generateStaticParams",
    "metadata",
    "generateMetadata",
    "viewport",
    "generateViewport",
    "generateSitemaps",
    "experimental_ppr",
];

/// Route exports with their static values and Go's readings of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteExports {
    /// Recognized exports (see ROUTE_EXPORT_NAMES) in source order.
    pub exports: Vec<RouteExport>,
    pub page_config: PageConfig,
    /// explicitRenderMode: mode, revalidate seconds, whether the page states it.
    pub render_mode: (RenderMode, i64, bool),
    /// pageRevalidateExport.
    pub page_revalidate: i64,
    /// apiMaxDurationFromProgram: seconds and warning messages.
    pub max_duration: (i64, Vec<String>),
    pub has_generate_static_params: bool,
    /// Statements that are build-time env exports (isBuildTimeEnvExport).
    pub build_time_env_exports: usize,
}

/// The number literal text Go's parser keeps: in TypeScript, underscores are
/// dropped and 0x/0o/0b integers up to 2^53 become decimal (plainNumber).
pub fn number_text(raw: &str, typescript: bool) -> String {
    if !typescript {
        return raw.to_string();
    }
    let v = raw.replace('_', "");
    let b = v.as_bytes();
    if b.len() < 3 || b[0] != b'0' || v.ends_with('n') {
        return v;
    }
    let base = match b[1] {
        b'x' | b'X' => 16,
        b'o' | b'O' => 8,
        b'b' | b'B' => 2,
        _ => return v,
    };
    match u64::from_str_radix(&v[2..], base) {
        Ok(n) if n <= 1 << 53 => n.to_string(),
        _ => v,
    }
}

/// strconv.Atoi on a literal.
fn go_atoi(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// strconv.ParseFloat(s, 64) on a JS number literal.
fn go_parse_float(s: &str) -> Option<f64> {
    let lower = s.to_ascii_lowercase();
    if lower.contains('_')
        || lower.starts_with("0x")
        || lower.contains("inf")
        || lower.contains("nan")
    {
        return None;
    }
    let f: f64 = s.parse().ok()?;
    if f.is_infinite() { None } else { Some(f) }
}

/// fmt's %v for a float64.
pub fn go_format_float(f: f64) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let e = format!("{f:e}");
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if !(-4..21).contains(&exp) {
        let exp_s = if exp < 0 {
            format!("-{:02}", -exp)
        } else {
            format!("+{exp:02}")
        };
        return format!("{mant}e{exp_s}");
    }
    format!("{f}")
}

struct Ctx<'s> {
    source: &'s str,
    typescript: bool,
}

impl Ctx<'_> {
    fn num_lit(&self, e: &Expression<'_>) -> Option<String> {
        match unwrap_expr(e) {
            Expression::NumericLiteral(n) => {
                let raw = n
                    .raw
                    .as_ref()
                    .map(|r| r.as_str().to_string())
                    .unwrap_or_else(|| n.value.to_string());
                Some(number_text(&raw, self.typescript))
            }
            _ => None,
        }
    }

    /// constNumber: literals combined with + - * / and parentheses.
    fn const_number(&self, e: &Expression<'_>) -> Option<f64> {
        match unwrap_expr(e) {
            Expression::NumericLiteral(_) => go_parse_float(&self.num_lit(e)?),
            Expression::BinaryExpression(b) => {
                let l = self.const_number(&b.left)?;
                let r = self.const_number(&b.right)?;
                match b.operator {
                    BinaryOperator::Addition => Some(l + r),
                    BinaryOperator::Subtraction => Some(l - r),
                    BinaryOperator::Multiplication => Some(l * r),
                    BinaryOperator::Division if r != 0.0 => Some(l / r),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn line(&self, off: u32) -> usize {
        line_of(self.source, off)
    }
}

fn bool_literal(e: &Expression<'_>) -> Option<bool> {
    match unwrap_expr(e) {
        Expression::BooleanLiteral(b) => Some(b.value),
        _ => None,
    }
}

fn string_literal<'b>(e: &'b Expression<'_>) -> Option<&'b str> {
    match unwrap_expr(e) {
        Expression::StringLiteral(s) => Some(js_str(s.value)),
        _ => None,
    }
}

/// A literal expression Go represents as `*ast.Literal`, with its value text.
fn literal_text(ctx: &Ctx<'_>, e: &Expression<'_>) -> Option<String> {
    match unwrap_expr(e) {
        Expression::StringLiteral(s) => Some(jss(s.value)),
        Expression::NumericLiteral(_) => ctx.num_lit(e),
        Expression::BooleanLiteral(b) => Some(b.value.to_string()),
        Expression::NullLiteral(_) => Some("null".into()),
        _ => None,
    }
}

/// The key Go's ObjectProp carries: an identifier, a string, or a computed
/// string literal.
fn prop_key(p: &ObjectProperty<'_>) -> String {
    match &p.key {
        PropertyKey::StaticIdentifier(id) => id.name.to_string(),
        PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => jss(s.value),
        PropertyKey::StaticNumericLiteral(n) => {
            n.raw.as_ref().map(|r| r.to_string()).unwrap_or_default()
        }
        k => match k.as_expression().map(unwrap_expr) {
            Some(Expression::StringLiteral(s)) => jss(s.value),
            _ => String::new(),
        },
    }
}

/// The exported variable declarations of a statement (`export const ...`).
fn exported_vars<'b, 'a>(stmt: &'b Statement<'a>) -> Option<&'b VariableDeclaration<'a>> {
    match stmt {
        Statement::ExportDeclaration(d) => match &d.declaration {
            Declaration::VariableDeclaration(v) if !v.declare => Some(v),
            _ => None,
        },
        _ => None,
    }
}

fn decl_name<'b>(d: &'b VariableDeclarator<'_>) -> Option<&'b str> {
    match &d.id {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

fn parse_revalidate_export(
    ctx: &Ctx<'_>,
    cfg: &mut PageConfig,
    init: &Expression<'_>,
    line: usize,
) {
    if let Some(b) = bool_literal(init) {
        if b {
            cfg.issues.push(ConfigIssue {
                line,
                message: "`export const revalidate = true` is not a valid revalidate value".into(),
                hint: "use a number of seconds (ISR), 0 (render per request) or false (cache indefinitely)".into(),
            });
            return;
        }
        cfg.has_revalidate_export = true;
        cfg.revalidate_forever = true;
        return;
    }
    if let Expression::Identifier(id) = unwrap_expr(init)
        && id.name == "Infinity"
    {
        cfg.has_revalidate_export = true;
        cfg.revalidate_forever = true;
        return;
    }
    match ctx.const_number(init) {
        Some(n) if n >= 0.0 => {
            cfg.has_revalidate_export = true;
            cfg.revalidate_export = n as i64;
        }
        _ => cfg.issues.push(ConfigIssue {
            line,
            message: "`export const revalidate` must be a constant number of seconds or false; the value is ignored and the page renders statically".into(),
            hint: "write a literal such as `export const revalidate = 60`, `0` for per-request rendering, or `false` to cache indefinitely".into(),
        }),
    }
}

fn parse_dynamic_export(ctx: &Ctx<'_>, cfg: &mut PageConfig, init: &Expression<'_>, line: usize) {
    if let Some(v) = string_literal(init)
        && matches!(v, "auto" | "force-dynamic" | "force-static" | "error")
    {
        cfg.dynamic = v.to_string();
        return;
    }
    let val = match literal_text(ctx, init) {
        Some(t) => krate_config::json::go_quote(&t),
        None => "a non-literal value".into(),
    };
    cfg.issues.push(ConfigIssue {
        line,
        message: format!("`export const dynamic` has unsupported {val}; it is ignored"),
        hint: r#"use "auto", "force-dynamic" (render per request), "force-static" or "error" (static)"#.into(),
    });
}

fn page_config_with(ctx: &Ctx<'_>, program: &Program<'_>) -> PageConfig {
    let mut cfg = PageConfig::default();
    for stmt in &program.body {
        // `generateStaticParams.dynamicParams = false`.
        if let Statement::ExpressionStatement(es) = stmt
            && let Expression::AssignmentExpression(a) = unwrap_expr(&es.expression)
            && a.operator == AssignmentOperator::Assign
            && let AssignmentTarget::StaticMemberExpression(m) = &a.left
            && m.property.name == "dynamicParams"
            && let Expression::Identifier(obj) = &m.object
            && obj.name == "generateStaticParams"
            && let Some(b) = bool_literal(&a.right)
        {
            cfg.dynamic_params = Some(b);
        }
        let Some(vs) = exported_vars(stmt) else {
            continue;
        };
        let line = ctx.line(stmt_span_start(stmt));
        for d in &vs.declarations {
            let (Some(name), Some(init)) = (decl_name(d), d.init.as_ref()) else {
                continue;
            };
            match name {
                "dynamicParams" => {
                    if let Some(b) = bool_literal(init) {
                        cfg.dynamic_params = Some(b);
                    }
                }
                "lang" => {
                    if let Some(s) = string_literal(init) {
                        cfg.lang = s.to_string();
                    }
                }
                "revalidate" => parse_revalidate_export(ctx, &mut cfg, init, line),
                "dynamic" => parse_dynamic_export(ctx, &mut cfg, init, line),
                _ => {}
            }
        }
        for d in &vs.declarations {
            if decl_name(d) != Some("config") {
                continue;
            }
            let Some(Expression::ObjectExpression(obj)) = d.init.as_ref().map(unwrap_expr) else {
                continue;
            };
            for p in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    continue;
                };
                let is_true = || bool_literal(&p.value) == Some(true);
                match prop_key(p).as_str() {
                    "streaming" => cfg.streaming = is_true(),
                    "ssr" => cfg.ssr = is_true(),
                    "isr" => cfg.isr = is_true(),
                    "revalidate" => {
                        if let Some(n) = ctx.num_lit(&p.value).as_deref().and_then(go_atoi) {
                            cfg.revalidate = n;
                        }
                    }
                    "dynamicParams" => {
                        if let Some(b) = bool_literal(&p.value) {
                            cfg.dynamic_params = Some(b);
                        }
                    }
                    "lang" => {
                        if let Some(s) = string_literal(&p.value) {
                            cfg.lang = s.to_string();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    cfg
}

fn stmt_span_start(s: &Statement<'_>) -> u32 {
    use oxc_span::GetSpan;
    s.span().start
}

/// Go's parsePageConfig.
pub fn page_config(program: &Program<'_>, source: &str, path: &str) -> PageConfig {
    let ctx = Ctx {
        source,
        typescript: is_typescript_path(path),
    };
    page_config_with(&ctx, program)
}

/// Go's explicitRenderMode.
pub fn explicit_render_mode(cfg: &PageConfig) -> (RenderMode, i64, bool) {
    if cfg.isr {
        let r = if cfg.revalidate <= 0 {
            DEFAULT_ISR_REVALIDATE
        } else {
            cfg.revalidate
        };
        return (RenderMode::Isr, r, true);
    }
    if cfg.ssr {
        return (RenderMode::Ssr, 0, true);
    }
    if cfg.streaming {
        return (RenderMode::Streaming, 0, true);
    }
    if cfg.dynamic == "force-dynamic" {
        return (RenderMode::Ssr, 0, true);
    }
    let pinned_static = cfg.dynamic == "force-static" || cfg.dynamic == "error";
    if cfg.has_revalidate_export {
        if cfg.revalidate_forever {
            return (RenderMode::Ssg, 0, true);
        }
        if cfg.revalidate_export == 0 {
            if pinned_static {
                return (RenderMode::Ssg, 0, true);
            }
            return (RenderMode::Ssr, 0, true);
        }
        return (RenderMode::Isr, cfg.revalidate_export, true);
    }
    if pinned_static {
        return (RenderMode::Ssg, 0, true);
    }
    (RenderMode::Ssg, 0, false)
}

fn page_revalidate_with(ctx: &Ctx<'_>, program: &Program<'_>) -> i64 {
    for stmt in &program.body {
        let Some(vs) = exported_vars(stmt) else {
            continue;
        };
        for d in &vs.declarations {
            if decl_name(d) != Some("revalidate") {
                continue;
            }
            if let Some(n) = d
                .init
                .as_ref()
                .and_then(|i| ctx.num_lit(i))
                .as_deref()
                .and_then(go_atoi)
                && n > 0
            {
                return n;
            }
        }
    }
    0
}

/// Go's pageRevalidateExport: a positive integer literal, else 0.
pub fn page_revalidate_export(program: &Program<'_>, source: &str, path: &str) -> i64 {
    let ctx = Ctx {
        source,
        typescript: is_typescript_path(path),
    };
    page_revalidate_with(&ctx, program)
}

fn max_duration_with(ctx: &Ctx<'_>, program: &Program<'_>) -> (i64, Vec<String>) {
    for stmt in &program.body {
        let Some(vs) = exported_vars(stmt) else {
            continue;
        };
        for d in &vs.declarations {
            let (Some("maxDuration"), Some(init)) = (decl_name(d), d.init.as_ref()) else {
                continue;
            };
            let Some(n) = ctx.const_number(init) else {
                return (0, vec!["`export const maxDuration` must be a constant, positive whole number of seconds; the value is ignored and the default API timeout applies".into()]);
            };
            if n <= 0.0 || n != n.trunc() || n.is_infinite() {
                return (
                    0,
                    vec![format!(
                        "`export const maxDuration` must be a positive whole number of seconds, got {}; the value is ignored and the default API timeout applies",
                        go_format_float(n)
                    )],
                );
            }
            if n > MAX_API_DURATION_SECONDS as f64 {
                return (
                    MAX_API_DURATION_SECONDS,
                    vec![format!(
                        "`export const maxDuration` of {} seconds is above the supported maximum; it is capped at {MAX_API_DURATION_SECONDS}",
                        go_format_float(n)
                    )],
                );
            }
            return (n as i64, Vec::new());
        }
    }
    (0, Vec::new())
}

/// Go's apiMaxDurationFromProgram: seconds and warning messages.
pub fn api_max_duration(program: &Program<'_>, source: &str, path: &str) -> (i64, Vec<String>) {
    let ctx = Ctx {
        source,
        typescript: is_typescript_path(path),
    };
    max_duration_with(&ctx, program)
}

/// Go's hasGenerateStaticParams.
pub fn has_generate_static_params(program: &Program<'_>) -> bool {
    let exports_name = |specifiers: &[oxc_ast::ast::ExportSpecifier<'_>]| {
        specifiers
            .iter()
            .any(|s| s.exported.name() == "generateStaticParams" && !s.export_kind.is_type())
    };
    program.body.iter().any(|stmt| match stmt {
        Statement::ExportDeclaration(d) => match &d.declaration {
            Declaration::FunctionDeclaration(f) => {
                f.id.as_ref()
                    .is_some_and(|i| i.name == "generateStaticParams")
            }
            Declaration::VariableDeclaration(v) => v
                .declarations
                .iter()
                .any(|d| decl_name(d) == Some("generateStaticParams")),
            _ => false,
        },
        Statement::ExportDefaultDeclaration(d) => matches!(
            &d.declaration,
            ExportDefaultDeclarationKind::FunctionDeclaration(f)
                if f.id.as_ref().is_some_and(|i| i.name == "generateStaticParams")
        ),
        // Declared apart from its export, or in another module.
        Statement::ExportNamedDeclaration(d) => exports_name(&d.specifiers),
        Statement::ExportFromDeclaration(d) => exports_name(&d.specifiers),
        _ => false,
    })
}

/// Go's isBuildTimeEnvExport: `export` of generateStaticParams or
/// generateMetadata (and nothing else in the same declaration).
pub fn is_build_time_env_export(stmt: &Statement<'_>) -> bool {
    let Statement::ExportDeclaration(d) = stmt else {
        return false;
    };
    let is_name = |n: &str| n == "generateStaticParams" || n == "generateMetadata";
    match &d.declaration {
        Declaration::FunctionDeclaration(f) => f.id.as_ref().is_some_and(|i| is_name(&i.name)),
        Declaration::VariableDeclaration(v) => {
            !v.declarations.is_empty()
                && v.declarations
                    .iter()
                    .all(|d| decl_name(d).is_some_and(is_name))
        }
        _ => false,
    }
}

fn static_value(ctx: &Ctx<'_>, e: &Expression<'_>) -> StaticValue {
    match unwrap_expr(e) {
        Expression::BooleanLiteral(b) => StaticValue::Bool(b.value),
        Expression::NumericLiteral(_) => StaticValue::Number(ctx.num_lit(e).unwrap_or_default()),
        Expression::StringLiteral(s) => StaticValue::String(jss(s.value)),
        Expression::NullLiteral(_) => StaticValue::Null,
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            match t.quasis.first().and_then(|q| q.value.cooked.as_ref()) {
                Some(c) => StaticValue::String(jss(*c)),
                None => StaticValue::Dynamic,
            }
        }
        Expression::ArrayExpression(a) => {
            let mut out = Vec::new();
            for el in &a.elements {
                match el.as_expression() {
                    Some(x) => out.push(static_value(ctx, x)),
                    None => return StaticValue::Dynamic,
                }
            }
            StaticValue::Array(out)
        }
        Expression::ObjectExpression(o) => {
            let mut out = Vec::new();
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return StaticValue::Dynamic;
                };
                let key = prop_key(p);
                if key.is_empty() {
                    return StaticValue::Dynamic;
                }
                out.push((key, static_value(ctx, &p.value)));
            }
            StaticValue::Object(out)
        }
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            StaticValue::Function
        }
        _ => StaticValue::Dynamic,
    }
}

/// Recognized route exports in source order. `export { a as b }` lists are
/// recorded as Dynamic: their values are not followed.
fn route_export_values(ctx: &Ctx<'_>, program: &Program<'_>) -> Vec<RouteExport> {
    let mut out = Vec::new();
    let known = |n: &str| ROUTE_EXPORT_NAMES.contains(&n);
    for stmt in &program.body {
        // Only map offsets for recognized route exports, not every declaration.
        let line = || ctx.line(stmt_span_start(stmt));
        match stmt {
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::VariableDeclaration(v) if !v.declare => {
                    for decl in &v.declarations {
                        if let Some(name) = decl_name(decl)
                            && known(name)
                        {
                            let value = decl
                                .init
                                .as_ref()
                                .map(|i| static_value(ctx, i))
                                .unwrap_or(StaticValue::Dynamic);
                            out.push(RouteExport {
                                name: name.to_string(),
                                line: line(),
                                value,
                            });
                        }
                    }
                }
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id
                        && known(&id.name)
                    {
                        out.push(RouteExport {
                            name: id.name.to_string(),
                            line: line(),
                            value: StaticValue::Function,
                        });
                    }
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(d) if !d.export_kind.is_type() => {
                for s in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    let name = s.exported.name();
                    if known(&name) {
                        out.push(RouteExport {
                            name: name.to_string(),
                            line: line(),
                            value: StaticValue::Dynamic,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Route exports of a page or route module, read as Go reads them.
pub fn route_exports(program: &Program<'_>, source: &str, path: &str) -> RouteExports {
    let ctx = Ctx {
        source,
        typescript: is_typescript_path(path),
    };
    let page_config = page_config_with(&ctx, program);
    RouteExports {
        exports: route_export_values(&ctx, program),
        render_mode: explicit_render_mode(&page_config),
        page_config,
        page_revalidate: page_revalidate_with(&ctx, program),
        max_duration: max_duration_with(&ctx, program),
        has_generate_static_params: has_generate_static_params(program),
        build_time_env_exports: program
            .body
            .iter()
            .filter(|s| is_build_time_env_export(s))
            .count(),
    }
}

// Text-level readers. Go's `\s` is [\t\n\f\r ] and `\b` is ASCII.

fn re(p: &str) -> Regex {
    let p = p.replace(r"\s", r"[\t\n\x0C\r ]");
    Regex::new(&format!("(?-u){p}")).unwrap()
}

static GSP_EXPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?m)^\s*export\s+(?:(?:async\s+)?function\s*\*?\s*|(?:const|let|var)\s+)generateStaticParams\b",
    )
});
static GSP_ANY_EXPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?m)^\s*export\s+(?:async\s+)?(?:function\s*\*?|const|let|var)\s+generateStaticParams\b")
});
static METADATA_EXPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?m)^\s*export\s+(?:const|let|var)\s+(?:metadata|viewport)\b"));
static GENERATE_METADATA_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?m)^\s*export\s+(?:async\s+)?function\s*\*?\s*generateMetadata\b|^\s*export\s+(?:const|let|var)\s+generateMetadata\b",
    )
});
static METADATA_LIST_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?m)^\s*export\s*\{[^}]*\b(metadata|generateMetadata)\b[^}]*\}"));
static METADATA_WORD_RE: LazyLock<Regex> = LazyLock::new(|| re(r"\b(metadata|generateMetadata)\b"));
static METADATA_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(metadata|viewport|generateMetadata)\b|\bexport\s*\*"));
static ROUTE_HANDLER_METHOD_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?m)^\s*export\s+(?:(?:async\s+)?function\s*\*?|const|let|var)\s+(?:GET|HEAD|POST|PUT|PATCH|DELETE|OPTIONS)\b|^\s*export\s*\{[^}]*\b(?:GET|HEAD|POST|PUT|PATCH|DELETE|OPTIONS)\b[^}]*\}",
    )
});
static NON_GET_METHOD_EXPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?m)^\s*export\s+(?:(?:async\s+)?function\s*\*?|const|let|var)\s+(?:POST|PUT|PATCH|DELETE|OPTIONS)\b|^\s*export\s*\{[^}]*\b(?:POST|PUT|PATCH|DELETE|OPTIONS)\b[^}]*\}",
    )
});
static DEFAULT_EXPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?m)^\s*export\s+default\b|^\s*export\s*\{[^}]*\bas\s+default\b"));
static DYNAMIC_EXPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?m)^\s*export\s+const\s+dynamic\s*(?::[^=]+)?=\s*['"]([a-z-]+)['"]"#));
static REVALIDATE_EXPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?m)^\s*export\s+const\s+revalidate\s*(?::[^=]+)?=\s*(false|Infinity|[0-9][0-9_*+\s]*)\s*;?\s*$",
    )
});
static GENERATE_SITEMAPS_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"export\s+(?:async\s+)?function\s+generateSitemaps\b|export\s+const\s+generateSitemaps\b")
});

fn capture(r: &Regex, src: &str) -> Option<String> {
    r.captures(src.as_bytes())
        .and_then(|c| c.get(1))
        .map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())
}

/// gspExportRe (build/generatestaticparams.go).
pub fn gsp_export_text(src: &str) -> bool {
    GSP_EXPORT_RE.is_match(src.as_bytes())
}

/// gspAnyExportRe (build/staticroutes.go).
pub fn gsp_any_export_text(src: &str) -> bool {
    GSP_ANY_EXPORT_RE.is_match(src.as_bytes())
}

/// metadataExportRe: `export const metadata` or `viewport`.
pub fn metadata_export_text(src: &str) -> bool {
    METADATA_EXPORT_RE.is_match(src.as_bytes())
}

/// generateMetadataRe.
pub fn generate_metadata_text(src: &str) -> bool {
    GENERATE_METADATA_RE.is_match(src.as_bytes())
}

/// Go's moduleMetadataExports: whether a module exports `metadata`, and
/// whether it exports a `generateMetadata` function.
pub fn module_metadata_exports(src: &str) -> (bool, bool) {
    let mut has_meta = metadata_export_text(src);
    let mut has_fn = generate_metadata_text(src);
    for m in METADATA_LIST_RE.find_iter(src.as_bytes()) {
        for w in METADATA_WORD_RE.find_iter(m.as_bytes()) {
            if w.as_bytes() == b"metadata" {
                has_meta = true;
            } else {
                has_fn = true;
            }
        }
    }
    (has_meta, has_fn)
}

/// Go's mayExportMetadata (build/metaliteral.go).
pub fn may_export_metadata(src: &str) -> bool {
    METADATA_NAME_RE.is_match(src.as_bytes())
}

/// routeHandlerMethodRe: an exported HTTP method handler.
pub fn route_handler_method_text(src: &str) -> bool {
    ROUTE_HANDLER_METHOD_RE.is_match(src.as_bytes())
}

/// nonGetMethodExportRe.
pub fn non_get_method_export_text(src: &str) -> bool {
    NON_GET_METHOD_EXPORT_RE.is_match(src.as_bytes())
}

/// defaultExportRe.
pub fn default_export_text(src: &str) -> bool {
    DEFAULT_EXPORT_RE.is_match(src.as_bytes())
}

/// dynamicExportRe: the literal value of `export const dynamic = "..."`.
pub fn dynamic_export_text(src: &str) -> Option<String> {
    capture(&DYNAMIC_EXPORT_RE, src)
}

/// revalidateExportRe: the raw value text of `export const revalidate`.
pub fn revalidate_export_text(src: &str) -> Option<String> {
    capture(&REVALIDATE_EXPORT_RE, src)
}

/// generateSitemapsRe.
pub fn generate_sitemaps_text(src: &str) -> bool {
    GENERATE_SITEMAPS_RE.is_match(src.as_bytes())
}

/// Go's metaRouteSchedule: whether a metadata route runs per request, and
/// its cache window in seconds.
pub fn meta_route_schedule(src: &str) -> (bool, i64) {
    let mode = dynamic_export_text(src).unwrap_or_default();
    if mode == "force-static" || mode == "error" {
        return (false, 0);
    }
    let mut dynamic = false;
    let mut revalidate = 0;
    if let Some(v) = revalidate_export_text(src) {
        let v = v.trim();
        if v != "false" && v != "Infinity" {
            let digits = v.replace('_', "");
            if let Some(n) = go_atoi(digits.trim())
                && n >= 0
            {
                revalidate = n;
                dynamic = true;
            }
        }
    }
    if mode == "force-dynamic" {
        return (true, revalidate);
    }
    (dynamic, revalidate)
}

/// Go's isPagesRouteHandler on a path and its source: a `route.{ts,tsx,js,jsx}`
/// file exporting an HTTP method and no default export.
pub fn is_pages_route_handler(path: &str, src: &str) -> bool {
    let base = crate::resolve::fpath::base(path);
    let ext = crate::resolve::fpath::ext(&base).to_string();
    if !matches!(
        ext.to_ascii_lowercase().as_str(),
        ".ts" | ".tsx" | ".js" | ".jsx"
    ) {
        return false;
    }
    if &base[..base.len() - ext.len()] != "route" {
        return false;
    }
    route_handler_method_text(src) && !default_export_text(src)
}

static STATIC_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?:\bfrom|\bimport)\s*["']([^"'\\\n]+)["']"#));
static DYNAMIC_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r#"\bimport\(\s*["']([^"'\\\n]+)["']\s*\)"#));

/// Go's build/summary.go scriptImports over emitted scripts: the static and
/// dynamic import specifiers a script names.
pub fn script_imports(src: &str) -> (Vec<String>, Vec<String>) {
    let all = |r: &Regex| {
        r.captures_iter(src.as_bytes())
            .filter_map(|c| c.get(1))
            .map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())
            .collect::<Vec<_>>()
    };
    (all(&STATIC_IMPORT_RE), all(&DYNAMIC_IMPORT_RE))
}
