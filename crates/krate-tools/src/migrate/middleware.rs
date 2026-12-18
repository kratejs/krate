//! Middleware (Go's middleware.go and middleware_inject.go), and the App
//! Router files that sit next to it in nextjs_gaps_a.go and clientlayout.go:
//! static icons, out-of-api route rewrites and "use client" layouts.

use krate_config::json::Json;
use oxc_ast::ast::{Declaration, Expression, Program, Statement};

use super::gojson::{encode, go_quote, string};
use super::jsscan::insert_import_after_directive;
use super::nextconfig::{
    MiddlewareRedirect, NextRewrite, prop, string_value, top_level_init, unparen,
};
use super::nextroutes::{
    NEXT_REQUEST_TYPE, NEXT_RESPONSE_COOKIE_HELPERS, NEXT_SERVER_IMPORT, has_use_client_directive,
    relative_module_path,
};
use super::shell::parses;
use super::types::{FileKind, PlannedFile, Report};
use super::util::{file_exists, fp, is_dir, join, re};
use super::{app_route, planned};

const MIDDLEWARE_CANDIDATES: [&str; 8] = [
    "proxy.ts",
    "proxy.js",
    "src/proxy.ts",
    "src/proxy.js",
    "middleware.ts",
    "middleware.js",
    "src/middleware.ts",
    "src/middleware.js",
];

/// Plans the proxy/middleware file and reports any other candidate.
pub(crate) fn plan_middleware(abs: &str, rep: &mut Report) {
    let found: Vec<&str> = MIDDLEWARE_CANDIDATES
        .iter()
        .copied()
        .filter(|c| file_exists(join(abs, c)))
        .collect();
    let Some(first) = found.first() else {
        return;
    };
    let f = planned_middleware(abs, first, rep);
    rep.files.push(f);
    rep.middleware_node = super::compat::middleware_needs_node(abs, &join(abs, first));
    for other in &found[1..] {
        rep.manual(
            *other,
            format!("{first} and {other} both exist; only {first} was migrated"),
            format!("Next 16 uses proxy.ts and ignores middleware.ts in favor of it; merge any logic from {other} into {first} by hand"),
        );
    }
}

/// The middleware file name Krate loads for a proxy source.
pub(crate) fn middleware_target(source: &str) -> String {
    let base = fp::base(source);
    match base.strip_prefix("proxy") {
        Some(rest) if base.starts_with("proxy.") => {
            fp::join(&[&fp::dir(source), &format!("middleware{rest}")])
        }
        _ => source.to_string(),
    }
}

re!(
    PROXY_FN_EXPORT,
    r"(export\s+(?:async\s+)?function\s+)proxy\b"
);
re!(PROXY_CONST_EXPORT, r"export\s+const\s+proxy\b");
re!(
    MIDDLEWARE_EXPORT,
    r"export\s+(async\s+)?function\s+middleware\b"
);
re!(REQUEST_COOKIES, r"\brequest\.cookies\b");
re!(REQUEST_GEO, r"\brequest\.geo\b");
re!(
    REQUEST_COOKIE_MUTATION,
    r"\brequest\.cookies\.(?:set|delete|clear)\s*\("
);
re!(REQUEST_IP, r"\brequest\.ip\b");
re!(
    CONFIG_EXPORT,
    r"(?s)export\s+const\s+config\s*(?::[^=]+)?=\s*\{"
);

const MATCHER_SHIM: &str = include_str!("assets/matcher-shim.ts");
const MIDDLEWARE_RESPONSE: &str = include_str!("assets/middleware-response.ts");
const REQUEST_SHIMS: &str = include_str!("assets/middleware-request-shims.ts");
const REDIRECT_HELPER: &str = include_str!("assets/redirect-helper.ts");

fn planned_middleware(root: &str, source: &str, rep: &mut Report) -> PlannedFile {
    let mut f = PlannedFile::new(FileKind::Middleware, source, middleware_target(source));
    let path = join(root, source);
    let data = match std::fs::read(&path) {
        Ok(d) => d,
        Err(e) => {
            rep.warn(format!(
                "{source}: could not read middleware: {}",
                super::go_io_error("open", &path, &e)
            ));
            return f;
        }
    };
    let (body, rewrites, manual) = rewrite_next_middleware(&String::from_utf8_lossy(&data));
    f.set_text(body);
    f.rewrites = rewrites;
    for m in manual {
        rep.manual(source, m, "review the middleware behavior after migration");
    }
    f
}

/// Maps Next's Request/Response helpers in middleware onto the web API.
pub(crate) fn rewrite_next_middleware(src: &str) -> (String, Vec<String>, Vec<String>) {
    let (mut rewrites, mut manual) = (Vec::new(), Vec::new());
    let mut src = src.to_string();
    if PROXY_FN_EXPORT.is_match(&src) {
        src = PROXY_FN_EXPORT
            .replace_all(&src, "${1}middleware")
            .into_owned();
        rewrites
            .push("renamed the exported proxy function to middleware (Next 16 proxy)".to_string());
    }
    if PROXY_CONST_EXPORT.is_match(&src) {
        manual.push(
            "arrow-function proxy needs a manual wrapper: export it as middleware".to_string(),
        );
    }
    src = NEXT_REQUEST_TYPE.replace_all(&src, "Request").into_owned();
    for m in REQUEST_COOKIE_MUTATION.find_iter(&src) {
        let line = 1 + src[..m.start()].matches('\n').count();
        manual.push(format!("request.cookies is read-only in migrated middleware (get, getAll, has); set or delete the cookie on the response (line {line})"));
    }
    if src.contains("nextUrl.clone") {
        manual.push("request.nextUrl.clone() needs manual migration".into());
    } else if src.contains("request.nextUrl") {
        src = src.replace("request.nextUrl", "new URL(request.url)");
        rewrites.push("rewrote request.nextUrl to new URL(request.url)".into());
    }
    let mut need_helpers = false;
    if REQUEST_COOKIES.is_match(&src) {
        src = REQUEST_COOKIES
            .replace_all(&src, "__krateCookieJar(request)")
            .into_owned();
        rewrites.push("rewrote request.cookies to a Cookie header shim".into());
        need_helpers = true;
    }
    if REQUEST_GEO.is_match(&src) {
        src = REQUEST_GEO
            .replace_all(&src, "__krateGeo(request)")
            .into_owned();
        rewrites.push("rewrote request.geo to proxy-header fields".into());
        need_helpers = true;
    }
    if REQUEST_IP.is_match(&src) {
        src = REQUEST_IP
            .replace_all(&src, "__krateIP(request)")
            .into_owned();
        rewrites.push("rewrote request.ip to proxy-header fields".into());
        need_helpers = true;
    }
    if src.contains("export const middleware") {
        manual.push("arrow-function middleware needs a manual wrapper for matchers".into());
    }
    let (matchers, matcher_found, matcher_err) = middleware_matchers(&src);
    if !matcher_err.is_empty() {
        manual.push(matcher_err);
    }
    let mut import_failed = false;
    src = NEXT_SERVER_IMPORT
        .replace_all(&src, |c: &regex::Captures| {
            for name in c[1].split(',') {
                let n = name.trim();
                let n = n.strip_prefix("type ").unwrap_or(n).trim();
                if !matches!(n, "NextRequest" | "NextResponse" | "Request" | "") {
                    manual.push(format!(
                        "next/server import contains unsupported helper {n}"
                    ));
                    import_failed = true;
                    return c[0].to_string();
                }
            }
            rewrites.push("removed next/server import".into());
            String::new()
        })
        .into_owned();
    if src.contains("from \"next/server\"") || src.contains("from 'next/server'") {
        manual.push("next/server import could not be fully rewritten".into());
    }
    if src.contains("NextResponse") && !import_failed {
        src = insert_import_after_directive(
            &src,
            &format!("{NEXT_RESPONSE_COOKIE_HELPERS}{MIDDLEWARE_RESPONSE}"),
        );
        rewrites.push("added NextResponse shim (redirect, json, next, rewrite, new NextResponse, cookies, request header overrides)".into());
    }
    if !src.contains("NextResponse") {
        rewrites.push("rewrote NextRequest to Request and NextResponse helpers to Response".into());
    }
    if need_helpers {
        src = insert_import_after_directive(&src, REQUEST_SHIMS);
        rewrites.push("added cookie/IP/geo request shims".into());
    }
    if matcher_found {
        match wrap_middleware_matchers(&src, &matchers) {
            Some(r) => {
                src = r;
                rewrites.push("wrapped middleware with translated matcher checks".into());
            }
            None => manual.push("middleware matcher could not be wrapped automatically".into()),
        }
    } else if CONFIG_EXPORT.is_match(&src) && src.contains("matcher") {
        if let Some(r) = wrap_middleware_matchers_dynamic(&src) {
            src = r;
            rewrites.push("wrapped middleware with runtime config.matcher checks".into());
            manual.push("config.matcher is evaluated at runtime; if it is not an array the middleware runs for every request".into());
        }
    }
    if !parses(&src) {
        manual.push("rewritten middleware does not parse; review it manually".into());
    }
    (src, rewrites, manual)
}

/// A static `export const config.matcher` array.
fn middleware_matchers(src: &str) -> (Vec<String>, bool, String) {
    if !src.contains("export const config") {
        return (vec![], false, String::new());
    }
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    let prog = &ret.program;
    for stmt in &prog.body {
        let Statement::ExportDeclaration(exp) = stmt else {
            continue;
        };
        let Declaration::VariableDeclaration(vs) = &exp.declaration else {
            continue;
        };
        for d in &vs.declarations {
            if d.id
                .get_identifier_name()
                .is_none_or(|n| n.as_str() != "config")
            {
                continue;
            }
            let Some(Expression::ObjectExpression(obj)) = d.init.as_ref() else {
                return (
                    vec![],
                    false,
                    "middleware config is not a static object".into(),
                );
            };
            let matcher = prop(obj, "matcher");
            if let Some(s) = matcher
                .map(|m| resolve_matcher_string(m, prog))
                .and_then(string_value)
            {
                return (vec![s], true, String::new());
            }
            let Some(arr) = matcher.and_then(|m| resolve_matcher_array(m, prog, &mut Vec::new()))
            else {
                return (
                    vec![],
                    false,
                    "middleware matcher is not a static array".into(),
                );
            };
            let mut out = Vec::new();
            for el in &arr.elements {
                match el.as_expression().and_then(string_value) {
                    Some(s) => out.push(s),
                    None => {
                        return (
                            vec![],
                            false,
                            "middleware matcher contains a non-static entry".into(),
                        );
                    }
                }
            }
            return (out, true, String::new());
        }
    }
    (vec![], false, String::new())
}

fn resolve_matcher_array<'b, 'a>(
    e: &'b Expression<'a>,
    prog: &'b Program<'a>,
    seen: &mut Vec<String>,
) -> Option<&'b oxc_ast::ast::ArrayExpression<'a>> {
    match e {
        Expression::ArrayExpression(a) => Some(a),
        Expression::ParenthesizedExpression(p) => resolve_matcher_array(&p.expression, prog, seen),
        Expression::Identifier(id) => {
            let name = id.name.as_str().to_string();
            if seen.contains(&name) {
                return None;
            }
            seen.push(name.clone());
            match top_level_init(prog, &name) {
                Some(Some(init)) => resolve_matcher_array(init, prog, seen),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Follows a parenthesised or const-bound matcher to its value.
fn resolve_matcher_string<'b, 'a>(
    e: &'b Expression<'a>,
    prog: &'b Program<'a>,
) -> &'b Expression<'a> {
    let mut e = e;
    for _ in 0..8 {
        match e {
            Expression::ParenthesizedExpression(_) => e = unparen(e),
            Expression::Identifier(id) => {
                // Go keeps the last declaration with the name.
                let mut next = None;
                for stmt in &prog.body {
                    if let Statement::VariableDeclaration(vs) = stmt {
                        for d in &vs.declarations {
                            if d.id
                                .get_identifier_name()
                                .is_some_and(|n| n.as_str() == id.name.as_str())
                            {
                                next = d.init.as_ref();
                            }
                        }
                    }
                }
                match next {
                    Some(n) => e = n,
                    None => return e,
                }
            }
            _ => return e,
        }
    }
    e
}

fn wrap_middleware_matchers_dynamic(src: &str) -> Option<String> {
    if !MIDDLEWARE_EXPORT.is_match(src) {
        return None;
    }
    let mut src = MIDDLEWARE_EXPORT
        .replace_all(src, "${1}function __krateNextMiddleware")
        .into_owned();
    src.push_str(&format!(
        "\nconst __krateMatchers = (typeof config !== \"undefined\" && Array.isArray(config.matcher)) ? config.matcher : [];\n{MATCHER_SHIM}\nexport function middleware(request: Request) {{\n  const pathname = new URL(request.url).pathname;\n  if (__krateMatchers.length && !__krateMatchers.some((m: string) => __krateMatcher(m, pathname))) return;\n  return __krateNextMiddleware(request);\n}}\n"
    ));
    Some(src)
}

fn wrap_middleware_matchers(src: &str, matchers: &[String]) -> Option<String> {
    if !MIDDLEWARE_EXPORT.is_match(src) {
        return None;
    }
    let loc = CONFIG_EXPORT.find(src)?;
    let mut end = object_end(src, loc.end() - 1)?;
    let b = src.as_bytes();
    end += 1;
    for c in [b';', b'\r', b'\n'] {
        if end < b.len() && b[end] == c {
            end += 1;
        }
    }
    let src = format!("{}{}", &src[..loc.start()], &src[end..]);
    let mut src = MIDDLEWARE_EXPORT
        .replace_all(&src, "${1}function __krateNextMiddleware")
        .into_owned();
    let quoted = encode(
        &Json::Array(matchers.iter().map(string).collect()),
        "",
        None,
    );
    let quoted = super::types::go_escape_json(&quoted);
    src.push_str(&format!(
        "\nconst __krateMatchers = {quoted};\n{MATCHER_SHIM}\nexport function middleware(request: Request) {{\n  const pathname = new URL(request.url).pathname;\n  if (!__krateMatchers.some((m: string) => __krateMatcher(m, pathname))) return;\n  return __krateNextMiddleware(request);\n}}\n"
    ));
    Some(src)
}

/// The index of the "}" closing the "{" at start (Go's objectEnd).
fn object_end(src: &str, start: usize) -> Option<usize> {
    let b = src.as_bytes();
    if start >= b.len() || b[start] != b'{' {
        return None;
    }
    let mut depth = 0i32;
    let mut quote = 0u8;
    let (mut line, mut block) = (false, false);
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        if line {
            if c == b'\n' {
                line = false;
            }
        } else if block {
            if c == b'*' && i + 1 < b.len() && b[i + 1] == b'/' {
                block = false;
                i += 1;
            }
        } else if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
        } else {
            match c {
                b'/' if i + 1 < b.len() && b[i + 1] == b'/' => {
                    line = true;
                    i += 1;
                }
                b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                    block = true;
                    i += 1;
                }
                b'\'' | b'"' | b'`' => quote = c,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

const REDIRECT_HELPER_MARKER: &str = "krate migrate: next.config redirect helper";
const REDIRECT_BLOCK_MARKER: &str = "krate migrate: next.config redirects[";

re!(
    MIDDLEWARE_HANDLER,
    r"export\s+(?:async\s+)?function\s+middleware\s*\("
);
re!(PARAM_IDENT, r"^[A-Za-z_$][A-Za-z0-9_$]*$");
re!(RETURN_TYPE, r"^\s*:\s*[\w\s|.\[\]]+$");

/// JSON without HTML escaping.
fn js_json(v: &Json) -> String {
    encode(v, "", None)
}

fn js_conditions(cs: &[super::nextconfig::Condition]) -> String {
    if cs.is_empty() {
        return "[]".into();
    }
    let arr = Json::Array(
        cs.iter()
            .map(|c| {
                let mut o = vec![("type".to_string(), string(&c.type_))];
                if !c.key.is_empty() {
                    o.push(("key".into(), string(&c.key)));
                }
                if !c.value.is_empty() {
                    o.push(("value".into(), string(&c.value)));
                }
                Json::Object(o)
            })
            .collect(),
    );
    js_json(&arr)
}

fn redirect_block(indent: &str, param: &str, r: &MiddlewareRedirect) -> Result<String, String> {
    let js = krate_config::routesource::compile_js(&r.source).map_err(|e| e.msg)?;
    let names = js_json(&Json::Array(js.names.iter().map(string).collect()));
    let mods = js_json(&Json::Object(
        js.mods
            .iter()
            .map(|(k, v)| (k.clone(), string(v)))
            .collect(),
    ));
    let mut sb = String::new();
    sb.push_str(&format!(
        "{indent}// {REDIRECT_BLOCK_MARKER}{}] (a regex Go cannot run in krate.config.ts)\n",
        r.index
    ));
    sb.push_str(&format!("{indent}{{\n"));
    sb.push_str(&format!(
        "{indent}  const __krateRedirect = __krateNextRedirect({param}, {{ pattern: {}, names: {names}, mods: {mods}, destination: {}, status: {}, has: {}, missing: {} }});\n",
        js_json(&string(&js.pattern)),
        js_json(&string(&r.destination)),
        r.status,
        js_conditions(&r.has),
        js_conditions(&r.missing)
    ));
    sb.push_str(&format!(
        "{indent}  if (__krateRedirect) return __krateRedirect;\n"
    ));
    sb.push_str(&format!("{indent}}}\n"));
    Ok(sb)
}

/// The offset after the "{" opening the exported middleware function and
/// the name of its request parameter.
fn body_start(src: &str) -> Option<(usize, String)> {
    let last = MIDDLEWARE_HANDLER.find_iter(src).last()?;
    let open = last.end() - 1;
    let b = src.as_bytes();
    let mut depth = 0i32;
    let mut close_at = None;
    for (i, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    close_at = Some(i);
                }
            }
            _ => {}
        }
        if close_at.is_some() {
            break;
        }
    }
    let close_at = close_at?;
    let mut first = &src[open + 1..close_at];
    if let Some(i) = first.find([',', ':', '=', '?']) {
        first = &first[..i];
    }
    let param = first.trim().to_string();
    if !PARAM_IDENT.is_match(&param) {
        return None;
    }
    let brace = src[close_at..].find('{')?;
    let between = &src[close_at + 1..close_at + brace];
    if !between.trim().is_empty() && !RETURN_TYPE.is_match(between) {
        return None;
    }
    Some((close_at + brace + 1, param))
}

/// Writes the redirects the config cannot express into the middleware.
pub(crate) fn inject_middleware_redirects(
    abs: &str,
    rep: &mut Report,
    reds: &[MiddlewareRedirect],
) {
    if reds.is_empty() {
        return;
    }
    let idx = rep
        .files
        .iter()
        .position(|f| f.kind == FileKind::Middleware);
    let (mut src, created) = match idx {
        Some(i) => (rep.files[i].text(), false),
        None => (
            "export function middleware(request: Request) {\n  return;\n}\n".to_string(),
            true,
        ),
    };
    let Some((at, param)) = body_start(&src) else {
        for r in reds {
            rep.manual(
                "next.config",
                format!("redirects[{}] source {} uses a regex Go cannot run and the middleware's function signature could not be edited safely; it was not translated", r.index, go_quote(&r.source)),
                "add the redirect to middleware.ts by hand: check new URL(request.url).searchParams, headers or cookies and return Response.redirect(...)",
            );
        }
        return;
    };
    let mut blocks = String::new();
    let mut done = Vec::new();
    for r in reds {
        match redirect_block("  ", &param, r) {
            Ok(b) => {
                blocks.push_str(&b);
                done.push(r);
            }
            Err(e) => rep.manual(
                "next.config",
                format!(
                    "redirects[{}] source {}: {e}; it was not translated",
                    r.index,
                    go_quote(&r.source)
                ),
                "write the redirect into middleware.ts by hand",
            ),
        }
    }
    if done.is_empty() {
        return;
    }
    src = format!("{}\n{blocks}{}", &src[..at], &src[at..]);
    if !src.contains(REDIRECT_HELPER_MARKER) {
        src = insert_import_after_directive(&src, REDIRECT_HELPER);
    }
    let note = format!(
        "{} next.config redirect(s) use a regex Go cannot run; they were written as marked blocks at the start of the middleware function (they run after the redirects in krate.config.ts)",
        done.len()
    );
    let _ = created;
    let target = match idx {
        None => {
            let target = if is_dir(fp::join(&[abs, "src", "app"]))
                || is_dir(fp::join(&[abs, "src", "pages"]))
            {
                "src/middleware.ts"
            } else {
                "middleware.ts"
            };
            let mut f = PlannedFile::new(FileKind::Middleware, "", target).with_content(src);
            f.rewrites.push(note);
            rep.files.push(f);
            target.to_string()
        }
        Some(i) => {
            rep.files[i].set_text(src);
            rep.files[i].rewrites.push(note);
            rep.files[i].target.clone()
        }
    };
    for r in done {
        rep.note(format!("next.config redirects[{}] ({}) uses a regex krate.config.ts cannot express; it is a marked block in {target}", r.index, r.source));
    }
}

re!(ICON_STEM, r"^(icon|apple-icon)\d*$");

fn icon_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        ".ico" => "image/x-icon",
        ".png" => "image/png",
        ".svg" => "image/svg+xml",
        ".jpg" | ".jpeg" => "image/jpeg",
        _ => return None,
    })
}

/// favicon.ico, icon.* and apple-icon.* static images: copied to public/
/// and, at the app root, linked from the site head.
pub(crate) fn plan_static_icon(root: &str, prefix: &str, rel: &str, rep: &mut Report) -> bool {
    let name = fp::base(rel);
    let ext = fp::ext(&name).to_ascii_lowercase();
    let stem = name[..name.len() - fp::ext(&name).len()].to_string();
    let Some(mime) = icon_mime(&ext) else {
        return false;
    };
    let is_favicon = name == "favicon.ico";
    if !is_favicon && !ICON_STEM.is_match(&stem) {
        return false;
    }
    if stem.starts_with("apple-icon") && !matches!(ext.as_str(), ".png" | ".jpg" | ".jpeg") {
        return false;
    }
    let (url_route, _) = app_route(&fp::dir(rel));
    let source = format!("{prefix}/{rel}");
    let target = if url_route != "." && !url_route.is_empty() {
        format!("{url_route}/{name}")
    } else {
        name.clone()
    };
    let path = join(root, &source);
    let data = match std::fs::read(&path) {
        Ok(d) => d,
        Err(e) => {
            rep.warn(format!(
                "{source}: could not read source: {}",
                super::go_io_error("open", &path, &e)
            ));
            return true;
        }
    };
    let mut rewrites = vec!["copied unchanged".to_string()];
    let href = format!("/{target}");
    let link_rel = if stem.starts_with("apple-icon") {
        "apple-touch-icon"
    } else {
        "icon"
    };
    if url_route == "." || url_route.is_empty() {
        rep.head_links.push(format!(
            "<link rel=\"{link_rel}\" href=\"{href}\" type=\"{mime}\">"
        ));
        rewrites.push(format!("added a <{link_rel}> link to the site head config"));
    } else {
        rep.warn(format!("{source}: copied to public/{target}, but only app-root icons are linked; add a <link rel=\"{link_rel}\" href=\"{href}\"> to that segment's layout or page"));
    }
    let mut f =
        PlannedFile::new(FileKind::Public, &source, format!("public/{target}")).with_content(data);
    f.rewrites = rewrites;
    rep.files.push(f);
    true
}

/// The rewrite that keeps a route handler's Next.js URL answering after it
/// moves under /api; None for the app root.
pub(crate) fn route_rewrite(url_route: &str, api_path: &str) -> Option<NextRewrite> {
    if url_route.is_empty() || url_route == "." {
        return None;
    }
    Some(NextRewrite {
        source: format!("/{}", rewrite_segments(url_route).join("/")),
        destination: format!("/api/{}", rewrite_segments(api_path).join("/")),
        ..Default::default()
    })
}

fn rewrite_segments(p: &str) -> Vec<String> {
    p.split('/')
        .map(|seg| {
            if seg.starts_with("[[...") && seg.ends_with("]]") {
                format!(":{}*", &seg[5..seg.len() - 2])
            } else if seg.starts_with("[...") && seg.ends_with(']') {
                format!(":{}+", &seg[4..seg.len() - 1])
            } else if seg.starts_with('[') && seg.ends_with(']') {
                format!(":{}", &seg[1..seg.len() - 1])
            } else {
                seg.to_string()
            }
        })
        .collect()
}

re!(
    PACKAGE_IMPORT_SPEC,
    r#"(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?[^'"\n;]*?\bfrom[ \t]*["']([^"'./][^"']*)["']"#
);
re!(EXPORT_DEFAULT, r"\bexport\s+default\b");

/// Whether a "use client" layout imports a component package.
fn client_layout_uses_packages(src: &str) -> bool {
    for m in PACKAGE_IMPORT_SPEC.captures_iter(src) {
        if m[0].trim().starts_with("import type") {
            continue;
        }
        let spec = &m[1];
        if spec == "react"
            || spec == "react-dom"
            || spec.starts_with("react/")
            || spec.starts_with("react-dom/")
            || spec.starts_with("@krate/")
            || spec.starts_with("next/")
            || spec.starts_with("@/")
            || spec.starts_with("~/")
        {
            continue;
        }
        return true;
    }
    false
}

/// Plans a layout; a "use client" layout that uses component packages is
/// split into a client component and an async layout that renders it.
pub(crate) fn plan_layout(
    root: &str,
    source: &str,
    target: &str,
    ext: &str,
    prefix: &str,
    rep: &mut Report,
) {
    let mut f = planned(root, source, target, FileKind::Layout, rep);
    let src = f.text();
    if !has_use_client_directive(&src)
        || !client_layout_uses_packages(&src)
        || !EXPORT_DEFAULT.is_match(&src)
    {
        rep.files.push(f);
        return;
    }
    let shell = format!(
        "src/migrated/{}{}",
        prefix.strip_prefix("src/").unwrap_or(prefix),
        source.strip_prefix(prefix).unwrap_or(source)
    );
    f.kind = FileKind::Asset;
    f.target = shell.clone();
    f.rewrites.push(format!(
        "\"use client\" layout: copied as a client component; {target} renders it around the page"
    ));
    rep.files.push(f);
    let module = relative_module_path(target, &shell);
    let module = module.strip_suffix(ext).unwrap_or(&module);
    let mut body = format!(
        "import ClientLayout from \"{module}\";\n\n// The original \"use client\" layout renders as a client component, as in Next.js.\nexport default async function Layout({{ children }}: {{ children?: any }}) {{\n  return <ClientLayout>{{children}}</ClientLayout>;\n}}\n"
    );
    if ext == ".jsx" || ext == ".js" {
        body = body.replacen("{ children }: { children?: any }", "{ children }", 1);
    }
    let mut lf = PlannedFile::new(FileKind::Layout, "", target).with_content(body);
    lf.rewrites.push(format!(
        "generated an async layout around the \"use client\" layout {shell}"
    ));
    lf.dependencies.push(shell.clone());
    rep.files.push(lf);
    rep.note(format!("{source} is a \"use client\" layout that uses component packages: it was copied to {shell} and {target} is an async layout that renders it, so pages below it render per request"));
}
