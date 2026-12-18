//! list_middleware (Go's scanMiddleware, toolListMiddleware and
//! matcher.go): the project middleware, its matchers and the config's
//! redirects, rewrites and headers.

use oxc_ast::ast::{
    ArrayExpressionElement, Declaration, Expression, ObjectPropertyKind, PropertyKey, Statement,
};
use serde::Serialize;
use serde_json::{Value, json};

use super::service::Service;
use super::tools::{ToolResult, arg_str, error, json_result};

#[derive(Serialize)]
struct MiddlewareInfo {
    file: String,
    handler: String,
    matchers: Vec<String>,
    #[serde(rename = "hasMatcher")]
    has_matcher: bool,
    exports: Vec<String>,
}

fn key_name(k: &PropertyKey) -> Option<String> {
    match k {
        PropertyKey::StaticIdentifier(i) => Some(i.name.to_string()),
        PropertyKey::StringLiteral(s) => Some(crate::migrate::util::jss(s.value)),
        _ => None,
    }
}

/// Go's matcherSources: the string sources of a matcher value.
fn matcher_sources(e: &Expression) -> Vec<String> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => vec![crate::migrate::util::jss(s.value)],
        Expression::ArrayExpression(a) => a
            .elements
            .iter()
            .filter_map(ArrayExpressionElement::as_expression)
            .flat_map(matcher_sources)
            .collect(),
        Expression::ObjectExpression(o) => o
            .properties
            .iter()
            .find_map(|p| match p {
                ObjectPropertyKind::ObjectProperty(p)
                    if key_name(&p.key).as_deref() == Some("source") =>
                {
                    Some(matcher_sources(&p.value))
                }
                _ => None,
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Go's compileMiddlewareMatcher: a Next.js-style path pattern as an
/// ECMAScript-flavoured, case-insensitive regex.
fn compile_matcher(src: &str) -> Result<fancy_regex::Regex, String> {
    if !src.starts_with('/') {
        return Err(format!(
            "middleware matcher \"{src}\" must start with \"/\""
        ));
    }
    let esc = |c: &str| {
        let mut b = String::new();
        for r in c.chars() {
            if r".*+?^${}()|[]\/".contains(r) {
                b.push('\\');
            }
            b.push(r);
        }
        b
    };
    let b = src.as_bytes();
    let n = b.len();
    let is_word = |c: u8| c == b'_' || c.is_ascii_alphanumeric();
    let group = |i: usize| -> (String, usize) {
        let (mut depth, mut k) = (0i32, i);
        while k < n {
            let ch = b[k];
            if ch == b'\\' {
                k += 2;
                continue;
            }
            if ch == b'(' {
                depth += 1;
            } else if ch == b')' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            k += 1;
        }
        let end = k.min(n);
        if i + 1 > end {
            return (String::new(), end + 1);
        }
        (src[i + 1..end].to_string(), k + 1)
    };
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let mut c = b[i];
        let mut prefix = String::new();
        if (c == b'/' || c == b'.') && i + 1 < n && (b[i + 1] == b':' || b[i + 1] == b'(') {
            prefix = (c as char).to_string();
            i += 1;
            c = b[i];
        }
        if c == b':' || c == b'(' {
            let mut pattern = String::new();
            if c == b':' {
                let mut j = i + 1;
                while j < n && is_word(b[j]) {
                    j += 1;
                }
                i = j;
                if i < n && b[i] == b'(' {
                    (pattern, i) = group(i);
                }
            } else {
                (pattern, i) = group(i);
            }
            let mut m = 0u8;
            if i < n && matches!(b[i], b'*' | b'+' | b'?') {
                m = b[i];
                i += 1;
            }
            let body = if pattern.is_empty() {
                r"[^\/]+?".to_string()
            } else {
                pattern
            };
            let p = if prefix.is_empty() {
                String::new()
            } else {
                esc(&prefix)
            };
            let sep = if prefix.is_empty() {
                "/"
            } else {
                prefix.as_str()
            };
            match m {
                b'*' => out.push_str(&format!("(?:{p}({body}(?:{}{body})*))?", esc(sep))),
                b'+' => out.push_str(&format!("{p}({body}(?:{}{body})*)", esc(sep))),
                b'?' => out.push_str(&format!("(?:{p}({body}))?")),
                _ => out.push_str(&format!("{p}({body})")),
            }
            continue;
        }
        if c == b'*' {
            out.push_str(".*");
            i += 1;
            continue;
        }
        let ch = src[i..].chars().next().unwrap_or('\0');
        out.push_str(&esc(&ch.to_string()));
        i += ch.len_utf8();
    }
    fancy_regex::Regex::new(&format!(r"(?i)^{out}\/?$")).map_err(|e| e.to_string())
}

/// Go's matcherMatches: no matcher runs everywhere.
fn matcher_matches(sources: &[String], p: &str) -> Result<bool, String> {
    if sources.is_empty() {
        return Ok(true);
    }
    for src in sources {
        if compile_matcher(src)?
            .is_match(p)
            .map_err(|e| e.to_string())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Service {
    /// Go's scanMiddleware.
    fn scan_middleware(&self) -> Option<MiddlewareInfo> {
        for rel in [
            "middleware.ts",
            "src/middleware.ts",
            "middleware.js",
            "src/middleware.js",
        ] {
            let Ok((abs, _)) = self.resolve_project_path(rel) else {
                continue;
            };
            let Ok(src) = std::fs::read_to_string(&abs) else {
                continue;
            };
            let mut mi = MiddlewareInfo {
                file: rel.into(),
                handler: "none".into(),
                matchers: Vec::new(),
                has_matcher: false,
                exports: Vec::new(),
            };
            let alloc = oxc_allocator::Allocator::default();
            let ret = oxc_parser::Parser::new(&alloc, &src, oxc_span::SourceType::tsx()).parse();
            if ret.diagnostics.has_errors() {
                return Some(mi);
            }
            let mut exports = std::collections::BTreeSet::new();
            for st in &ret.program.body {
                match st {
                    Statement::ExportDefaultDeclaration(_) => {
                        exports.insert("default".to_string());
                    }
                    Statement::ExportDeclaration(e) => match &e.declaration {
                        Declaration::FunctionDeclaration(f) => {
                            exports.insert(
                                f.id.as_ref().map_or(String::new(), |i| i.name.to_string()),
                            );
                        }
                        Declaration::VariableDeclaration(v) => {
                            for d in &v.declarations {
                                let name =
                                    d.id.get_binding_identifier()
                                        .map_or(String::new(), |i| i.name.to_string());
                                exports.insert(name.clone());
                                let Some(init) = &d.init else { continue };
                                match name.as_str() {
                                    "config" => {
                                        if let Expression::ObjectExpression(o) =
                                            init.without_parentheses()
                                        {
                                            for p in &o.properties {
                                                if let ObjectPropertyKind::ObjectProperty(p) = p
                                                    && key_name(&p.key).as_deref()
                                                        == Some("matcher")
                                                {
                                                    mi.has_matcher = true;
                                                    mi.matchers.extend(matcher_sources(&p.value));
                                                }
                                            }
                                        }
                                    }
                                    "matcher" => {
                                        mi.has_matcher = true;
                                        mi.matchers.extend(matcher_sources(init));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            mi.handler = if exports.contains("middleware") {
                "middleware"
            } else if exports.contains("default") {
                "default"
            } else {
                "none"
            }
            .into();
            mi.exports = exports.into_iter().collect();
            return Some(mi);
        }
        None
    }

    /// The middleware file a project has (for get_project_metadata).
    pub(super) fn middleware_file(&self) -> Option<String> {
        self.scan_middleware().map(|m| m.file)
    }

    pub(super) fn list_middleware(&self, a: &Value) -> ToolResult {
        let cfg = match self.config() {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let mut out = serde_json::Map::new();
        match self.scan_middleware() {
            None => {
                out.insert("middleware".into(), Value::Null);
                out.insert(
                    "note".into(),
                    "no middleware.ts/js at the project root or in src/".into(),
                );
            }
            Some(mw) => {
                if !mw.has_matcher {
                    out.insert(
                        "scope".into(),
                        "no matcher: runs for every request the server forwards except static asset files".into(),
                    );
                }
                let test = arg_str(a, "path");
                if !test.is_empty() {
                    match matcher_matches(&mw.matchers, &test) {
                        Ok(ok) => {
                            out.insert("pathCheck".into(), json!({ "path": test, "runs": ok }));
                        }
                        Err(e) => return error(format!("matcher: {e}")),
                    }
                }
                out.insert(
                    "middleware".into(),
                    serde_json::to_value(&mw).unwrap_or_default(),
                );
            }
        }
        let rd: Vec<Value> = cfg
            .redirects
            .iter()
            .map(|r| {
                let mut m = json!({ "source": r.source, "destination": r.destination });
                if r.permanent {
                    m["permanent"] = true.into();
                }
                m
            })
            .collect();
        let rw: Vec<Value> = cfg
            .rewrites
            .iter()
            .map(|r| json!({ "source": r.source, "destination": r.destination }))
            .collect();
        let hd: Vec<Value> = cfg
            .headers
            .iter()
            .map(|h| json!({ "source": h.source, "headers": h.headers.0.as_ref().map_or(0, |m| m.len()) }))
            .collect();
        out.insert(
            "configRedirects".into(),
            if rd.is_empty() {
                Value::Null
            } else {
                rd.into()
            },
        );
        out.insert("configRewrites".into(), rw.into());
        out.insert("configHeaders".into(), hd.into());
        json_result(Value::Object(out))
    }
}
