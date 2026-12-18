//! next.config translation on the oxc AST (Go's nextconfig.go,
//! nextconfig_rules.go, nextconfig_output.go, nextconfig_server.go,
//! images.go and nextenvdir.go).

use std::collections::{BTreeMap, HashMap};

use krate_config::json::Json;
use krate_config::model::RouteCondition;
use krate_config::routesource::{self, Kind};
use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, AssignmentTarget,
    ExportDefaultDeclarationKind, Expression, Function, ObjectExpression, ObjectPropertyKind,
    Program, PropertyKey, Statement,
};
use oxc_span::GetSpan;

use super::gojson::{encode, go_quote, string};
use super::jsscan::split_top;
use super::nextconfig_code::{self, CodePiece, PreambleSource};
use super::types::ManualItem;
use super::util::{fp, jss, re};

/// A has/missing condition (routesource.Condition).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Condition {
    pub type_: String,
    pub key: String,
    pub value: String,
}

impl Condition {
    fn json(&self) -> Json {
        let mut o = vec![("type".to_string(), string(&self.type_))];
        if !self.key.is_empty() {
            o.push(("key".into(), string(&self.key)));
        }
        if !self.value.is_empty() {
            o.push(("value".into(), string(&self.value)));
        }
        Json::Object(o)
    }
    fn route(&self) -> RouteCondition {
        RouteCondition {
            type_: self.type_.clone(),
            key: self.key.clone(),
            value: self.value.clone(),
        }
    }
}

fn conds_json(o: &mut Vec<(String, Json)>, has: &[Condition], missing: &[Condition]) {
    if !has.is_empty() {
        o.push((
            "has".into(),
            Json::Array(has.iter().map(Condition::json).collect()),
        ));
    }
    if !missing.is_empty() {
        o.push((
            "missing".into(),
            Json::Array(missing.iter().map(Condition::json).collect()),
        ));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NextRedirect {
    pub source: String,
    pub destination: String,
    pub status_code: i64,
    pub has: Vec<Condition>,
    pub missing: Vec<Condition>,
}

impl NextRedirect {
    pub(crate) fn json(&self) -> Json {
        let mut o = vec![
            ("source".to_string(), string(&self.source)),
            ("destination".into(), string(&self.destination)),
        ];
        if self.status_code != 0 {
            o.push(("statusCode".into(), Json::int(self.status_code)));
        }
        conds_json(&mut o, &self.has, &self.missing);
        Json::Object(o)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NextRewrite {
    pub source: String,
    pub destination: String,
    pub has: Vec<Condition>,
    pub missing: Vec<Condition>,
}

impl NextRewrite {
    pub(crate) fn json(&self) -> Json {
        let mut o = vec![
            ("source".to_string(), string(&self.source)),
            ("destination".into(), string(&self.destination)),
        ];
        conds_json(&mut o, &self.has, &self.missing);
        Json::Object(o)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct NextHeaderRule {
    pub source: String,
    pub headers: BTreeMap<String, String>,
    pub has: Vec<Condition>,
    pub missing: Vec<Condition>,
    /// Set instead of the fields above when the rule is computed.
    pub code: Option<CodePiece>,
}

impl NextHeaderRule {
    pub(crate) fn json(&self) -> Json {
        let mut o = vec![
            ("source".to_string(), string(&self.source)),
            (
                "headers".into(),
                Json::Object(
                    self.headers
                        .iter()
                        .map(|(k, v)| (k.clone(), string(v)))
                        .collect(),
                ),
            ),
        ];
        conds_json(&mut o, &self.has, &self.missing);
        Json::Object(o)
    }
}

/// A redirect whose source or condition regex cannot run in the matcher; it
/// is written into the middleware instead.
#[derive(Clone, Debug, Default)]
pub(crate) struct MiddlewareRedirect {
    pub index: usize,
    pub source: String,
    pub destination: String,
    pub status: i64,
    pub has: Vec<Condition>,
    pub missing: Vec<Condition>,
}

/// What next.config translates to.
#[derive(Clone, Debug, Default)]
pub(crate) struct NextConfigData {
    pub base_path: String,
    pub redirects: Vec<NextRedirect>,
    pub rewrites: Vec<NextRewrite>,
    pub headers: Vec<NextHeaderRule>,
    /// Go's Images map: keys sorted when written.
    pub images: BTreeMap<String, Json>,
    pub env: BTreeMap<String, String>,
    pub site: BTreeMap<String, Json>,
    pub head: Vec<String>,
    pub server_external_packages: Vec<String>,
    pub output_file_tracing_includes: BTreeMap<String, Vec<String>>,
    pub middleware_runtime: String,
    pub trailing_slash: String,
    pub env_dir: String,
    pub env_prefix: Vec<String>,
    pub middleware_redirects: Vec<MiddlewareRedirect>,
    pub deploy_target: String,
    pub output: String,
    pub output_file_tracing_root: String,
    pub tracing_depth: usize,
    pub tracing_rel: String,
    pub tailwind: bool,
    pub no_compress: bool,
    pub view_transition: bool,
    pub preamble: Option<PreambleSource>,
    pub image_code: Vec<CodePiece>,
    /// Static remotePatterns entries (Go keeps them in Images too).
    pub remote_patterns: Vec<BTreeMap<String, String>>,
}

/// Everything read_next_config could not translate.
#[derive(Clone, Debug, Default)]
pub(crate) struct NextConfigNotes {
    pub warnings: Vec<String>,
    pub skipped: Vec<String>,
    pub manual: Vec<ManualItem>,
    pub info: Vec<String>,
}

re!(PLUGIN_CHAIN, r"\.reduce\s*\(");
re!(
    NEXT_CONFIG_WRAPPER,
    r"(?m)(?:export\s+default|module\.exports\s*=)\s*[A-Za-z_$][\w$]*(?:\.[\w$]+)*\s*\("
);
re!(LOAD_ENV_CONFIG_CALL, r"\bloadEnvConfig\s*\(");

/// What the redirect/rewrite/header readers share.
pub(crate) struct RuleCtx<'s, 'a> {
    pub file: String,
    pub dir: String,
    pub src: &'s str,
    pub prog: &'s Program<'a>,
    pub pre: Option<PreambleSource>,
    pub headers_lost: bool,
    pub fallbacks: Vec<MiddlewareRedirect>,
}

/// Extracts static redirects/rewrites/headers/basePath and the other keys
/// from a next.config file; ok is false when the config as a whole is not a
/// static default export object.
pub(crate) fn read_next_config(path: &str) -> (NextConfigData, NextConfigNotes, bool) {
    let mut out = NextConfigData::default();
    let mut notes = NextConfigNotes::default();
    let file = fp::base(path);
    let src = match std::fs::read(path) {
        Ok(d) => String::from_utf8_lossy(&d).into_owned(),
        Err(e) => {
            notes.warnings = vec![super::go_io_error("open", path, &e)];
            return (out, notes, false);
        }
    };
    if NEXT_CONFIG_WRAPPER.is_match(&src) {
        notes.warnings.push(
            "next.config is wrapped in a function call; plugin wrapper behavior is not migrated"
                .into(),
        );
    }
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, &src, oxc_span::SourceType::ts()).parse();
    let prog = &parsed.program;
    let Some(obj) = default_export_object(prog) else {
        notes
            .warnings
            .push("config is not a static default export object".into());
        return (out, notes, false);
    };
    if PLUGIN_CHAIN.is_match(&src) {
        notes.warnings.push("next.config folds plugins over a base object; only the base object was read and the plugins' own changes are not migrated".into());
    }
    let mut rc = RuleCtx {
        file: file.clone(),
        dir: fp::dir(path),
        src: &src,
        prog,
        pre: None,
        headers_lost: false,
        fallbacks: Vec::new(),
    };
    rc.pre = PreambleSource::new(&src, prog, obj.span.start as usize);
    out.preamble = rc.pre.clone();

    if has_spread_or_computed(obj) {
        notes.manual.push(ManualItem::new(
            &file,
            "next.config spreads or computes keys; the keys it adds were not read",
            "copy the keys that matter (redirects, rewrites, headers, images) into krate.config.ts",
        ));
    }
    if let Some(v) = prop(obj, "basePath") {
        match string_value(v) {
            Some(s) => out.base_path = s,
            None => notes.manual.push(ManualItem::new(
                &file,
                "basePath is computed and was not translated",
                "set basePath in krate.config.ts (see Base path in the config reference)",
            )),
        }
    }
    if let Some(v) = prop(obj, "trailingSlash") {
        match bool_value(v) {
            Some(on) => {
                if on {
                    out.trailing_slash = "always".into();
                }
            }
            None => notes.manual.push(ManualItem::new(&file, "trailingSlash is computed and was not translated", "set trailingSlash in krate.config.ts: \"always\" matches trailingSlash: true, \"never\" matches Next.js' default of false")),
        }
    }
    if let Some(on) = prop(obj, "compress").and_then(bool_value) {
        out.no_compress = !on;
    }
    if let Some(Expression::ObjectExpression(exp)) = prop(obj, "experimental").map(unparen) {
        if prop(exp, "viewTransition").and_then(bool_value) == Some(true) {
            out.view_transition = true;
        }
    }
    if let Some(v) = prop_val(obj, "redirects") {
        let (rules, items, reason) = rc.redirects(v);
        if !reason.is_empty() {
            notes.skipped.push(format!("redirects ({reason})"));
        }
        out.redirects = rules;
        out.middleware_redirects = std::mem::take(&mut rc.fallbacks);
        notes.manual.extend(items);
    }
    if let Some(v) = prop_val(obj, "rewrites") {
        let (rws, items, reason) = match returned_value_of(v) {
            Some(e) => rc.rewrites(e),
            None => (
                vec![],
                vec![],
                "not a static array or beforeFiles/afterFiles/fallback object".into(),
            ),
        };
        if !reason.is_empty() {
            notes.skipped.push(format!("rewrites ({reason})"));
        }
        out.rewrites = rws;
        notes.manual.extend(items);
    }
    if let Some(v) = prop_val(obj, "headers") {
        let (rules, items, reason) = rc.headers(v);
        if !reason.is_empty() {
            notes.skipped.push(format!("headers ({reason})"));
            rc.headers_lost = true;
        }
        out.headers = rules;
        notes.manual.extend(items);
        notes.manual.extend(rc.security_item());
    }
    notes.warnings.extend(duplicate_rule_warnings(&out));
    if let Some(v) = prop(obj, "images") {
        let (images, patterns, warnings, code) = rc.images(v);
        out.images = images;
        out.remote_patterns = patterns;
        out.image_code = code;
        for w in warnings {
            match image_manual_item(&file, &w) {
                Some(item) => notes.manual.push(item),
                None => notes.warnings.push(w),
            }
        }
    }
    if let Some(v) = prop(obj, "env") {
        match static_string_map(v) {
            Some(env) => out.env = env,
            None => notes.manual.push(ManualItem::new(&file, "env is not a static string map and was not translated", "Krate inlines only values whose names start with KRATE_PUBLIC_ (or a prefix in envPrefix) from .env at build time; put the values there (see Environment Variables)")),
        }
    }
    if let Some(loc) = LOAD_ENV_CONFIG_CALL.find(&src) {
        match static_env_dir(&src[loc.end()..]) {
            Some(dir) => out.env_dir = dir,
            None => notes.manual.push(ManualItem::new(&file, "loadEnvConfig(...) is called in next.config with a path that could not be resolved statically; the .env files it loads are not read by Krate", "Krate loads .env, .env.<mode>, .env.local and .env.<mode>.local from the project root only (select the mode with --mode); set envDir in krate.config.ts to the directory that holds them (for example envDir: \"../..\" for a monorepo root), or export the variables in the shell")),
        }
    }
    let skip = server_file_keys(&rc, obj, &mut out, &mut notes);
    translate_other_keys(&file, obj, &mut notes, &skip);
    out.preamble = rc.pre.clone();
    (out, notes, true)
}

/// Strips parentheses and TypeScript wrappers (as, satisfies, <T>, !).
pub(crate) fn unparen<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => unparen(&p.expression),
        _ => e,
    }
}

fn strip_ts<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => strip_ts(&p.expression),
        Expression::TSAsExpression(t) => strip_ts(&t.expression),
        Expression::TSSatisfiesExpression(t) => strip_ts(&t.expression),
        Expression::TSTypeAssertion(t) => strip_ts(&t.expression),
        Expression::TSNonNullExpression(t) => strip_ts(&t.expression),
        _ => e,
    }
}

/// The statements of a function or arrow body (Go's ArrowFn.Body), with an
/// expression body as a returned value.
enum FnBody<'b, 'a> {
    Stmts(&'b [Statement<'a>]),
    Expr(&'b Expression<'a>),
}

fn fn_body<'b, 'a>(e: &'b Expression<'a>) -> Option<(FnBody<'b, 'a>, bool)> {
    match e {
        Expression::ArrowFunctionExpression(a) => match &a.body {
            ArrowFunctionBody::FunctionBody(b) => Some((FnBody::Stmts(&b.statements), false)),
            other => other.as_expression().map(|x| (FnBody::Expr(x), false)),
        },
        Expression::FunctionExpression(f) => function_body(f),
        _ => None,
    }
}

fn function_body<'b, 'a>(f: &'b Function<'a>) -> Option<(FnBody<'b, 'a>, bool)> {
    f.body
        .as_ref()
        .map(|b| (FnBody::Stmts(&b.statements), f.generator))
}

/// A property value: an expression, or an object method (Go's parser gives
/// a method's function as the value).
#[derive(Clone, Copy)]
pub(crate) enum PropVal<'b, 'a> {
    Expr(&'b Expression<'a>),
    Method(&'b Function<'a>),
}

impl<'b, 'a> PropVal<'b, 'a> {
    pub(crate) fn expr(self) -> Option<&'b Expression<'a>> {
        match self {
            PropVal::Expr(e) => Some(e),
            PropVal::Method(_) => None,
        }
    }
}

/// returned_value for a property value; a method that is not a single
/// return statement is None (not static).
pub(crate) fn returned_value_of<'b, 'a>(v: PropVal<'b, 'a>) -> Option<&'b Expression<'a>> {
    match v {
        PropVal::Expr(e) => Some(returned_value(e)),
        PropVal::Method(f) => {
            if f.generator {
                return None;
            }
            let stmts = &f.body.as_ref()?.statements;
            if stmts.len() != 1 {
                return None;
            }
            match &stmts[0] {
                Statement::ReturnStatement(r) => r.argument.as_ref().map(unparen_once),
                _ => None,
            }
        }
    }
}

/// Unwraps `async () => value` and `async function () { return value }`.
pub(crate) fn returned_value<'b, 'a>(v: &'b Expression<'a>) -> &'b Expression<'a> {
    let Some((body, generator)) = fn_body(v) else {
        return v;
    };
    if generator {
        return v;
    }
    match body {
        FnBody::Expr(e) => unparen_once(e),
        FnBody::Stmts(stmts) => {
            if stmts.len() != 1 {
                return v;
            }
            match &stmts[0] {
                Statement::ReturnStatement(r) => match &r.argument {
                    Some(a) => unparen_once(a),
                    None => v,
                },
                _ => v,
            }
        }
    }
}

fn unparen_once<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => &p.expression,
        _ => e,
    }
}

fn default_export_object<'b, 'a>(prog: &'b Program<'a>) -> Option<&'b ObjectExpression<'a>> {
    for stmt in &prog.body {
        match stmt {
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    if let Some(obj) = f
                        .body
                        .as_ref()
                        .and_then(|b| config_return_object(&b.statements, prog))
                    {
                        return Some(obj);
                    }
                }
                ExportDefaultDeclarationKind::ClassDeclaration(_)
                | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                other => {
                    if let Some(e) = other.as_expression() {
                        if let Some(obj) = resolve_config_object(e, prog, &mut Vec::new()) {
                            return Some(obj);
                        }
                    }
                }
            },
            Statement::ExpressionStatement(es) => {
                let Expression::AssignmentExpression(a) = &es.expression else {
                    continue;
                };
                if a.operator != oxc_syntax::operator::AssignmentOperator::Assign
                    || !is_module_exports(&a.left)
                {
                    continue;
                }
                if let Some(obj) = resolve_config_object(&a.right, prog, &mut Vec::new()) {
                    return Some(obj);
                }
            }
            _ => {}
        }
    }
    None
}

/// The initializer of a top-level `const|let|var name = init`.
pub(crate) fn top_level_init<'b, 'a>(
    prog: &'b Program<'a>,
    name: &str,
) -> Option<Option<&'b Expression<'a>>> {
    for stmt in &prog.body {
        let decl = match stmt {
            Statement::VariableDeclaration(v) => v,
            _ => continue,
        };
        for d in &decl.declarations {
            if d.id
                .get_identifier_name()
                .is_some_and(|n| n.as_str() == name)
            {
                return Some(d.init.as_ref());
            }
        }
    }
    None
}

fn resolve_config_object<'b, 'a>(
    e: &'b Expression<'a>,
    prog: &'b Program<'a>,
    seen: &mut Vec<String>,
) -> Option<&'b ObjectExpression<'a>> {
    match e {
        Expression::ObjectExpression(o) => Some(o),
        Expression::ParenthesizedExpression(p) => resolve_config_object(&p.expression, prog, seen),
        Expression::TSAsExpression(t) => resolve_config_object(&t.expression, prog, seen),
        Expression::TSSatisfiesExpression(t) => resolve_config_object(&t.expression, prog, seen),
        Expression::TSTypeAssertion(t) => resolve_config_object(&t.expression, prog, seen),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            match fn_body(e)?.0 {
                FnBody::Expr(x) => resolve_config_object(x, prog, &mut Vec::new()),
                FnBody::Stmts(s) => config_return_object(s, prog),
            }
        }
        Expression::Identifier(id) => {
            let name = id.name.as_str().to_string();
            if seen.contains(&name) {
                return None;
            }
            seen.push(name.clone());
            match top_level_init(prog, &name) {
                Some(Some(init)) => resolve_config_object(init, prog, seen),
                _ => None,
            }
        }
        Expression::CallExpression(c) => {
            if let Some(m) = c.callee.as_member_expression() {
                if c.arguments.len() == 2
                    && m.static_property_name()
                        .is_some_and(|n| n.as_str() == Some("reduce"))
                {
                    return c.arguments[1]
                        .as_expression()
                        .and_then(|a| resolve_config_object(a, prog, seen));
                }
            }
            c.arguments
                .first()?
                .as_expression()
                .and_then(|a| resolve_config_object(a, prog, seen))
        }
        _ => None,
    }
}

fn config_return_object<'b, 'a>(
    body: &'b [Statement<'a>],
    prog: &'b Program<'a>,
) -> Option<&'b ObjectExpression<'a>> {
    for stmt in body {
        if let Statement::ReturnStatement(r) = stmt {
            return resolve_config_object(r.argument.as_ref()?, prog, &mut Vec::new());
        }
    }
    None
}

fn is_module_exports(t: &AssignmentTarget<'_>) -> bool {
    let AssignmentTarget::StaticMemberExpression(m) = t else {
        return false;
    };
    matches!(&m.object, Expression::Identifier(id) if id.name.as_str() == "module")
        && m.property.name.as_str() == "exports"
}

/// The key of a non-computed property as Go's ObjectProp.Key spells it
/// (None for a computed key).
pub(crate) fn key_name(k: &PropertyKey<'_>) -> Option<String> {
    match k {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str().to_string()),
        PropertyKey::StaticStringLiteral(s) => Some(jss(s.value)),
        PropertyKey::StaticNumericLiteral(n) => Some(
            n.raw
                .as_ref()
                .map(|r| r.to_string())
                .unwrap_or_else(|| n.value.to_string()),
        ),
        PropertyKey::StaticBigIntLiteral(n) => n.raw.as_ref().map(|r| r.to_string()),
        _ => None,
    }
}

/// Every (not spread, not computed) property with its key: values and
/// methods.
pub(crate) fn plain_vals<'b, 'a>(
    obj: &'b ObjectExpression<'a>,
) -> impl Iterator<Item = (String, PropVal<'b, 'a>)> {
    obj.properties.iter().filter_map(|p| match p {
        ObjectPropertyKind::ObjectProperty(p) => {
            key_name(&p.key).map(|k| (k, PropVal::Expr(&p.value)))
        }
        ObjectPropertyKind::MethodProperty(m) => {
            key_name(&m.key).map(|k| (k, PropVal::Method(&m.value)))
        }
        ObjectPropertyKind::SpreadProperty(_) => None,
    })
}

/// The (not spread, not computed) value properties with their keys.
pub(crate) fn plain_props<'b, 'a>(
    obj: &'b ObjectExpression<'a>,
) -> impl Iterator<Item = (String, &'b Expression<'a>)> {
    plain_vals(obj).filter_map(|(k, v)| v.expr().map(|e| (k, e)))
}

pub(crate) fn has_spread_or_computed(obj: &ObjectExpression<'_>) -> bool {
    obj.properties.iter().any(|p| match p {
        ObjectPropertyKind::SpreadProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(p) => key_name(&p.key).is_none(),
        ObjectPropertyKind::MethodProperty(m) => key_name(&m.key).is_none(),
    })
}

pub(crate) fn prop<'b, 'a>(obj: &'b ObjectExpression<'a>, key: &str) -> Option<&'b Expression<'a>> {
    prop_val(obj, key).and_then(PropVal::expr)
}

pub(crate) fn prop_val<'b, 'a>(
    obj: &'b ObjectExpression<'a>,
    key: &str,
) -> Option<PropVal<'b, 'a>> {
    plain_vals(obj).find(|(k, _)| k == key).map(|(_, v)| v)
}

pub(crate) fn string_value(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => Some(jss(s.value)),
        _ => None,
    }
}

fn int_value(e: &Expression<'_>) -> Option<i64> {
    let Expression::NumericLiteral(n) = e else {
        return None;
    };
    let raw = n.raw.as_ref().map(|r| r.to_string()).unwrap_or_default();
    let raw = raw.replace('_', "");
    if let Ok(v) = raw.parse::<i64>() {
        return Some(v);
    }
    let lower = raw.to_ascii_lowercase();
    for (p, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(d) = lower.strip_prefix(p) {
            return i64::from_str_radix(d, radix).ok();
        }
    }
    None
}

pub(crate) fn bool_value(e: &Expression<'_>) -> Option<bool> {
    match e {
        Expression::BooleanLiteral(b) => Some(b.value),
        _ => None,
    }
}

fn as_object<'b, 'a>(e: &'b Expression<'a>) -> Option<&'b ObjectExpression<'a>> {
    match e {
        Expression::ObjectExpression(o) => Some(o),
        _ => None,
    }
}

fn as_array<'b, 'a>(e: &'b Expression<'a>) -> Option<&'b ArrayExpression<'a>> {
    match e {
        Expression::ArrayExpression(a) => Some(a),
        _ => None,
    }
}

/// An array element as an expression (None for a spread or a hole).
fn elem<'b, 'a>(el: &'b ArrayExpressionElement<'a>) -> Option<&'b Expression<'a>> {
    el.as_expression()
}

fn static_string_map(e: &Expression<'_>) -> Option<BTreeMap<String, String>> {
    let obj = as_object(e)?;
    if has_spread_or_computed(obj) {
        return None;
    }
    let mut out = BTreeMap::new();
    for (k, v) in plain_props(obj) {
        out.insert(k, string_value(v)?);
    }
    Some(out)
}

fn int_array(e: &Expression<'_>) -> Option<Vec<i64>> {
    as_array(e)?
        .elements
        .iter()
        .map(|el| elem(el).and_then(int_value))
        .collect()
}

pub(crate) fn string_array(e: &Expression<'_>) -> Option<Vec<String>> {
    as_array(e)?
        .elements
        .iter()
        .map(|el| elem(el).and_then(string_value))
        .collect()
}

const CONDITION_HINT_REWRITE: &str = "Go's RE2 engine cannot run this pattern. Handle it in middleware.ts (project root or src/): check the query, headers or cookies and return a Response with an x-middleware-rewrite header";
const CONDITION_HINT_HEADER: &str = "Go's RE2 engine cannot run this pattern. Set this one from middleware.ts (project root or src/): check the query, headers or cookies and return a Response with an x-middleware-next: 1 header plus the headers to add";
const BY_HAND: &str = "write the rule into krate.config.ts by hand";
const HEADER_HELPER_HINT: &str = "krate.config.ts is bundled with esbuild, so it can import a local module: import the helper that builds these headers and call it in the headers array there (it must not use Next.js or Node-only imports). Header values that depend on the request, such as a CSP nonce, must be set from middleware.ts instead";

fn route_compile_problem(
    source: &str,
    kind: Kind,
    has: &[Condition],
    missing: &[Condition],
) -> Option<(bool, String)> {
    if let Err(e) = routesource::compile(source, kind) {
        return Some((e.unsupported, e.msg));
    }
    let h: Vec<RouteCondition> = has.iter().map(Condition::route).collect();
    let m: Vec<RouteCondition> = missing.iter().map(Condition::route).collect();
    if let Err(e) = routesource::compile_conditions(&h, &m) {
        return Some((e.unsupported, e.msg));
    }
    None
}

impl<'s, 'a> RuleCtx<'s, 'a> {
    fn item(&self, reason: String, hint: &str) -> ManualItem {
        ManualItem::new(&self.file, reason, hint)
    }

    /// Classifies one array element of redirects/rewrites/headers.
    fn element<'b>(
        &self,
        kind: &str,
        i: usize,
        el: Option<&'b Expression<'a>>,
    ) -> Result<(&'b ObjectExpression<'a>, String), ManualItem> {
        let label = format!("{kind}[{i}]");
        let Some(item) = el.and_then(as_object) else {
            return Err(self.item(
                format!(
                    "{label} is not an object literal (spread or computed); it was not translated"
                ),
                BY_HAND,
            ));
        };
        let Some(source) = prop(item, "source").and_then(string_value) else {
            return Err(self.item(
                format!("{label} has a non-static source; it was not translated"),
                BY_HAND,
            ));
        };
        if has_spread_or_computed(item) {
            return Err(self.item(
                format!(
                    "{label} source {} spreads or computes keys; it was not translated",
                    go_quote(&source)
                ),
                BY_HAND,
            ));
        }
        for key in ["basePath", "locale"] {
            if prop(item, key).is_some() {
                return Err(self.item(format!("{label} source {} sets {key}, which changes how the source matches; it was not translated", go_quote(&source)), BY_HAND));
            }
        }
        Ok((item, source))
    }

    /// The has and missing arrays of a rule.
    fn conditions(
        &self,
        label: &str,
        source: &str,
        item: &ObjectExpression<'a>,
    ) -> Result<(Vec<Condition>, Vec<Condition>), ManualItem> {
        let (mut has, mut missing) = (Vec::new(), Vec::new());
        for field in ["has", "missing"] {
            let Some(v) = prop(item, field) else { continue };
            let fail = |why: &str| {
                self.item(format!("{label} source {} has a {field} list that is {why}; the rule was not translated", go_quote(source)), BY_HAND)
            };
            let Some(arr) = as_array(v) else {
                return Err(fail("computed"));
            };
            for el in &arr.elements {
                let Some(c) = elem(el).and_then(as_object) else {
                    return Err(fail("not made of object literals"));
                };
                let mut cond = Condition::default();
                for name in ["type", "key", "value"] {
                    let Some(pv) = prop(c, name) else { continue };
                    let Some(s) = string_value(pv) else {
                        return Err(fail(&format!("not static ({name} is computed)")));
                    };
                    match name {
                        "type" => cond.type_ = s,
                        "key" => cond.key = s,
                        _ => cond.value = s,
                    }
                }
                if field == "has" {
                    has.push(cond);
                } else {
                    missing.push(cond);
                }
            }
        }
        Ok((has, missing))
    }

    fn redirects(&mut self, v: PropVal<'_, 'a>) -> (Vec<NextRedirect>, Vec<ManualItem>, String) {
        let Some(arr) = returned_value_of(v).and_then(as_array) else {
            return (vec![], vec![], "not a static array".into());
        };
        let (mut rules, mut items) = (Vec::new(), Vec::new());
        for (i, el) in arr.elements.iter().enumerate() {
            let (obj, source) = match self.element("redirects", i, elem(el)) {
                Ok(x) => x,
                Err(item) => {
                    items.push(item);
                    continue;
                }
            };
            let qs = go_quote(&source);
            let Some(dest) = prop(obj, "destination").and_then(string_value) else {
                items.push(self.item(format!("redirects[{i}] source {qs} has a non-static destination; it was not translated"), BY_HAND));
                continue;
            };
            let mut status = 307;
            let mut computed = false;
            if let Some(p) = prop(obj, "permanent") {
                match bool_value(p) {
                    Some(true) => status = 308,
                    Some(false) => {}
                    None => computed = true,
                }
            }
            if let Some(sc) = prop(obj, "statusCode") {
                match int_value(sc) {
                    Some(n) => status = n,
                    None => computed = true,
                }
            }
            if computed {
                items.push(self.item(format!("redirects[{i}] source {qs} has a computed permanent/statusCode; it was not translated"), BY_HAND));
                continue;
            }
            let (has, missing) = match self.conditions(&format!("redirects[{i}]"), &source, obj) {
                Ok(x) => x,
                Err(item) => {
                    items.push(item);
                    continue;
                }
            };
            if let Some((unsupported, err)) =
                route_compile_problem(&source, Kind::Redirect, &has, &missing)
            {
                if unsupported {
                    self.fallbacks.push(MiddlewareRedirect {
                        index: i,
                        source,
                        destination: dest,
                        status,
                        has,
                        missing,
                    });
                    continue;
                }
                items.push(ManualItem::new(
                    &self.file,
                    format!(
                        "redirects[{i}] source {qs} is not valid: {err}; it was not translated"
                    ),
                    "fix the rule or write it into krate.config.ts by hand",
                ));
                continue;
            }
            rules.push(NextRedirect {
                source,
                destination: dest,
                status_code: status,
                has,
                missing,
            });
        }
        (rules, items, String::new())
    }

    fn rewrites(&self, v: &Expression<'a>) -> (Vec<NextRewrite>, Vec<ManualItem>, String) {
        if let Some(arr) = as_array(v) {
            let (r, i) = self.rewrite_array(arr);
            return (r, i, String::new());
        }
        let Some(obj) = as_object(v) else {
            return (
                vec![],
                vec![],
                "not a static array or beforeFiles/afterFiles/fallback object".into(),
            );
        };
        let (mut rules, mut items) = (Vec::new(), Vec::new());
        for key in ["beforeFiles", "afterFiles", "fallback"] {
            let Some(v) = prop(obj, key) else { continue };
            let Some(arr) = as_array(v) else {
                items.push(self.item(
                    format!("rewrites.{key} is not a static array; it was not translated"),
                    "write the rules into krate.config.ts by hand",
                ));
                continue;
            };
            let (r, i) = self.rewrite_array(arr);
            rules.extend(r);
            items.extend(i);
        }
        (rules, items, String::new())
    }

    fn invalid_rule(
        &self,
        label: &str,
        source: &str,
        err: &str,
        unsupported: bool,
        hint: &str,
    ) -> ManualItem {
        if unsupported {
            return self.item(format!("{label} source {} uses a regex feature Go cannot run ({err}); it was not translated", go_quote(source)), hint);
        }
        self.item(
            format!(
                "{label} source {} is not valid: {err}; it was not translated",
                go_quote(source)
            ),
            "fix the rule or write it into krate.config.ts by hand",
        )
    }

    fn rewrite_array(&self, arr: &ArrayExpression<'a>) -> (Vec<NextRewrite>, Vec<ManualItem>) {
        let (mut out, mut items) = (Vec::new(), Vec::new());
        for (i, el) in arr.elements.iter().enumerate() {
            let (obj, source) = match self.element("rewrites", i, elem(el)) {
                Ok(x) => x,
                Err(item) => {
                    items.push(item);
                    continue;
                }
            };
            let Some(dest) = prop(obj, "destination").and_then(string_value) else {
                items.push(self.item(format!("rewrites[{i}] source {} has a non-static destination; it was not translated", go_quote(&source)), BY_HAND));
                continue;
            };
            let (has, missing) = match self.conditions(&format!("rewrites[{i}]"), &source, obj) {
                Ok(x) => x,
                Err(item) => {
                    items.push(item);
                    continue;
                }
            };
            if let Some((unsupported, err)) =
                route_compile_problem(&source, Kind::Rewrite, &has, &missing)
            {
                items.push(self.invalid_rule(
                    &format!("rewrites[{i}]"),
                    &source,
                    &err,
                    unsupported,
                    CONDITION_HINT_REWRITE,
                ));
                continue;
            }
            out.push(NextRewrite {
                source,
                destination: dest,
                has,
                missing,
            });
        }
        (out, items)
    }

    /// The source text of each element of arr.
    fn array_parts(&self, arr: &ArrayExpression<'a>) -> Option<Vec<String>> {
        let parts = split_top(self.src, arr.span.start as usize)?;
        (parts.len() == arr.elements.len()).then_some(parts)
    }

    /// The source text of the value of obj's property key.
    fn prop_text(&self, obj: &ObjectExpression<'a>, key: &str) -> Option<String> {
        let parts = split_top(self.src, obj.span.start as usize)?;
        if parts.len() != obj.properties.len() {
            return None;
        }
        for (i, p) in obj.properties.iter().enumerate() {
            let k = match p {
                ObjectPropertyKind::ObjectProperty(p) => key_name(&p.key),
                ObjectPropertyKind::MethodProperty(m) => key_name(&m.key),
                ObjectPropertyKind::SpreadProperty(_) => None,
            };
            if k.as_deref() != Some(key) {
                continue;
            }
            let part = &parts[i];
            if part == key {
                return Some(key.to_string());
            }
            for q in ["", "'", "\""] {
                if let Some(rest) = part.strip_prefix(&format!("{q}{key}{q}")) {
                    let rest = rest.trim();
                    if let Some(r) = rest.strip_prefix(':') {
                        return Some(r.trim().to_string());
                    }
                }
            }
        }
        None
    }

    /// A headers array: computed rules are carried as code, static ones
    /// translated.
    fn headers(&mut self, v: PropVal<'_, 'a>) -> (Vec<NextHeaderRule>, Vec<ManualItem>, String) {
        let prog = self.prog;
        let Some(arr) = returned_value_of(v).and_then(|rv| resolve_array_in(prog, rv)) else {
            return (vec![], vec![], "not a static array".into());
        };
        let parts = self.array_parts(arr);
        let mut rules: Vec<NextHeaderRule> = Vec::new();
        let mut items = Vec::new();
        let carry = |rules: &mut Vec<NextHeaderRule>, i: usize| -> bool {
            let Some(parts) = &parts else { return false };
            rules.push(NextHeaderRule {
                code: Some(CodePiece::new(format!("headers[{i}]"), parts[i].clone())),
                ..Default::default()
            });
            true
        };
        for (i, el) in arr.elements.iter().enumerate() {
            let e = elem(el);
            let computed = match e.and_then(as_object) {
                None => true,
                Some(o) => has_computed_parts(o),
            };
            if computed && carry(&mut rules, i) {
                continue;
            }
            let (obj, source) = match self.element("headers", i, e) {
                Ok(x) => x,
                Err(item) => {
                    self.headers_lost = true;
                    items.push(item);
                    continue;
                }
            };
            let qs = go_quote(&source);
            let Some(harr) = prop(obj, "headers").and_then(|h| resolve_array_in(prog, h)) else {
                if carry(&mut rules, i) {
                    continue;
                }
                self.headers_lost = true;
                items.push(self.item(format!("headers[{i}] source {qs}: the headers value is computed (for example built by a helper call); none of its headers were translated"), HEADER_HELPER_HINT));
                continue;
            };
            let (has, missing) = match self.conditions(&format!("headers[{i}]"), &source, obj) {
                Ok(x) => x,
                Err(item) => {
                    if carry(&mut rules, i) {
                        continue;
                    }
                    self.headers_lost = true;
                    items.push(item);
                    continue;
                }
            };
            if let Some((unsupported, err)) =
                route_compile_problem(&source, Kind::Header, &has, &missing)
            {
                self.headers_lost = true;
                items.push(self.invalid_rule(
                    &format!("headers[{i}]"),
                    &source,
                    &err,
                    unsupported,
                    CONDITION_HINT_HEADER,
                ));
                continue;
            }
            let mut rule = NextHeaderRule {
                source: source.clone(),
                has,
                missing,
                ..Default::default()
            };
            let mut dropped = 0;
            for hel in &harr.elements {
                let Some(hm) = elem(hel).and_then(as_object) else {
                    dropped += 1;
                    continue;
                };
                match (
                    prop(hm, "key").and_then(string_value),
                    prop(hm, "value").and_then(string_value),
                ) {
                    (Some(k), Some(v)) => {
                        rule.headers.insert(k, v);
                    }
                    _ => dropped += 1,
                }
            }
            if dropped > 0 && carry(&mut rules, i) {
                if !rule.headers.is_empty() {
                    if let Some(code) = rules.last_mut().and_then(|r| r.code.as_mut()) {
                        code.fallback = Some(Box::new(rule));
                    }
                }
                continue;
            }
            if dropped > 0 {
                self.headers_lost = true;
                items.push(self.item(
                    format!("headers[{i}] source {qs}: {dropped} of {} header entries are computed and were not translated ({} static ones were)", harr.elements.len(), rule.headers.len()),
                    HEADER_HELPER_HINT,
                ));
            }
            if !rule.headers.is_empty() {
                rules.push(rule);
            }
        }
        (rules, items, String::new())
    }

    /// Reports, once, that security headers may have been lost.
    fn security_item(&self) -> Vec<ManualItem> {
        if !self.headers_lost {
            return vec![];
        }
        let text = format!("{}\n{}", self.src, self.imported_source()).to_lowercase();
        let mut found: Vec<&str> = SECURITY_HEADER_NAMES
            .iter()
            .copied()
            .filter(|n| text.contains(&n.to_lowercase()))
            .collect();
        if found.is_empty() && SECURITY_HELPER.is_match(&text) {
            found.push("security headers (names not visible)");
        }
        if found.is_empty() {
            return vec![];
        }
        vec![self.item(
            format!("security headers (CSP, HSTS, ...) were NOT migrated: next.config mentions {} in headers that could not be translated", found.join(", ")),
            "Until this is done, `krate serve` sends only Krate's own defaults. Set the static ones in krate.config.ts (`security`: frameOptions, referrerPolicy, permissionsPolicy, hsts; `csp`: see Content Security Policy in the config reference, or explicit `headers`), and anything per-request such as a nonce from middleware.ts",
        )]
    }

    /// The relative modules next.config imports, one level deep.
    fn imported_source(&self) -> String {
        let mut sb = String::new();
        for m in CONFIG_RELATIVE_IMPORT.captures_iter(self.src) {
            let base = fp::join(&[&self.dir, &m[1]]);
            let cands = [
                base.clone(),
                format!("{base}.ts"),
                format!("{base}.mts"),
                format!("{base}.js"),
                format!("{base}.mjs"),
                format!("{base}.cjs"),
                fp::join(&[&base, "index.ts"]),
                fp::join(&[&base, "index.js"]),
            ];
            for cand in cands {
                if !within_root(&self.dir, &cand) {
                    continue;
                }
                let Ok(meta) = std::fs::metadata(&cand) else {
                    continue;
                };
                if meta.is_dir() || meta.len() > 256 << 10 {
                    continue;
                }
                if let Ok(data) = std::fs::read(&cand) {
                    sb.push_str(&String::from_utf8_lossy(&data));
                    sb.push('\n');
                    break;
                }
            }
        }
        sb
    }

    /// The images object: static keys translated, computed remotePatterns
    /// entries carried as code.
    fn images(
        &self,
        e: &Expression<'a>,
    ) -> (
        BTreeMap<String, Json>,
        Vec<BTreeMap<String, String>>,
        Vec<String>,
        Vec<CodePiece>,
    ) {
        let Some(obj) = as_object(e) else {
            return (
                BTreeMap::new(),
                vec![],
                vec!["next.config images is not a static object".into()],
                vec![],
            );
        };
        let mut out = BTreeMap::new();
        let mut warnings = Vec::new();
        if let Some(arr) = prop(obj, "deviceSizes").and_then(int_array) {
            if !arr.is_empty() {
                out.insert(
                    "breakpoints".into(),
                    Json::Array(arr.into_iter().map(Json::int).collect()),
                );
            }
        }
        if let Some(vals) = prop(obj, "formats").and_then(string_array) {
            let mut formats = Vec::new();
            for f in vals {
                match f.to_lowercase().as_str() {
                    "image/webp" | "webp" => formats.push("webp".to_string()),
                    "image/jpeg" | "image/png" | "image/gif" => formats.push("original".into()),
                    "image/avif" | "avif" => warnings.push(
                        "next.config images uses AVIF, which Krate does not encode".to_string(),
                    ),
                    _ => {}
                }
            }
            if !formats.is_empty() {
                out.insert(
                    "formats".into(),
                    Json::Array(
                        super::util::unique_strings(&formats)
                            .into_iter()
                            .map(string)
                            .collect(),
                    ),
                );
            }
        }
        if let Some(v) = prop(obj, "qualities") {
            match int_array(v) {
                Some(arr) if arr.len() == 1 => {
                    out.insert("quality".into(), Json::int(arr[0]));
                }
                Some(_) => warnings.push(
                    "next.config images.qualities has multiple values; Krate uses one base quality"
                        .into(),
                ),
                None => {}
            }
        }
        if let Some(b) = prop(obj, "unoptimized").and_then(bool_value) {
            out.insert("unoptimized".into(), Json::Bool(b));
        }
        if prop(obj, "loader").is_some() {
            warnings.push("next.config images.loader needs a manual image pipeline".into());
        }
        if prop(obj, "loaderFile").is_some() {
            warnings.push("next.config images.loaderFile needs a manual image pipeline".into());
        }
        let mut patterns = Vec::new();
        let mut pieces = Vec::new();
        if let Some(v) = prop(obj, "remotePatterns") {
            let (p, c, w) = self.remote_patterns(obj, v);
            patterns = p;
            pieces = c;
            warnings.extend(w);
        }
        if let Some(v) = prop(obj, "domains") {
            match string_array(v) {
                Some(vals) => {
                    for host in vals {
                        patterns.push(BTreeMap::from([("hostname".to_string(), host)]));
                    }
                }
                None => warnings.push("next.config images.domains is not a static string array and was not translated".into()),
            }
        }
        if !patterns.is_empty() {
            out.insert("remotePatterns".into(), patterns_json(&patterns));
        }
        for (key, _) in plain_vals(obj) {
            match key.as_str() {
                "" | "deviceSizes" | "formats" | "qualities" | "unoptimized" | "loader" | "loaderFile" | "remotePatterns" | "domains" => {}
                "imageSizes" => warnings.push("next.config images.imageSizes was not translated: Krate builds srcset widths from images.breakpoints only, so add these widths there if images rendered narrower than the viewport need them".into()),
                _ => warnings.push(format!("next.config images.{key} has no Krate equivalent and was not translated")),
            }
        }
        (out, patterns, warnings, pieces)
    }

    fn remote_patterns(
        &self,
        obj: &ObjectExpression<'a>,
        v: &Expression<'a>,
    ) -> (Vec<BTreeMap<String, String>>, Vec<CodePiece>, Vec<String>) {
        match v {
            Expression::ArrayExpression(a) => return self.pattern_array(a),
            Expression::Identifier(id) => {
                let pre = self.pre.as_ref();
                if let Some(arr) = resolve_array_in(self.prog, v) {
                    if !pre.is_some_and(|p| p.mutated_elsewhere(id.name.as_str())) {
                        return self.pattern_array(arr);
                    }
                }
                if pre.is_some_and(|p| p.declares(id.name.as_str())) {
                    return (
                        vec![],
                        vec![CodePiece::new(
                            "images.remotePatterns".into(),
                            format!("...{}", id.name),
                        )],
                        vec![],
                    );
                }
            }
            _ => {
                if let Some(text) = self.prop_text(obj, "remotePatterns") {
                    if self.pre.is_some() {
                        return (
                            vec![],
                            vec![CodePiece::new(
                                "images.remotePatterns".into(),
                                format!("...({text})"),
                            )],
                            vec![],
                        );
                    }
                }
            }
        }
        (
            vec![],
            vec![],
            vec!["next.config images.remotePatterns is not a static array".into()],
        )
    }

    fn pattern_array(
        &self,
        arr: &ArrayExpression<'a>,
    ) -> (Vec<BTreeMap<String, String>>, Vec<CodePiece>, Vec<String>) {
        let parts = self.array_parts(arr);
        let (mut patterns, mut pieces, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
        for (i, el) in arr.elements.iter().enumerate() {
            let p = elem(el).and_then(as_object);
            if let Some(entry) = p.and_then(static_pattern) {
                patterns.push(entry);
                continue;
            }
            if let (Some(parts), true) = (&parts, self.pre.is_some()) {
                pieces.push(CodePiece::new(
                    format!("images.remotePatterns[{i}]"),
                    parts[i].clone(),
                ));
                continue;
            }
            warnings.push(if p.is_none() {
                "next.config images.remotePatterns contains a non-static entry".to_string()
            } else {
                "next.config images.remotePatterns has an entry whose hostname is computed (for example from an environment variable) and was not translated".to_string()
            });
        }
        (patterns, pieces, warnings)
    }
}

pub(crate) fn patterns_json(patterns: &[BTreeMap<String, String>]) -> Json {
    Json::Array(
        patterns
            .iter()
            .map(|p| Json::Object(p.iter().map(|(k, v)| (k.clone(), string(v))).collect()))
            .collect(),
    )
}

fn static_pattern(p: &ObjectExpression<'_>) -> Option<BTreeMap<String, String>> {
    if has_spread_or_computed(p) {
        return None;
    }
    let host = prop(p, "hostname")
        .and_then(string_value)
        .filter(|h| !h.is_empty())?;
    let mut entry = BTreeMap::from([("hostname".to_string(), host)]);
    for key in ["pathname", "protocol", "port", "search"] {
        let Some(v) = prop(p, key) else { continue };
        let s = string_value(v)?;
        if !s.is_empty() || key == "port" || key == "search" {
            entry.insert(key.to_string(), s);
        }
    }
    Some(entry)
}

/// The array literal behind e, following a top-level `const name = [...]`.
fn resolve_array_in<'b, 'a>(
    prog: &'b Program<'a>,
    e: &'b Expression<'a>,
) -> Option<&'b ArrayExpression<'a>> {
    if let Some(a) = as_array(e) {
        return Some(a);
    }
    let Expression::Identifier(id) = e else {
        return None;
    };
    match top_level_init(prog, id.name.as_str()) {
        Some(Some(init)) => as_array(init),
        _ => None,
    }
}

fn has_computed_parts(item: &ObjectExpression<'_>) -> bool {
    prop(item, "source").and_then(string_value).is_none() || has_spread_or_computed(item)
}

const SECURITY_HEADER_NAMES: [&str; 9] = [
    "Content-Security-Policy",
    "Strict-Transport-Security",
    "X-Frame-Options",
    "X-Content-Type-Options",
    "Permissions-Policy",
    "Referrer-Policy",
    "Cross-Origin-Opener-Policy",
    "Cross-Origin-Embedder-Policy",
    "Cross-Origin-Resource-Policy",
];

re!(
    CONFIG_RELATIVE_IMPORT,
    r#"(?:from\s+|require\(\s*|import\(\s*)['"](\.{1,2}/[^'"]+)['"]"#
);
re!(SECURITY_HELPER, r"(?i)security.?headers|\bcsp\b|\bhsts\b");

/// Whether cand stays inside root, lexically and after symlinks.
fn within_root(root: &str, cand: &str) -> bool {
    let lexical = fp::rel(root, cand).is_ok_and(|r| r != ".." && !r.starts_with("../"));
    if !lexical {
        return false;
    }
    match (std::fs::canonicalize(root), std::fs::canonicalize(cand)) {
        (Ok(r), Ok(c)) => c.starts_with(r),
        _ => true,
    }
}

/// Identical rules in the translated output.
fn duplicate_rule_warnings(d: &NextConfigData) -> Vec<String> {
    let mut out = Vec::new();
    let mut count = |kind: &str, rules: Vec<(String, String)>| {
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut order: Vec<(String, String)> = Vec::new();
        for (k, source) in rules {
            let c = seen.entry(k.clone()).or_default();
            if *c == 0 {
                order.push((k, source));
            }
            *c += 1;
        }
        for (k, source) in order {
            if seen[&k] > 1 {
                out.push(format!("next.config {kind} contains {} identical rules for {}; the duplicates are redundant (check whether they were guarded by conditions)", seen[&k], go_quote(&source)));
            }
        }
    };
    count(
        "redirects",
        d.redirects
            .iter()
            .map(|r| (encode(&r.json(), "", None), r.source.clone()))
            .collect(),
    );
    count(
        "rewrites",
        d.rewrites
            .iter()
            .map(|r| (encode(&r.json(), "", None), r.source.clone()))
            .collect(),
    );
    count(
        "headers",
        d.headers
            .iter()
            .filter(|r| r.code.is_none())
            .map(|r| (encode(&r.json(), "", None), r.source.clone()))
            .collect(),
    );
    out
}

fn image_manual_item(file: &str, w: &str) -> Option<ManualItem> {
    if w.contains("remotePatterns") || w.contains("images.domains") {
        return Some(ManualItem::new(
            file,
            format!("{w}; remote images from those hosts will fail the build (KR8802)"),
            "list the hosts in krate.config.ts images.remotePatterns (hostname supports *.example.com and **.example.com); krate.config.ts can read process.env, so an env-built list can be rebuilt there",
        ));
    }
    if w.contains("loader") {
        return Some(ManualItem::new(
            file,
            w,
            "Krate has no custom image loader hook; set images.unoptimized to pass images through, or serve the final URLs yourself",
        ));
    }
    None
}

/// next.config keys the migrator does not translate: (manual, reason, hint).
fn other_key_note(key: &str) -> Option<(bool, &'static str, &'static str)> {
    Some(match key {
        "transpilePackages" => (
            true,
            "transpilePackages is computed and was not checked",
            "Krate needs no transpilePackages key: workspace TypeScript source and compiled packages both build; run krate build and check that each package you listed resolves",
        ),
        "serverExternalPackages" => (
            true,
            "serverExternalPackages is not translated",
            "the value is computed; set serverExternalPackages in krate.config.ts to the same package names (see the Config Reference)",
        ),
        "outputFileTracingIncludes" => (
            true,
            "outputFileTracingIncludes is not translated",
            "the value is computed, or a glob leaves the project without a translatable outputFileTracingRoot; set outputFileTracingRoot and outputFileTracingIncludes in krate.config.ts (see the Config Reference)",
        ),
        "outputFileTracingExcludes" => (
            true,
            "outputFileTracingExcludes is not translated",
            "no Krate equivalent yet",
        ),
        "outputFileTracingRoot" => (
            true,
            "outputFileTracingRoot is not translated",
            "its value could not be resolved statically or does not contain the project; set outputFileTracingRoot in krate.config.ts to the repository root, relative to the project (for example \"../..\")",
        ),
        "i18n" => (
            true,
            "i18n routing is not translated",
            "Krate's i18n key is docs-scoped; for app pages use a [locale] dynamic segment (see Internationalization)",
        ),
        "assetPrefix" => (
            true,
            "assetPrefix is not translated",
            "no Krate equivalent yet; basePath serves the site under a sub-path",
        ),
        "distDir" => (
            true,
            "distDir is not translated",
            "set outDir in krate.config.ts (default dist)",
        ),
        "webpack" => (
            true,
            "the webpack hook is not translated",
            "Krate has no webpack hook; custom build steps go in a plugin (see Plugins)",
        ),
        "turbopack" => (
            true,
            "turbopack settings are not translated",
            "Krate has no turbopack settings; custom build steps go in a plugin (see Plugins)",
        ),
        "pageExtensions" => (
            true,
            "pageExtensions is not translated",
            "no Krate equivalent; rename pages that use a custom extension",
        ),
        "cacheComponents" => (
            true,
            "cacheComponents is not translated",
            "see Caching and Revalidation for the Krate equivalents; \"use cache\" has none",
        ),
        "reactStrictMode" => (false, "reactStrictMode has no effect in Krate", ""),
        "poweredByHeader" => (false, "poweredByHeader is not translated", ""),
        "generateEtags" => (false, "generateEtags is not used", ""),
        "eslint" => (
            false,
            "eslint settings are not used; run your linter separately",
            "",
        ),
        "typescript" => (false, "typescript settings are not translated", ""),
        "devIndicators" => (false, "devIndicators is not used", ""),
        "logging" => (false, "logging is not used", ""),
        "productionBrowserSourceMaps" => (
            false,
            "productionBrowserSourceMaps is not translated; set sourcemap in krate.config.ts",
            "",
        ),
        "allowedDevOrigins" => (
            false,
            "allowedDevOrigins is not used; see devServer in the config reference",
            "",
        ),
        "skipTrailingSlashRedirect" => (false, "skipTrailingSlashRedirect is not used", ""),
        "skipMiddlewareUrlNormalize" => (false, "skipMiddlewareUrlNormalize is not used", ""),
        "onDemandEntries" => (false, "onDemandEntries is not used", ""),
        "sassOptions" => (false, "sassOptions is not translated", ""),
        "compiler" => (
            true,
            "compiler options (styled-components, removeConsole, ...) are not translated",
            "no Krate equivalent; remove console calls and CSS-in-JS transforms in the source",
        ),
        "modularizeImports" => (false, "modularizeImports is not used", ""),
        "optimizePackageImports" => (false, "optimizePackageImports is not used", ""),
        "crossOrigin" => (
            false,
            "crossOrigin is not translated; see the cors key in the config reference",
            "",
        ),
        "httpAgentOptions" => (false, "httpAgentOptions is not used", ""),
        "staticPageGenerationTimeout" => (false, "staticPageGenerationTimeout is not used", ""),
        "generateBuildId" => (false, "generateBuildId is not translated", ""),
        "expireTime" => (
            false,
            "expireTime is not translated; ISR windows are set per page with revalidate",
            "",
        ),
        _ => return None,
    })
}

/// Reports every top-level key the migrator does not translate.
fn translate_other_keys(
    file: &str,
    obj: &ObjectExpression<'_>,
    notes: &mut NextConfigNotes,
    skip: &[String],
) {
    let handled = [
        "compress",
        "trailingSlash",
        "basePath",
        "redirects",
        "rewrites",
        "headers",
        "images",
        "env",
    ];
    let mut keys: Vec<String> = plain_vals(obj)
        .map(|(k, _)| k)
        .filter(|k| !handled.contains(&k.as_str()) && !skip.contains(k))
        .collect();
    keys.sort();
    for key in keys {
        let v = prop(obj, &key);
        match key.as_str() {
            "output" => {
                notes.manual.push(ManualItem::new(file, "next.config output is not a static 'standalone' or 'export' string and was not translated", "use krate deploy --target node/docker for a server, or output: \"static\" in krate.config.ts for a static site"));
                continue;
            }
            "experimental" => {
                experimental_notes(file, v, notes);
                continue;
            }
            _ => {}
        }
        match other_key_note(&key) {
            Some((true, reason, hint)) => notes.manual.push(ManualItem::new(file, reason, hint)),
            Some((false, reason, _)) => notes.warnings.push(format!("next.config {reason}")),
            None => notes.manual.push(ManualItem::new(file, format!("next.config key {key} was not translated"), "Krate has no mapping for this key; check whether the behavior is needed (see the Config Reference) and set it in krate.config.ts by hand")),
        }
    }
}

fn experimental_notes(file: &str, v: Option<&Expression<'_>>, notes: &mut NextConfigNotes) {
    let Some(eo) = v.and_then(as_object) else {
        notes.manual.push(ManualItem::new(
            file,
            "next.config experimental is not a static object and was not translated",
            "check each experimental flag against the Krate docs",
        ));
        return;
    };
    for (key, _) in plain_vals(eo) {
        match key.as_str() {
            "authInterrupts" | "viewTransition" => {}
            "ppr" => notes.manual.push(ManualItem::new(
                file,
                "experimental.ppr is not translated",
                "set ppr in krate.config.ts (see Partial prerendering in the config reference)",
            )),
            "serverComponentsExternalPackages" => notes.manual.push(ManualItem::new(
                file,
                "experimental.serverComponentsExternalPackages is not translated",
                other_key_note("serverExternalPackages").map_or("", |n| n.2),
            )),
            "outputFileTracingIncludes" | "outputFileTracingExcludes" => {
                notes.manual.push(ManualItem::new(
                    file,
                    format!("experimental.{key} is not translated"),
                    other_key_note(&key).map_or("", |n| n.2),
                ))
            }
            _ => notes.warnings.push(format!(
                "next.config experimental.{key} is not translated; Krate has no equivalent flag"
            )),
        }
    }
}

/// The source text of an expression: from its start to the end of the
/// enclosing list element.
fn expr_source(src: &str, e: &Expression<'_>) -> String {
    let off = e.span().start as usize;
    if off >= src.len() {
        return String::new();
    }
    let s = &src[off..];
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' | b'"' | b'`' => quote = c,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return s[..i].trim().to_string();
                }
                depth -= 1;
            }
            b',' if depth == 0 => return s[..i].trim().to_string(),
            _ => {}
        }
        i += 1;
    }
    s.trim().to_string()
}

fn static_path_value(rc: &RuleCtx<'_, '_>, e: &Expression<'_>) -> Option<String> {
    let v = eval_path_expr(&expr_source(rc.src, e))?;
    if v.starts_with('/') || v.contains(':') {
        return None;
    }
    Some(fp::clean(&v))
}

fn only_parents(p: &str) -> Option<usize> {
    if p.is_empty() || p == "." {
        return None;
    }
    let segs: Vec<&str> = p.split('/').collect();
    segs.iter().all(|s| *s == "..").then_some(segs.len())
}

fn output_keys(
    rc: &RuleCtx<'_, '_>,
    obj: &ObjectExpression<'_>,
    out: &mut NextConfigData,
    notes: &mut NextConfigNotes,
    done: &mut Vec<String>,
) {
    if let Some(v) = prop(obj, "outputFileTracingRoot") {
        if let Some(rel) = static_path_value(rc, v) {
            if rel == "." {
                done.push("outputFileTracingRoot".into());
                notes.info.push("outputFileTracingRoot is the project itself, which is Krate's default; nothing to set".into());
            } else if let Some(depth) = only_parents(&rel) {
                out.output_file_tracing_root = rel.clone();
                out.tracing_depth = depth;
                if let Ok(r) = fp::rel(&fp::join(&[&rc.dir, &rel]), &rc.dir) {
                    out.tracing_rel = r;
                }
                done.push("outputFileTracingRoot".into());
            }
        }
    }
    let Some(v) = prop(obj, "output") else { return };
    match string_value(v).as_deref() {
        Some("export") => {
            out.output = "static".into();
            done.push("output".into());
            notes.info.push("output: 'export' became output: \"static\" in krate.config.ts: static pages and GET route handlers are generated at build time into dist/".into());
            return;
        }
        Some("standalone") => {}
        _ => return,
    }
    out.deploy_target = "node".into();
    done.push("output".into());
    let dir = if out.tracing_rel.is_empty() {
        "dist/.krate/server/server.mjs".to_string()
    } else {
        format!("dist/.krate/server/{}/server.mjs", out.tracing_rel)
    };
    let mut msg = format!(
        "output: 'standalone' became deploy.target \"node\": krate deploy builds and writes the server to {dir}; run it with node and keep the whole dist/ folder (static files are served from it), like .next/standalone"
    );
    if !out.tracing_rel.is_empty() {
        msg.push_str(". outputFileTracingRoot makes the output mirror the repository, so files read by a path relative to the app directory (../sibling/dist/x.mjs) are found; the server starts in its own directory like Next's standalone server");
    }
    notes.info.push(msg);
    if !out.tracing_rel.is_empty() {
        notes.info.push(format!("krate deploy --target docker builds from the project directory and does not copy files outside it; for a monorepo image use the node target inside your own Dockerfile (copy dist/ and run node dist/.krate/server/{}/server.mjs)", out.tracing_rel));
    }
}

enum PkgKind {
    Source,
    Compiled,
    Bad(String),
}

fn resolve_transpile(dir: &str, name: &str) -> PkgKind {
    use krate_frontend::resolve::{
        client_conditions, is_compiled_dependency, node_module_with, server_conditions,
    };
    let mut file = node_module_with(dir, name, &client_conditions(false));
    if file.is_empty() {
        file = node_module_with(dir, name, &server_conditions(false));
    }
    if !file.is_empty() {
        if file.contains("/node_modules/") && is_compiled_dependency(&file) {
            return PkgKind::Compiled;
        }
        return PkgKind::Source;
    }
    let mut d = dir.to_string();
    loop {
        let pj = fp::join(&[&d, "node_modules", name, "package.json"]);
        if let Ok(data) = std::fs::read(&pj) {
            if subpath_only_exports(&fp::dir(&pj), &data) {
                return PkgKind::Source;
            }
            return PkgKind::Bad("it is installed but its package.json main/exports point at a file that does not exist (build the package, for example its dist/ folder, then migrate again)".into());
        }
        let parent = fp::dir(&d);
        if parent == d {
            break;
        }
        d = parent;
    }
    PkgKind::Bad("it is not installed (run the package manager's install at the workspace root, then migrate again)".into())
}

fn subpath_only_exports(dir: &str, pkg_json: &[u8]) -> bool {
    let Ok(pkg) = krate_config::json::parse(pkg_json) else {
        return false;
    };
    if pkg
        .get("main")
        .and_then(|m| m.as_str())
        .is_some_and(|m| !m.is_empty())
    {
        return false;
    }
    let Some(Json::Object(exports)) = pkg.get("exports") else {
        return false;
    };
    if exports.is_empty() {
        return false;
    }
    for (key, raw) in exports {
        if key == "." || !key.starts_with("./") {
            return false;
        }
        let Some(target) = raw.as_str() else { continue };
        let base = target.split('*').next().unwrap_or(target);
        if !super::util::exists(fp::join(&[dir, base])) {
            return false;
        }
    }
    true
}

fn transpile_keys(
    rc: &RuleCtx<'_, '_>,
    obj: &ObjectExpression<'_>,
    notes: &mut NextConfigNotes,
    done: &mut Vec<String>,
) {
    let Some(names) = prop(obj, "transpilePackages").and_then(string_array) else {
        return;
    };
    done.push("transpilePackages".into());
    let (mut source, mut compiled) = (0, 0);
    let mut bad = Vec::new();
    for n in &names {
        match resolve_transpile(&rc.dir, n) {
            PkgKind::Source => source += 1,
            PkgKind::Compiled => compiled += 1,
            PkgKind::Bad(reason) => bad.push((n.clone(), reason)),
        }
    }
    if source + compiled > 0 {
        let mut parts = Vec::new();
        if source > 0 {
            parts.push(format!(
                "{source} resolve to source that Krate compiles without config"
            ));
        }
        if compiled > 0 {
            parts.push(format!("{compiled} resolve to compiled packages"));
        }
        notes.info.push(format!(
            "transpilePackages: {} of {} packages checked; {}",
            source + compiled,
            names.len(),
            parts.join(", ")
        ));
    }
    for (name, reason) in bad {
        notes.manual.push(ManualItem::new(&rc.file, format!("transpilePackages lists {}, which does not resolve from the project: {reason}", go_quote(&name)), "Krate needs no transpilePackages key, but the package must be importable; install or build it so node resolution finds it"));
    }
}

fn turbopack_keys(
    rc: &RuleCtx<'_, '_>,
    obj: &ObjectExpression<'_>,
    out: &NextConfigData,
    notes: &mut NextConfigNotes,
    done: &mut Vec<String>,
) {
    let Some(tp) = prop(obj, "turbopack").and_then(as_object) else {
        return;
    };
    done.push("turbopack".into());
    if has_spread_or_computed(tp) {
        notes.manual.push(ManualItem::new(
            &rc.file,
            "turbopack spreads or computes keys; they were not read",
            "Krate has no turbopack settings; custom build steps go in a plugin (see Plugins)",
        ));
        return;
    }
    let mut keys: Vec<String> = plain_vals(tp).map(|(k, _)| k).collect();
    keys.sort();
    for k in keys {
        let v = prop(tp, &k);
        match k.as_str() {
            "root" => {
                let rel = v.and_then(|v| static_path_value(rc, v));
                let same = rel.as_deref().is_some_and(|r| r == "." || r == out.output_file_tracing_root || (!out.env_dir.is_empty() && r == fp::clean(&out.env_dir)));
                if same {
                    notes.info.push("turbopack.root is the same directory as the project, outputFileTracingRoot or envDir; Krate resolves workspace packages by node resolution, so nothing is set".into());
                } else {
                    notes.manual.push(ManualItem::new(&rc.file, "turbopack.root is not the project, the tracing root or the envDir root, or could not be resolved statically", "Krate resolves workspace packages by node resolution from the project; check that everything the app imports is installed or linked there"));
                }
            }
            "resolveAlias" => notes.manual.push(ManualItem::new(&rc.file, "turbopack.resolveAlias is not translated", alias_hint(v))),
            "rules" => notes.manual.push(ManualItem::new(&rc.file, "turbopack.rules (webpack loaders) are not translated", "loaders are arbitrary build steps; implement the transform as a Krate plugin (see Plugins)")),
            _ => notes.warnings.push(format!("next.config turbopack.{k} is not used")),
        }
    }
}

fn alias_hint(v: Option<&Expression<'_>>) -> String {
    let fallback = "Krate reads tsconfig.json paths; add one entry per alias there".to_string();
    let Some(o) = v.and_then(as_object) else {
        return fallback;
    };
    let parts: Vec<String> = plain_props(o)
        .filter_map(|(k, v)| {
            string_value(v).map(|s| format!("{}: [{}]", go_quote(&k), go_quote(&s)))
        })
        .collect();
    if parts.is_empty() {
        return fallback;
    }
    format!(
        "Krate reads tsconfig.json paths: add compilerOptions.paths {{ {} }} (relative to baseUrl)",
        parts.join(", ")
    )
}

/// serverExternalPackages, output, outputFileTracing*, transpilePackages and
/// turbopack; returns the keys it handled.
fn server_file_keys(
    rc: &RuleCtx<'_, '_>,
    obj: &ObjectExpression<'_>,
    out: &mut NextConfigData,
    notes: &mut NextConfigNotes,
) -> Vec<String> {
    let mut done = Vec::new();
    if let Some(pkgs) = prop(obj, "serverExternalPackages").and_then(string_array) {
        out.server_external_packages = pkgs;
        done.push("serverExternalPackages".into());
    }
    output_keys(rc, obj, out, notes, &mut done);
    if let Some(inc) = prop(obj, "outputFileTracingIncludes")
        .and_then(|v| static_trace_includes(v, out.tracing_depth))
    {
        if out.tracing_depth > 0 && inc.len() > 1 {
            notes.info.push("outputFileTracingIncludes keeps its route keys, but the node deploy output is one server: it copies the files of every route".into());
        }
        out.output_file_tracing_includes = inc;
        done.push("outputFileTracingIncludes".into());
    }
    transpile_keys(rc, obj, notes, &mut done);
    turbopack_keys(rc, obj, out, notes, &mut done);
    done
}

fn static_trace_includes(
    e: &Expression<'_>,
    depth: usize,
) -> Option<BTreeMap<String, Vec<String>>> {
    let o = as_object(e)?;
    if has_spread_or_computed(o) {
        return None;
    }
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in plain_props(o) {
        for g in string_array(v)? {
            let g = fp::clean(&g.replace('\\', "/"));
            if g == "." || g == ".." || g.starts_with('/') {
                return None;
            }
            if g.starts_with("../") && g.split('/').take_while(|s| *s == "..").count() > depth {
                return None;
            }
            out.entry(k.clone()).or_default().push(g);
        }
    }
    Some(out)
}

/// The directory of a loadEnvConfig(dir, ...) call when it is static.
fn static_env_dir(src: &str) -> Option<String> {
    let args = split_call_args(src)?;
    let v = eval_path_expr(args.first()?)?;
    if v.starts_with('/') {
        return None;
    }
    let v = fp::clean(&v);
    Some(if v == "." { String::new() } else { v })
}

fn split_call_args(src: &str) -> Option<Vec<String>> {
    let b = src.as_bytes();
    let mut args = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    let mut quote = 0u8;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' | b'"' | b'`' => quote = c,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    let a = src[start..i].trim();
                    if !a.is_empty() || !args.is_empty() {
                        args.push(a.to_string());
                    }
                    return (c == b')').then_some(args);
                }
                depth -= 1;
            }
            b',' if depth == 0 => {
                args.push(src[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Evaluates the path expressions configs use for directories.
fn eval_path_expr(expr: &str) -> Option<String> {
    let expr = expr.trim();
    if expr.is_empty() {
        return None;
    }
    let b = expr.as_bytes();
    let n = b.len();
    if n >= 2 && matches!(b[0], b'\'' | b'"' | b'`') && b[n - 1] == b[0] {
        let inner = &expr[1..n - 1];
        if inner.contains('\\') || inner.contains('$') || inner.contains(b[0] as char) {
            return None;
        }
        return Some(inner.to_string());
    }
    if matches!(expr, "__dirname" | "import.meta.dirname" | "process.cwd()") {
        return Some(".".into());
    }
    let open = expr.find('(')?;
    if !expr.ends_with(')') {
        return None;
    }
    let callee = expr[..open].trim();
    let args = split_call_args(&expr[open + 1..])?;
    let callee = callee.strip_prefix("path.").unwrap_or(callee);
    let callee = callee.strip_prefix("posix.").unwrap_or(callee);
    match callee {
        "resolve" | "join" => {
            let mut cur = ".".to_string();
            for a in &args {
                let v = eval_path_expr(a)?;
                if v.starts_with('/') {
                    return None;
                }
                cur = fp::join(&[&cur, &v]);
            }
            Some(cur)
        }
        "dirname" => {
            if args.len() != 1 {
                return None;
            }
            if args[0].contains("import.meta.url")
                && args[0].trim().starts_with("fileURLToPath")
                && args[0].matches('(').count() == 1
            {
                return Some(".".into());
            }
            Some(fp::dir(&eval_path_expr(&args[0])?))
        }
        "fileURLToPath" => {
            if args.len() != 1 {
                return None;
            }
            let a = args[0].trim();
            let rest = a.strip_prefix("new URL(")?;
            let ua = split_call_args(rest)?;
            if ua.len() != 2 || ua[1].trim() != "import.meta.url" {
                return None;
            }
            let rel = eval_path_expr(&ua[0])?;
            if rel.starts_with('/') {
                return None;
            }
            Some(fp::join(&[".", &rel]))
        }
        _ => None,
    }
}

/// The trailingSlash setting to write.
pub(crate) fn trailing_slash_value(next: &NextConfigData) -> &'static str {
    if next.trailing_slash == "always" {
        "always"
    } else {
        "never"
    }
}

re!(POSTCSS_TAILWIND, r"@tailwindcss/postcss|\btailwindcss\b");

/// Whether a root postcss.config file runs Tailwind.
pub(crate) fn uses_tailwind_postcss(root: &str) -> bool {
    [
        "postcss.config.mjs",
        "postcss.config.js",
        "postcss.config.cjs",
        "postcss.config.ts",
        "postcss.config.mts",
        "postcss.config.cts",
    ]
    .iter()
    .any(|n| {
        std::fs::read(fp::join(&[root, n]))
            .is_ok_and(|d| POSTCSS_TAILWIND.is_match(&String::from_utf8_lossy(&d)))
    })
}

pub(crate) fn compress_value(next: &NextConfigData) -> Option<Json> {
    if next.no_compress {
        return None;
    }
    Some(Json::Object(vec![
        ("brotli".into(), Json::Bool(true)),
        ("gzip".into(), Json::Bool(true)),
    ]))
}

fn strings_json(v: &[String]) -> Json {
    Json::Array(v.iter().map(string).collect())
}

/// The Next-derived values, keyed like the config (Go's map: written in
/// sorted key order).
pub(crate) fn config_values(
    entry: &str,
    next: &NextConfigData,
    base: bool,
) -> BTreeMap<String, Json> {
    let mut opts: BTreeMap<String, Json> = BTreeMap::new();
    if base {
        opts.insert("outDir".into(), string("dist"));
        opts.insert("pagesDir".into(), string("src/pages"));
        opts.insert("publicDir".into(), string("public"));
        opts.insert("minify".into(), Json::Bool(true));
        opts.insert("sourcemap".into(), Json::Bool(false));
        opts.insert(
            "devServer".into(),
            Json::Object(vec![
                ("open".into(), Json::Bool(false)),
                ("port".into(), Json::int(3000)),
            ]),
        );
        if !entry.is_empty() {
            opts.insert("entry".into(), string(entry));
        }
        if !next.view_transition {
            opts.insert("viewTransitions".into(), string("off"));
        }
    }
    if !next.head.is_empty() {
        opts.insert("head".into(), strings_json(&next.head));
    }
    opts.insert("trailingSlash".into(), string(trailing_slash_value(next)));
    if !next.env_dir.is_empty() {
        opts.insert("envDir".into(), string(&next.env_dir));
    }
    if !next.env_prefix.is_empty() {
        opts.insert("envPrefix".into(), strings_json(&next.env_prefix));
    }
    if next.tailwind {
        opts.insert(
            "tailwind".into(),
            Json::Object(vec![("enabled".into(), Json::Bool(true))]),
        );
    }
    if let Some(v) = compress_value(next) {
        opts.insert("compress".into(), v);
    }
    if !next.base_path.is_empty() {
        opts.insert("basePath".into(), string(&next.base_path));
    }
    if !next.redirects.is_empty() {
        opts.insert(
            "redirects".into(),
            Json::Array(next.redirects.iter().map(NextRedirect::json).collect()),
        );
    }
    if !next.rewrites.is_empty() {
        opts.insert(
            "rewrites".into(),
            Json::Array(next.rewrites.iter().map(NextRewrite::json).collect()),
        );
    }
    if !next.headers.is_empty() {
        opts.insert("headers".into(), nextconfig_code::headers_value(next));
    }
    if let Some(v) = nextconfig_code::images_value(next) {
        opts.insert("images".into(), v);
    }
    if !next.site.is_empty() {
        opts.insert(
            "site".into(),
            Json::Object(
                next.site
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
        );
    }
    if !next.server_external_packages.is_empty() {
        opts.insert(
            "serverExternalPackages".into(),
            strings_json(&next.server_external_packages),
        );
    }
    if !next.output_file_tracing_includes.is_empty() {
        opts.insert(
            "outputFileTracingIncludes".into(),
            Json::Object(
                next.output_file_tracing_includes
                    .iter()
                    .map(|(k, v)| (k.clone(), strings_json(v)))
                    .collect(),
            ),
        );
    }
    if !next.output_file_tracing_root.is_empty() {
        opts.insert(
            "outputFileTracingRoot".into(),
            string(&next.output_file_tracing_root),
        );
    }
    if !next.deploy_target.is_empty() {
        opts.insert(
            "deploy".into(),
            Json::Object(vec![("target".into(), string(&next.deploy_target))]),
        );
    }
    if !next.output.is_empty() {
        opts.insert("output".into(), string(&next.output));
    }
    if !next.middleware_runtime.is_empty() {
        opts.insert(
            "ssr".into(),
            Json::Object(vec![(
                "middlewareRuntime".into(),
                string(&next.middleware_runtime),
            )]),
        );
    }
    opts
}

/// The generated krate.config.ts.
pub(crate) fn config_json(entry: &str, next: &NextConfigData) -> Vec<u8> {
    let opts = config_values(entry, next, true);
    let obj = Json::Object(opts.into_iter().collect());
    let mut body = encode(&obj, "", Some("  "));
    let pieces = nextconfig_code::code_pieces(next);
    if pieces.is_empty() {
        return format!("import {{ defineConfig }} from '@krate/core';\n\nexport default defineConfig({body});\n").into_bytes();
    }
    body = nextconfig_code::expand_code_markers(&body, &pieces);
    let mut head = "import { defineConfig } from '@krate/core';\n\n".to_string();
    if let Some(pre) = next
        .preamble
        .as_ref()
        .map(|p| p.build(&nextconfig_code::active_texts(&pieces)))
        .filter(|p| !p.is_empty())
    {
        head = format!("import {{ defineConfig }} from '@krate/core';\n{pre}\n\n");
    }
    format!("{head}export default defineConfig({body});\n").into_bytes()
}
