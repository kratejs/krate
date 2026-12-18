//! next/navigation, next/dynamic, next/script, next/server, next/cache,
//! next/headers and next/og imports (Go's nextroutes.go), and next/router
//! and next/error (nextrouter.go).

use std::collections::HashSet;

use super::jsscan::{insert_import_after_directive, match_paren};
use super::nextscript::{rewrite_next_cache, rewrite_next_script};
use super::shell::parses;
use super::types::{FileKind, ManualItem, PlannedFile, Report};
use super::util::{fp, re};

/// Maps next/navigation, next/dynamic, next/script, next/server after(),
/// next/cache, next/headers and next/og onto Krate modules.
pub(crate) fn rewrite_next_module_imports(rep: &mut Report) {
    let mut manual: Vec<ManualItem> = Vec::new();
    let mut drops: Vec<(String, &'static str)> = Vec::new();
    for f in rep.files.iter_mut() {
        if f.content.is_empty() || f.kind == FileKind::Public {
            continue;
        }
        let mut src = f.text();
        if src.contains("next/navigation") {
            let (rewritten, rewrites, items) = rewrite_next_navigation_imports(&src);
            src = rewritten;
            f.rewrites.extend(rewrites);
            for item in items {
                manual.push(ManualItem::new(&f.source, item.reason, item.hint));
            }
        }
        if src.contains("next/dynamic") {
            match rewrite_next_dynamic(&src, is_ts_source(&f.source)) {
                Some((rewritten, items)) => {
                    src = rewritten;
                    f.rewrites.push("rewrote next/dynamic to React lazy (ssr: false renders the loading fallback on the server and mounts the component in the browser)".into());
                    for item in items {
                        manual.push(ManualItem::new(
                            &f.source,
                            item,
                            "verify lazy loading behavior",
                        ));
                    }
                }
                None => manual.push(ManualItem::new(
                    &f.source,
                    "next/dynamic import could not be rewritten automatically",
                    "declare a lazy component with React lazy()",
                )),
            }
        }
        if src.contains("next/script") {
            let (rewritten, rewrites, items) = rewrite_next_script(&src);
            src = rewritten;
            f.rewrites.extend(rewrites);
            for item in items {
                manual.push(ManualItem::new(
                    &f.source,
                    item,
                    "see the next/script section of the migration guide",
                ));
            }
        }
        if !f
            .kind
            .is(&[FileKind::Api, FileKind::StaticRoute, FileKind::Middleware])
            && src.contains("next/server")
        {
            if let Some(rewritten) = rewrite_next_server_after(&src) {
                src = rewritten;
                f.rewrites.push("mapped next/server after() to @krate/runtime/server: it runs after the response is sent".into());
                if !src.contains("next/server") {
                    drops.push((
                        f.source.clone(),
                        "next/server request/response helpers need a Request/Response migration",
                    ));
                }
            }
        }
        if src.contains("next/cache") {
            let (rewritten, rewrites, items) = rewrite_next_cache(&src);
            src = rewritten;
            f.rewrites.extend(rewrites);
            for mut item in items {
                item.source = f.source.clone();
                manual.push(item);
            }
        }
        if src.contains("next/headers") {
            if src.contains("draftMode") {
                manual.push(ManualItem::new(
                    &f.source,
                    "draftMode from next/headers is not migrated",
                    "use the Krate action/server context",
                ));
            }
            src = replace_module(&src, "next/headers", "@krate/runtime/server");
            f.rewrites
                .push("rewrote next/headers imports to @krate/runtime/server".into());
        }
        if src.contains("next/og") {
            src = replace_module(&src, "next/og", "@krate/runtime/og");
            f.rewrites
                .push("rewrote next/og to @krate/runtime/og".into());
        }
        f.set_text(src);
    }
    // Go appends manual items while it walks the files and drops the
    // next/server item in between; dropping it from the earlier items and
    // the ones collected so far gives the same list.
    for (source, reason) in &drops {
        drop_manual(rep, source, reason);
        manual.retain(|m| !(m.source == *source && m.reason == *reason));
    }
    rep.manual.extend(manual);
}

re!(
    NEXT_NAVIGATION_IMPORT,
    r#"(?m)^([ \t]*)import[ \t]+(type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+(["'])next/navigation["'][ \t]*;?"#
);

fn navigation_hook(name: &str) -> bool {
    matches!(
        name,
        "usePathname"
            | "useSearchParams"
            | "useParams"
            | "useRouter"
            | "useSelectedLayoutSegment"
            | "useSelectedLayoutSegments"
    )
}

fn navigation_signal(name: &str) -> bool {
    matches!(
        name,
        "notFound" | "redirect" | "permanentRedirect" | "forbidden" | "unauthorized"
    )
}

fn navigation_unsupported(name: &str) -> Option<&'static str> {
    Some(match name {
        "RedirectType" => {
            "RedirectType is not available; redirect(url) always replaces the document"
        }
        "unstable_rethrow" => {
            "unstable_rethrow is not available; Krate's signals pass through try/catch blocks that rethrow"
        }
        "useServerInsertedHTML" => {
            "useServerInsertedHTML is not available; render <Head> tags instead"
        }
        "useLinkStatus" => {
            "useLinkStatus is not available; read getNavigationState().status from @krate/runtime"
        }
        "ReadonlyURLSearchParams" => "ReadonlyURLSearchParams is a type only; use URLSearchParams",
        _ => return None,
    })
}

/// Points next/navigation imports at @krate/runtime and
/// @krate/runtime/server.
pub(crate) fn rewrite_next_navigation_imports(src: &str) -> (String, Vec<String>, Vec<ManualItem>) {
    let client = has_use_client_directive(src);
    let signal_module = if client {
        "@krate/runtime"
    } else {
        "@krate/runtime/server"
    };
    let mut manual = Vec::new();
    let mut rewrites = Vec::new();
    let mut out = NEXT_NAVIGATION_IMPORT
        .replace_all(src, |m: &regex::Captures| {
            let indent = &m[1];
            let type_only = m.get(2).map_or("", |g| g.as_str().trim());
            let quote = &m[4];
            let (mut hooks, mut signals, mut rest) = (Vec::new(), Vec::new(), Vec::new());
            for spec in m[3].split(',') {
                let spec = spec.trim();
                if spec.is_empty() {
                    continue;
                }
                let mut name = spec.strip_prefix("type ").unwrap_or(spec).trim();
                if let Some(i) = name.find(" as ") {
                    name = name[..i].trim();
                }
                if navigation_hook(name) {
                    hooks.push(spec);
                } else if navigation_signal(name) {
                    signals.push(spec);
                } else {
                    rest.push(spec);
                    let reason = navigation_unsupported(name)
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            format!("{name} from next/navigation has no Krate equivalent")
                        });
                    manual.push(ManualItem::new(
                        "",
                        reason,
                        "see the Next.js migration guide",
                    ));
                }
            }
            let mut prefix = format!("{indent}import ");
            if !type_only.is_empty() {
                prefix.push_str("type ");
            }
            let mut lines = Vec::new();
            if !hooks.is_empty() {
                lines.push(format!(
                    "{prefix}{{ {} }} from {quote}@krate/runtime{quote};",
                    hooks.join(", ")
                ));
            }
            if !signals.is_empty() {
                lines.push(format!(
                    "{prefix}{{ {} }} from {quote}{signal_module}{quote};",
                    signals.join(", ")
                ));
            }
            if !rest.is_empty() {
                lines.push(format!(
                    "{prefix}{{ {} }} from {quote}next/navigation{quote};",
                    rest.join(", ")
                ));
            }
            lines.join("\n")
        })
        .into_owned();
    if out != src {
        let mut mods = signal_module.to_string();
        if signal_module != "@krate/runtime" {
            mods.push_str(" and @krate/runtime");
        }
        rewrites.push(format!("rewrote next/navigation imports to {mods}"));
    }
    if out.contains("next/navigation") && !NEXT_NAVIGATION_IMPORT.is_match(&out) {
        out = replace_module(&out, "next/navigation", "@krate/runtime");
        rewrites.push("rewrote the next/navigation namespace import to @krate/runtime".into());
    }
    (out, rewrites, manual)
}

/// Whether src starts with a "use client" directive (comments and blank
/// lines may precede it).
pub(crate) fn has_use_client_directive(src: &str) -> bool {
    for line in src.split('\n') {
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue;
        }
        return matches!(
            t,
            "\"use client\";" | "\"use client\"" | "'use client';" | "'use client'"
        );
    }
    false
}

re!(NEXT_DYNAMIC_WORD, r"\bdynamic\b");
re!(
    NEXT_DYNAMIC_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+dynamic[ \t]+from[ \t]+["']next/dynamic["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(
    REACT_NAMED_IMPORT,
    r#"import\s*\{([^}]*)\}\s*from\s*["']react["']"#
);
re!(
    DYNAMIC_DECL,
    r"^(?:export[ \t]+)?(?:const|let|var)[ \t]+([A-Za-z_$][\w$]*)"
);
re!(
    DYNAMIC_OPTION_KEY,
    r"(?s)^\s*([A-Za-z_$][\w$]*)\s*(?::\s*(.*))?$"
);
re!(
    THEN_BARE_COMPONENT,
    r"(?s)^(import\(.*?\))\.then\(\s*\(\s*([A-Za-z_$][\w$]*)?\s*\)\s*=>\s*([A-Za-z_$][\w$]*)\s*\)$"
);
re!(
    THEN_PICK_EXPORT,
    r"(?s)^(import\(.*?\))\.then\(\s*\(?\s*([A-Za-z_$][\w$]*)\s*\)?\s*=>\s*([A-Za-z_$][\w$]*)\.([A-Za-z_$][\w$]*)\s*\)$"
);
re!(ARROW_NO_PARAMS, r"(?s)^(?:async\s+)?\(\s*\)\s*=>\s*(.*)$");
re!(COMPONENT_NAME, r"^[A-Z][\w$]*$");

#[derive(Default, Debug, Clone)]
struct DynamicCall {
    start: usize,
    end: usize,
    type_args: String,
    loader: String,
    options: String,
    has_options: bool,
}

fn find_dynamic_call(src: &str, from: usize) -> Option<DynamicCall> {
    let b = src.as_bytes();
    for loc in NEXT_DYNAMIC_WORD.find_iter(&src[from..]) {
        let start = from + loc.start();
        if start > 0 && (b[start - 1] == b'.' || b[start - 1] == b'$') {
            continue;
        }
        let mut i = start + "dynamic".len();
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        let mut type_args = String::new();
        if i < b.len() && b[i] == b'<' {
            let Some(j) = skip_type_args(src, i) else {
                continue;
            };
            type_args = src[i..j].to_string();
            i = j;
            while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
                i += 1;
            }
        }
        if i >= b.len() || b[i] != b'(' {
            continue;
        }
        let mut c = DynamicCall {
            start,
            type_args,
            ..Default::default()
        };
        match top_level_args(src, i + 1) {
            None => {
                let Some(depth_end) = match_paren(src, i) else {
                    continue;
                };
                c.end = depth_end + 1;
                c.loader = src[i + 1..depth_end].trim().to_string();
                return Some(c);
            }
            Some((comma, end)) => {
                c.end = end + 1;
                c.loader = src[i + 1..comma].trim().to_string();
                let opts = src[comma + 1..end].trim();
                c.options = opts.strip_suffix(',').unwrap_or(opts).trim().to_string();
                c.has_options = true;
                return Some(c);
            }
        }
    }
    None
}

fn skip_type_args(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut depth = 0i32;
    for j in i..b.len() {
        match b[j] {
            b'<' => depth += 1,
            b'>' => {
                if j > 0 && b[j - 1] == b'=' {
                    continue;
                }
                depth -= 1;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            b';' => return None,
            _ => {}
        }
    }
    None
}

/// The top-level properties of an options object literal as key and value
/// text, in source order (later keys win as in Go's map).
fn dynamic_options(text: &str) -> Option<Vec<(String, String)>> {
    let t = text.trim();
    if t.len() < 2 || !t.starts_with('{') || !t.ends_with('}') {
        return None;
    }
    let body = &t[1..t.len() - 1];
    let bb = body.as_bytes();
    let mut props: Vec<(String, String)> = Vec::new();
    let flush = |props: &mut Vec<(String, String)>, part: &str| -> bool {
        let part = part.trim();
        if part.is_empty() {
            return true;
        }
        let Some(m) = DYNAMIC_OPTION_KEY.captures(part) else {
            return false;
        };
        let key = m[1].to_string();
        let mut val = m.get(2).map_or("", |g| g.as_str()).trim().to_string();
        if val.is_empty() {
            val = key.clone();
        }
        props.retain(|(k, _)| *k != key);
        props.push((key, val));
        true
    };
    let (mut depth, mut start) = (0i32, 0usize);
    let mut i = 0;
    while i < bb.len() {
        let c = bb[i];
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                if !flush(&mut props, &body[start..i]) {
                    return None;
                }
                start = i + 1;
            }
            b'"' | b'\'' | b'`' => {
                i += 1;
                while i < bb.len() && bb[i] != c {
                    if bb[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if !flush(&mut props, &body[start.min(body.len())..]) {
        return None;
    }
    Some(props)
}

fn prop<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

const LAZY_MODULE_HELPER: &str = "asLazyModule";

/// Maps next/dynamic onto React lazy(); None when it cannot.
pub(crate) fn rewrite_next_dynamic(src: &str, ts: bool) -> Option<(String, Vec<String>)> {
    if !NEXT_DYNAMIC_IMPORT.is_match(src) {
        return None;
    }
    let mut src = NEXT_DYNAMIC_IMPORT.replace_all(src, "").into_owned();
    let mut need: HashSet<&str> = HashSet::from(["lazy"]);
    let (mut from, mut n) = (0usize, 0usize);
    let mut wrapped = false;
    let mut manual = Vec::new();
    while let Some(c) = find_dynamic_call(&src, from) {
        let (repl, hoist, hoist_at, items, gated) = build_dynamic(&src, &c, n);
        if format!("{repl}{hoist}").contains(&format!("{LAZY_MODULE_HELPER})")) {
            wrapped = true;
        }
        manual.extend(items);
        if gated {
            n += 1;
            need.extend(["useState", "useEffect", "Suspense"]);
            src = format!(
                "{}{}{}{}{}",
                &src[..hoist_at],
                hoist,
                &src[hoist_at..c.start],
                repl,
                &src[c.end..]
            );
            from = c.start + hoist.len() + repl.len();
            continue;
        }
        src = format!("{}{}{}", &src[..c.start], repl, &src[c.end..]);
        from = c.start + repl.len();
    }
    let mut have: HashSet<String> = HashSet::new();
    for m in REACT_NAMED_IMPORT.captures_iter(&src) {
        for name in m[1].split(',') {
            have.insert(name.trim().to_string());
        }
    }
    let names: Vec<&str> = ["Suspense", "lazy", "useEffect", "useState"]
        .into_iter()
        .filter(|n| need.contains(n) && !have.contains(*n))
        .collect();
    if !names.is_empty() {
        src = insert_import_after_directive(
            &src,
            &format!("import {{ {} }} from \"react\";\n", names.join(", ")),
        );
    }
    if wrapped && !src.contains(&format!("function {LAZY_MODULE_HELPER}(")) {
        src = format!(
            "{}\n\n{}",
            src.trim_end_matches('\n'),
            lazy_module_helper_source(ts)
        );
    }
    if !parses(&src) {
        return None;
    }
    Some((src, manual))
}

fn lazy_module_helper_source(ts: bool) -> String {
    let param = if ts { "m: any" } else { "m" };
    format!(
        "// next/dynamic accepts a module or a bare component; lazy() needs {{ default }}.\nfunction {LAZY_MODULE_HELPER}({param}) {{\n  return m && typeof m === \"object\" && \"default\" in m ? m : {{ default: m }};\n}}\n"
    )
}

fn lazy_loader(loader: &str) -> String {
    let l = loader.trim();
    let wrap = || format!("() => ({l})().then({LAZY_MODULE_HELPER})");
    let Some(m) = ARROW_NO_PARAMS.captures(l) else {
        return wrap();
    };
    if l.starts_with("async") {
        return wrap();
    }
    let body = m[1].trim();
    if !body.starts_with("import(") {
        return wrap();
    }
    if !body.contains(".then(") || body.contains("default") {
        return l.to_string();
    }
    if let Some(bare) = THEN_BARE_COMPONENT.captures(body) {
        let a = bare.get(2).map_or("", |g| g.as_str());
        if a != &bare[3] {
            return format!(
                "() => {}.then(() => ({{ default: {} }}))",
                &bare[1], &bare[3]
            );
        }
    }
    if let Some(pick) = THEN_PICK_EXPORT.captures(body) {
        if pick[2] == pick[3] {
            return format!(
                "() => {}.then(({}) => ({{ default: {}.{} }}))",
                &pick[1], &pick[2], &pick[2], &pick[4]
            );
        }
    }
    format!("() => {body}.then({LAZY_MODULE_HELPER})")
}

pub(crate) fn is_ts_source(path: &str) -> bool {
    path.ends_with(".ts") || path.ends_with(".tsx")
}

fn build_dynamic(
    src: &str,
    c: &DynamicCall,
    n: usize,
) -> (String, String, usize, Vec<String>, bool) {
    let lazy_call = format!("lazy{}({})", c.type_args, lazy_loader(&c.loader));
    let props = dynamic_options(&c.options);
    if !c.has_options {
        return (lazy_call, String::new(), 0, vec![], false);
    }
    let Some(props) = props else {
        return (
            lazy_call,
            String::new(),
            0,
            vec!["next/dynamic options are not an object literal and were ignored; use a client-mounted wrapper for ssr: false".into()],
            false,
        );
    };
    let mut manual = Vec::new();
    if prop(&props, "ssr") != Some("false") {
        if prop(&props, "loading").is_some() {
            manual.push(
                "next/dynamic loading option was ignored; show a fallback with Suspense"
                    .to_string(),
            );
        }
        return (lazy_call, String::new(), 0, manual, false);
    }
    let Some((stmt, name)) = dynamic_statement(src, c.start) else {
        return (
            lazy_call,
            String::new(),
            0,
            vec!["next/dynamic with ssr: false is not declared at the top level of the module and was converted to a plain lazy(); move it to a module-level const".into()],
            false,
        );
    };
    let lazy_name = if name.is_empty() {
        format!("KrateLazy{}", n + 1)
    } else {
        format!("{name}Lazy")
    };
    let mut fallback = "null".to_string();
    if let Some(l) = prop(&props, "loading") {
        let (f, items) = dynamic_fallback(l);
        fallback = f;
        manual.extend(items);
    }
    let props_type = if c.type_args.is_empty() {
        "any".to_string()
    } else {
        c.type_args[1..c.type_args.len() - 1].trim().to_string()
    };
    let hoist = format!("const {lazy_name} = {lazy_call};\n");
    let repl = format!(
        "(props: {props_type}) => {{\n  const [mounted, setMounted] = useState(false);\n  useEffect(() => {{ setMounted(true); }}, []);\n  return mounted ? <Suspense fallback={{{fallback}}}><{lazy_name} {{...props}} /></Suspense> : {fallback};\n}}"
    );
    (repl, hoist, stmt, manual, true)
}

fn dynamic_fallback(loading: &str) -> (String, Vec<String>) {
    let l = loading.trim();
    if let Some(m) = ARROW_NO_PARAMS.captures(l) {
        let body = m[1].trim();
        if !body.starts_with('{') {
            return (body.to_string(), vec![]);
        }
    }
    if COMPONENT_NAME.is_match(l) {
        return (format!("<{l} />"), vec![]);
    }
    (
        "null".into(),
        vec!["next/dynamic loading is not an arrow function returning JSX or a component name and was replaced by null; render your fallback in the wrapper".into()],
    )
}

fn line_start_before(src: &str, end: usize) -> usize {
    src[..end].rfind('\n').map_or(0, |i| i + 1)
}

/// The start of the top-level declaration holding the call at idx (above
/// its leading comment) and the declared name.
fn dynamic_statement(src: &str, idx: usize) -> Option<(usize, String)> {
    let b = src.as_bytes();
    let mut line_start = line_start_before(src, idx);
    while line_start >= b.len() || !b[line_start].is_ascii_alphabetic() {
        if line_start == 0 {
            return None;
        }
        line_start = line_start_before(src, line_start - 1);
    }
    let rest = &src[line_start..idx];
    let m = DYNAMIC_DECL.captures(rest);
    let is_default = rest.starts_with("export default");
    if m.is_none() && !is_default {
        return None;
    }
    let mut depth = 0i32;
    for c in rest.bytes() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    let name = m.map(|m| m[1].to_string()).unwrap_or_default();
    let mut at = line_start;
    while at > 0 {
        let prev_start = line_start_before(src, at - 1);
        let prev = src[prev_start..at].trim();
        if prev.starts_with('*') || prev.starts_with("/*") || prev.starts_with("//") {
            at = prev_start;
            continue;
        }
        break;
    }
    Some((at, name))
}

/// The comma starting the second argument and the closing ")" of a call
/// whose "(" ends at start; None for a single argument or unbalanced call.
fn top_level_args(src: &str, start: usize) -> Option<(usize, usize)> {
    let b = src.as_bytes();
    let mut comma: Option<usize> = None;
    let mut depth = 0i32;
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b']' | b'}' => depth -= 1,
            b')' => {
                if depth == 0 {
                    return comma.map(|c| (c, i));
                }
                depth -= 1;
            }
            b',' => {
                if depth == 0 && comma.is_none() {
                    comma = Some(i);
                }
            }
            b'"' | b'\'' | b'`' => {
                let mut j = i + 1;
                while j < b.len() && (c == b'`' || b[j] != b'\n') {
                    if b[j] == b'\\' {
                        j += 1;
                    } else if b[j] == c {
                        i = j;
                        break;
                    }
                    j += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn replace_module(src: &str, module: &str, replacement: &str) -> String {
    let mut s = src.to_string();
    for q in ["\"", "'"] {
        s = s.replace(&format!("{q}{module}{q}"), &format!("{q}{replacement}{q}"));
    }
    s
}

pub(crate) fn relative_module_path(from_target: &str, to_target: &str) -> String {
    let Ok(rel) = fp::rel(&fp::dir(from_target), to_target) else {
        return to_target.to_string();
    };
    let rel = rel.strip_suffix(".ts").unwrap_or(&rel);
    if rel.starts_with('.') {
        rel.to_string()
    } else {
        format!("./{rel}")
    }
}

pub(crate) const NEXT_RESPONSE_COOKIE_HELPERS: &str =
    include_str!("assets/next-response-cookies.ts");
pub(crate) const NEXT_RESPONSE_ROUTE_CLASS: &str = include_str!("assets/next-response-class.ts");

re!(
    pub(crate) NEXT_SERVER_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+["']next/server["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(pub(crate) NEXT_REQUEST_TYPE, r"\bNextRequest\b");
re!(
    REQUEST_COOKIE_WRITE,
    r"\b(?:request|req)\.cookies\.(?:set|delete|clear)\s*\("
);
re!(REQUEST_COOKIES_READ, r"\b(?:request|req)\.cookies\b");
re!(REQUEST_NEXT_URL, r"\b(?:request|req)\.nextUrl\b");

/// Maps the common Next route-handler helpers onto the web Request/Response
/// API of Krate API routes.
pub(crate) fn rewrite_api_server_source(src: &str) -> (String, Vec<String>, Vec<String>) {
    let (mut rewrites, mut manual) = (Vec::new(), Vec::new());
    if src.contains("NextResponse.rewrite") {
        manual.push("NextResponse.rewrite needs a manual API response".to_string());
    }
    if src.contains("NextResponse.next") {
        manual.push("NextResponse.next has no API-route equivalent; return a Response".into());
    }
    for p in [".ip", ".geo"] {
        if src.contains(&format!("request{p}")) || src.contains(&format!("req{p}")) {
            manual.push(format!(
                "NextRequest{p} is not available on a standard Request"
            ));
        }
    }
    if REQUEST_COOKIE_WRITE.is_match(src) {
        manual.push("request.cookies is read-only in Krate (get, getAll, has); set or delete cookies on the response".into());
    }
    if REQUEST_COOKIES_READ.is_match(src) {
        rewrites.push(
            "request.cookies (get, getAll, has) is provided by the Krate API runtime".to_string(),
        );
    }
    if REQUEST_NEXT_URL.is_match(src) {
        rewrites.push(
            "request.nextUrl (URL with basePath and clone()) is provided by the Krate API runtime"
                .into(),
        );
    }
    let mut import_failed = false;
    let mut runtime_imports: Vec<String> = Vec::new();
    let mut src = NEXT_SERVER_IMPORT
        .replace_all(src, |c: &regex::Captures| {
            let (mut unsupported, mut kept) = (Vec::new(), Vec::new());
            for name in c[1].split(',') {
                let spec = name.trim();
                let spec = spec.strip_prefix("type ").unwrap_or(spec).trim();
                let (base, alias) = match spec.split_once(" as ") {
                    Some((a, b)) => (a.trim(), Some(b)),
                    None => (spec.trim(), None),
                };
                match base {
                    "NextRequest" | "Request" | "" => {}
                    "NextResponse" => kept.push(spec.to_string()),
                    "after" | "unstable_after" => runtime_imports.push(match alias {
                        Some(a) => format!("after as {}", a.trim()),
                        None if base == "unstable_after" => "after as unstable_after".into(),
                        None => "after".into(),
                    }),
                    _ => {
                        manual.push(format!(
                            "next/server import contains unsupported helper {base}"
                        ));
                        unsupported.push(spec.to_string());
                        kept.push(spec.to_string());
                        import_failed = true;
                    }
                }
            }
            if !unsupported.is_empty() {
                return format!("import {{ {} }} from \"next/server\";\n", kept.join(", "));
            }
            rewrites.push("removed next/server import".into());
            String::new()
        })
        .into_owned();
    let mut header = String::new();
    if NEXT_REQUEST_TYPE.is_match(&src) {
        src = NEXT_REQUEST_TYPE
            .replace_all(&src, "KrateRequest")
            .into_owned();
        header.push_str("import type { KrateRequest } from \"@krate/runtime/server\";\n");
        rewrites.push("typed NextRequest as KrateRequest (cookies and nextUrl included)".into());
    }
    if !runtime_imports.is_empty() {
        header.push_str(&format!(
            "import {{ {} }} from \"@krate/runtime/server\";\n",
            runtime_imports.join(", ")
        ));
        rewrites.push("mapped next/server after() to @krate/runtime/server: it runs after the response is sent".into());
    }
    if src.contains("NextResponse") && !import_failed {
        header.push('\n');
        header.push_str(NEXT_RESPONSE_COOKIE_HELPERS);
        header.push_str(NEXT_RESPONSE_ROUTE_CLASS);
        rewrites.push("added NextResponse API shim (json, redirect, cookies)".into());
    }
    let src = insert_import_after_directive(&src, &header);
    (src, rewrites, manual)
}

/// Moves after (and unstable_after) out of a value import from next/server
/// into @krate/runtime/server; None when nothing moved.
pub(crate) fn rewrite_next_server_after(src: &str) -> Option<String> {
    let mut changed = false;
    let out = NEXT_SERVER_IMPORT
        .replace_all(src, |c: &regex::Captures| {
            let line = &c[0];
            if line.trim().starts_with("import type") {
                return line.to_string();
            }
            let (mut kept, mut moved) = (Vec::new(), Vec::new());
            for name in c[1].split(',') {
                let spec = name.trim();
                if spec.is_empty() {
                    continue;
                }
                let inner = spec.strip_prefix("type ").unwrap_or(spec).trim();
                let (base, alias) = match inner.split_once(" as ") {
                    Some((a, b)) => (a.trim(), Some(b)),
                    None => (inner.trim(), None),
                };
                if (base != "after" && base != "unstable_after") || spec.starts_with("type ") {
                    kept.push(spec);
                    continue;
                }
                moved.push(match alias {
                    Some(a) => format!("after as {}", a.trim()),
                    None if base == "unstable_after" => "after as unstable_after".into(),
                    None => "after".into(),
                });
            }
            if moved.is_empty() {
                return line.to_string();
            }
            changed = true;
            let mut res = format!(
                "import {{ {} }} from \"@krate/runtime/server\";\n",
                moved.join(", ")
            );
            if !kept.is_empty() {
                res = format!(
                    "import {{ {} }} from \"next/server\";\n{res}",
                    kept.join(", ")
                );
            }
            res
        })
        .into_owned();
    changed.then_some(out)
}

/// Removes the manual items of source with exactly this reason.
pub(crate) fn drop_manual(rep: &mut Report, source: &str, reason: &str) {
    rep.manual
        .retain(|m| !(m.source == source && m.reason == reason));
}

pub(crate) const NEXT_ROUTER_HELPER: &str = "src/migrated/next-router.ts";
pub(crate) const NEXT_ERROR_HELPER: &str = "src/migrated/next-error.tsx";
const NEXT_ROUTER_HELPER_SOURCE: &str = include_str!("assets/next-router.ts");
const NEXT_ERROR_HELPER_SOURCE: &str = include_str!("assets/next-error.tsx");

pub fn next_router_helper_source() -> &'static str {
    NEXT_ROUTER_HELPER_SOURCE
}

re!(
    NEXT_ROUTER_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(type[ \t]+)?(?:([A-Za-z_$][\w$]*)[ \t]*,?[ \t]*)?(?:\{([^}]*)\})?[ \t]*from[ \t]+(["'])next/(router|error)["'][ \t]*;?"#
);
re!(
    NEXT_NAMESPACE_ROUTER,
    r#"(?m)^[ \t]*import[ \t]+(?:\*[ \t]+as[ \t]+[\w$]+[ \t]+from[ \t]+)?["']next/(?:router|error)["']"#
);

/// Points next/router imports at a generated Pages Router helper and
/// next/error at a generated Error component.
pub(crate) fn migrate_next_router(rep: &mut Report) {
    let (mut need_router, mut need_error) = (false, false);
    let mut items: Vec<ManualItem> = Vec::new();
    for f in rep.files.iter_mut() {
        if f.content.is_empty()
            || f.kind
                .is(&[FileKind::Public, FileKind::Package, FileKind::Config])
        {
            continue;
        }
        let src = f.text();
        if !src.contains("next/router") && !src.contains("next/error") {
            continue;
        }
        let r = rewrite_next_router_imports(&src, &f.target);
        if r.used_router {
            need_router = true;
            f.dependencies.push(NEXT_ROUTER_HELPER.into());
        }
        if r.used_error {
            need_error = true;
            f.dependencies.push(NEXT_ERROR_HELPER.into());
        }
        let mut manual = r.manual;
        if NEXT_NAMESPACE_ROUTER.is_match(&r.out) {
            manual.push(format!("a namespace or side-effect import of next/router or next/error was not rewritten; import useRouter or Router from {NEXT_ROUTER_HELPER}"));
        }
        f.set_text(r.out);
        f.rewrites.extend(r.rewrites);
        for m in manual {
            items.push(ManualItem::new(
                &f.source,
                m,
                "see the next/router section of the Next.js migration guide",
            ));
        }
    }
    rep.manual.extend(items);
    fn add_helper(rep: &mut Report, target: &str, body: &str, note: &str) {
        if rep.files.iter().any(|f| f.target == target) {
            return;
        }
        let mut f = PlannedFile::new(FileKind::Asset, "", target).with_content(body);
        f.rewrites.push(note.into());
        rep.files.push(f);
    }
    if need_router {
        add_helper(
            rep,
            NEXT_ROUTER_HELPER,
            NEXT_ROUTER_HELPER_SOURCE,
            "generated next/router helper (useRouter, Router, router.events, withRouter)",
        );
        rep.note(format!("next/router imports now use the generated {NEXT_ROUTER_HELPER}: router.pathname is the URL path rather than the route pattern, router.events fires routeChangeStart/Complete/Error from Krate navigations, and locale fields are unset"));
    }
    if need_error {
        add_helper(
            rep,
            NEXT_ERROR_HELPER,
            NEXT_ERROR_HELPER_SOURCE,
            "generated next/error Error component",
        );
    }
}

struct RouterRewrite {
    out: String,
    rewrites: Vec<String>,
    manual: Vec<String>,
    used_router: bool,
    used_error: bool,
}

fn rewrite_next_router_imports(src: &str, target: &str) -> RouterRewrite {
    let mut r = RouterRewrite {
        out: String::new(),
        rewrites: vec![],
        manual: vec![],
        used_router: false,
        used_error: false,
    };
    let out = NEXT_ROUTER_IMPORT
        .replace_all(src, |m: &regex::Captures| {
            let stmt = &m[0];
            let type_only = m.get(1).is_some_and(|g| !g.as_str().is_empty());
            let def = m.get(2).map_or("", |g| g.as_str());
            let named = m.get(3).map_or("", |g| g.as_str());
            let quote = &m[4];
            let module = &m[5];
            if def.is_empty() && named.trim().is_empty() {
                return stmt.to_string();
            }
            let indent = &stmt[..stmt.len() - stmt.trim_start_matches([' ', '\t']).len()];
            if module == "error" {
                if def.is_empty() || type_only || !named.trim().is_empty() {
                    r.manual.push("only the default Error component of next/error is migrated; the other names were left on next/error".into());
                    return stmt.to_string();
                }
                r.used_error = true;
                r.rewrites.push(format!("next/error Error -> generated {NEXT_ERROR_HELPER}"));
                let p = relative_module_path(target, NEXT_ERROR_HELPER);
                let p = p.strip_suffix(".tsx").unwrap_or(&p);
                return format!("{indent}import {def} from {quote}{p}{quote};");
            }
            let (mut values, mut types, mut rest) = (Vec::new(), Vec::new(), Vec::new());
            if !def.is_empty() && !type_only {
                values.push(if def == "Router" {
                    "Router".to_string()
                } else {
                    format!("Router as {def}")
                });
            }
            for spec in named.split(',') {
                let spec = spec.trim();
                if spec.is_empty() {
                    continue;
                }
                let is_type = type_only || spec.starts_with("type ");
                let name = spec.strip_prefix("type ").unwrap_or(spec).trim();
                let base = name.split_once(" as ").map_or(name, |(a, _)| a.trim());
                if base == "NextRouter" {
                    types.push(name.to_string());
                } else if matches!(base, "useRouter" | "withRouter" | "Router") && !is_type {
                    values.push(name.to_string());
                } else if base == "default" && !is_type {
                    values.push(format!("Router{}", name.strip_prefix("default").unwrap_or(name)));
                } else {
                    rest.push(spec.to_string());
                    r.manual.push(format!("{base} from next/router has no Krate equivalent and was left on next/router"));
                }
                if base == "withRouter" {
                    r.manual.push("withRouter(Component) now renders the component with a router prop; calling useRouter() inside the component is the Krate way".into());
                }
            }
            let helper = relative_module_path(target, NEXT_ROUTER_HELPER);
            let helper = helper.strip_suffix(".ts").unwrap_or(&helper);
            let mut lines = Vec::new();
            if !values.is_empty() {
                lines.push(format!("{indent}import {{ {} }} from {quote}{helper}{quote};", values.join(", ")));
            }
            if !types.is_empty() {
                lines.push(format!("{indent}import type {{ {} }} from {quote}{helper}{quote};", types.join(", ")));
            }
            if !lines.is_empty() {
                r.used_router = true;
            }
            if !rest.is_empty() {
                let kw = if type_only { "import type " } else { "import " };
                lines.push(format!("{indent}{kw}{{ {} }} from {quote}next/router{quote};", rest.join(", ")));
            }
            lines.join("\n")
        })
        .into_owned();
    if r.used_router {
        r.rewrites
            .push(format!("next/router -> generated {NEXT_ROUTER_HELPER}"));
    }
    r.out = out;
    r
}
