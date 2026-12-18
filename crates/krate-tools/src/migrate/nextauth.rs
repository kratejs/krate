//! next-auth v5 to @krate/auth (Go's nextauth.go, nextauth_configref.go and
//! nextauth_middleware.go). next-auth imports next/server, next/headers and
//! next/navigation, so it cannot run under Krate: the config is ported when
//! its shape is supported and everything else is reported.

use std::collections::{BTreeSet, HashMap};

use super::gojson::decode_any;
use super::jsscan::insert_import_after_directive;
use super::nextauth_decl::plan_auth_declaration;
use super::packagedeps::{WalkStep, has_dependency, has_planned_package, walk};
use super::types::{FileKind, ManualItem, PlannedFile, Report};
use super::util::{fp, go_re, is_ident_byte, join, quote_meta, re};
use super::{is_module_source, skip_dir};

pub(crate) const AUTH_DOCS: &str = "https://krate.js.org/docs/features/authentication/";

re!(NEXT_AUTH_SPECIFIER, r#"["']next-auth(?:/[^"']*)?["']"#);
re!(
    NEXT_AUTH_IMPORT,
    r#"(?ms)^([ \t]*import\s+(type\s+)?([^;'"]*?)\s*from\s*)(["'])(next-auth(?:/[^"']*)?)["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(
    AUTH_WRAPPER_CALL,
    r"(?m)(?:\bauth\s*\(\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>|export\s*\{[^}]*\bauth\s+as\s+(?:middleware|proxy|default)\b|export\s+default\s+auth\b)"
);
re!(
    AUTH_CONFIG_FUNCTION,
    r"^\s*(?:async\s+)?(\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>\s*\(\s*\{"
);
re!(JS_IDENT, r"^[A-Za-z_$][\w$]*$");

const AUTH_BUILTIN_PROVIDERS: &str = "apple asgardeo atlassian auth0 authentik bitbucket box cognito coinbase
descope discord dribbble dropbox facebook fusionauth github gitlab google hubspot huggingface kakao keycloak kinde
line linkedin logto mastodon mattermost naver netlify notion okta onelogin orcid osu patreon pinterest reddit roblox
salesforce slack spotify strava twitch twitter webex wikimedia workos yandex zitadel zoho zoom
credentials resend passkey";

fn auth_provider_export(slug: &str) -> Option<String> {
    let special = match slug {
        "42-school" => Some("fortyTwoSchool"),
        "azure-ad-b2c" => Some("azureAdB2c"),
        "duende-identity-server6" => Some("duendeIdentityServer6"),
        "microsoft-entra-id" => Some("microsoftEntraId"),
        _ => None,
    };
    if let Some(s) = special {
        return Some(s.into());
    }
    AUTH_BUILTIN_PROVIDERS
        .split_whitespace()
        .find(|id| *id == slug)
        .map(str::to_string)
}

fn auth_type_export(name: &str) -> Option<&'static str> {
    Some(match name {
        "NextAuthConfig" => "AuthOptions",
        "Session" => "Session",
        "User" => "User",
        "Account" => "Account",
        "DefaultSession" => "DefaultSession",
        _ => return None,
    })
}

fn auth_client_export(name: &str) -> bool {
    matches!(
        name,
        "signIn" | "signOut" | "getSession" | "getCsrfToken" | "getProviders"
    )
}

fn auth_config_key(k: &str) -> bool {
    matches!(
        k,
        "secret"
            | "providers"
            | "adapter"
            | "basePath"
            | "trustHost"
            | "debug"
            | "logger"
            | "session"
            | "jwt"
            | "pages"
            | "callbacks"
            | "events"
            | "cookies"
    )
}

fn auth_callback_key(k: &str) -> bool {
    matches!(k, "signIn" | "redirect" | "jwt" | "session" | "authorized")
}

fn auth_event_key(k: &str) -> bool {
    matches!(
        k,
        "signIn" | "signOut" | "createUser" | "updateUser" | "linkAccount" | "session"
    )
}

fn auth_cookie_override(k: &str) -> bool {
    matches!(
        k,
        "sessionToken"
            | "callbackUrl"
            | "csrfToken"
            | "pkceCodeVerifier"
            | "state"
            | "nonce"
            | "webauthnChallenge"
    )
}

fn auth_config_advice(k: &str) -> Option<&'static str> {
    Some(match k {
        "theme" => {
            "the built-in sign-in page is not themeable; build your own page at pages.signIn"
        }
        "experimental" => "Auth.js experimental flags have no equivalent",
        "skipCSRFCheck" => "Krate always checks the CSRF token on the POST endpoints",
        "redirectProxyUrl" => {
            "the Auth.js redirect proxy is not supported; set AUTH_URL per deployment"
        }
        "enableWebAuthn" => {
            "enable passkeys with the passkey() provider (see the Passkeys section of the authentication docs)"
        }
        "useSecureCookies" => "set cookies.secure instead",
        "unstable_update" => "use the client updateSession() or POST /api/auth/session",
        _ => return None,
    })
}

/// A NextAuth(name) call whose config is imported from spec.
#[derive(Clone, Debug)]
struct AuthConfigRef {
    from: String,
    spec: String,
    name: String,
}

#[derive(Default)]
struct NextAuthResult {
    rewrites: Vec<String>,
    manual: Vec<ManualItem>,
    warnings: Vec<String>,
    ported: bool,
    config_refs: Vec<AuthConfigRef>,
}

/// Ports next-auth v5 to @krate/auth in every planned file that imports it.
pub(crate) fn migrate_next_auth(rep: &mut Report, root: &str) {
    let pkg_has = package_has_next_auth(root);
    let mut handled = BTreeSet::new();
    let mut found = false;
    let mut ported = false;
    let mut refs = Vec::new();
    let mut manual = Vec::new();
    let mut warnings = Vec::new();
    for f in rep.files.iter_mut() {
        if f.content.is_empty()
            || f.kind
                .is(&[FileKind::Public, FileKind::Package, FileKind::Config])
        {
            continue;
        }
        let src = f.text();
        if !NEXT_AUTH_SPECIFIER.is_match(&src) && !AUTH_WRAPPER_CALL.is_match(&src) {
            continue;
        }
        let label = if f.source.is_empty() {
            f.target.clone()
        } else {
            f.source.clone()
        };
        if !f.source.is_empty() {
            handled.insert(f.source.clone());
        }
        let (out, res) = port_next_auth_source(&src, &label);
        if NEXT_AUTH_SPECIFIER.is_match(&src) {
            found = true;
        }
        refs.extend(res.config_refs);
        ported = ported || res.ported;
        if out != src {
            f.set_text(out);
        }
        f.rewrites.extend(res.rewrites);
        manual.extend(res.manual);
        warnings.extend(res.warnings);
    }
    rep.manual.extend(manual);
    rep.warnings.extend(warnings);
    if pkg_has || found {
        for rel in find_next_auth_files(root, rep, &handled) {
            let Ok(data) = std::fs::read(join(root, &rel)) else {
                continue;
            };
            found = true;
            if rel.ends_with(".d.ts") {
                plan_auth_declaration(rep, &rel, &data);
                continue;
            }
            let src = String::from_utf8_lossy(&data).into_owned();
            let (out, res) = port_next_auth_source(&src, &rel);
            refs.extend(res.config_refs);
            ported = ported || res.ported;
            rep.manual.extend(res.manual);
            rep.warnings.extend(res.warnings);
            if out == src {
                continue;
            }
            let mut f = PlannedFile::new(FileKind::Module, &rel, &rel).with_content(out);
            f.orig = Some(data);
            f.rewrites = res.rewrites;
            rep.files.push(f);
        }
    }
    resolve_auth_config_refs(rep, root, &refs);
    if pkg_has && !ported && !found {
        rep.manual(
            "package.json",
            "next-auth is a dependency but no NextAuth() config was found to port; next-auth imports next/server, next/headers and next/navigation and fails at run time under Krate",
            format!("move sign-in to @krate/auth ({AUTH_DOCS})"),
        );
    }
    if pkg_has && !has_planned_package(rep) {
        rep.manual(
            "package.json",
            "next-auth is still listed as a dependency",
            "install @krate/auth and remove next-auth once the app builds; @auth/drizzle-adapter keeps working with @krate/auth",
        );
    }
    let mut items = Vec::new();
    for f in &rep.files {
        if f.content.is_empty() || f.kind.is(&[FileKind::Public, FileKind::Package]) {
            continue;
        }
        let label = if f.source.is_empty() {
            &f.target
        } else {
            &f.source
        };
        for line in remaining_next_auth_imports(&f.text()) {
            items.push(ManualItem::new(
                label,
                format!("still imports {line}, which needs Next.js and fails at run time"),
                format!("port it to @krate/auth ({AUTH_DOCS})"),
            ));
        }
    }
    rep.manual.extend(items);
}

/// The next-auth specifiers still imported as values.
fn remaining_next_auth_imports(src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in NEXT_AUTH_IMPORT.captures_iter(src) {
        let module = m[5].to_string();
        if m.get(2).is_some_and(|g| !g.as_str().is_empty()) || out.contains(&module) {
            continue;
        }
        let clause = m[3].trim();
        if clause.starts_with('{') && only_type_names(clause) {
            continue;
        }
        out.push(module);
    }
    out
}

fn only_type_names(clause: &str) -> bool {
    let body = clause.trim().trim_matches(['{', '}']).trim();
    body.is_empty()
        || body
            .split(',')
            .map(str::trim)
            .all(|p| p.is_empty() || p.starts_with("type "))
}

fn package_has_next_auth(root: &str) -> bool {
    std::fs::read(join(root, "package.json"))
        .ok()
        .and_then(|d| decode_any(&d))
        .is_some_and(|pkg| has_dependency(&pkg, "next-auth"))
}

fn skip_module_path(p: &str) -> bool {
    p.split('/')
        .any(|s| matches!(s, "node_modules" | ".next" | ".krate" | ".git" | "dist"))
}

fn is_test_source(source: &str) -> bool {
    let base = fp::base(source);
    base.contains(".test.") || base.contains(".spec.") || source.contains("/__tests__/")
}

/// Project source files outside the plan that mention next-auth.
fn find_next_auth_files(root: &str, rep: &Report, handled: &BTreeSet<String>) -> Vec<String> {
    let moved: BTreeSet<&str> = rep.move_aside.iter().map(String::as_str).collect();
    let planned: BTreeSet<&str> = rep
        .files
        .iter()
        .filter(|f| !f.source.is_empty())
        .map(|f| f.source.as_str())
        .collect();
    let mut out = Vec::new();
    let mut count = 0;
    walk(root, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_module_path(rel) || skip_dir(name) || moved.contains(rel) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        count += 1;
        if count > 5000 {
            return WalkStep::Stop;
        }
        if planned.contains(rel) || handled.contains(rel) || is_test_source(rel) {
            return WalkStep::Continue;
        }
        if !is_module_source(rel) && !rel.ends_with(".d.ts") {
            return WalkStep::Continue;
        }
        if let Ok(data) = std::fs::read(join(root, rel)) {
            if NEXT_AUTH_SPECIFIER.is_match(&String::from_utf8_lossy(&data)) {
                out.push(rel.to_string());
            }
        }
        WalkStep::Continue
    });
    out.sort();
    out
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ImportName {
    pub imported: String,
    pub local: String,
    pub typ: bool,
    pub text: String,
}

/// Splits `Def, { a, type B, c as d }` or `* as ns`.
pub(crate) fn parse_import_clause(clause: &str) -> (String, Vec<ImportName>, String) {
    let clause = clause.trim();
    if let Some(ns) = clause.strip_prefix("* as ") {
        return (String::new(), Vec::new(), ns.trim().to_string());
    }
    if let Some(i) = clause.find('{') {
        let head = clause[..i].trim();
        let def = head.strip_suffix(',').unwrap_or(head).trim().to_string();
        let mut body = &clause[i + 1..];
        if let Some(j) = body.find('}') {
            body = &body[..j];
        }
        let mut named = Vec::new();
        for part in body.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let mut n = ImportName {
                text: part.to_string(),
                ..Default::default()
            };
            let mut p = part;
            if let Some(rest) = p.strip_prefix("type ") {
                n.typ = true;
                p = rest.trim();
            }
            n.imported = p.to_string();
            n.local = p.to_string();
            if let Some(k) = p.find(" as ") {
                n.imported = p[..k].trim().to_string();
                n.local = p[k + 4..].trim().to_string();
            }
            named.push(n);
        }
        return (def, named, String::new());
    }
    let c = clause.strip_suffix(',').unwrap_or(clause).trim();
    (c.to_string(), Vec::new(), String::new())
}

const PLACEHOLDER: &str = "\x00KRATE_AUTH_IMPORT\x00";

/// Rewrites one file; returns src unchanged when nothing needs porting.
fn port_next_auth_source(src: &str, label: &str) -> (String, NextAuthResult) {
    let mut res = NextAuthResult::default();
    let quote = if src.contains("from \"") && !src.contains("from '") {
        "\""
    } else {
        "'"
    };
    let mut krate_names: Vec<String> = Vec::new();
    let add_name = |names: &mut Vec<String>, n: String| {
        if !names.contains(&n) {
            names.push(n);
        }
    };
    let mut type_names: Vec<String> = Vec::new();
    let mut next_auth_local = String::new();
    let mut placed = false;
    let manual = |res: &mut NextAuthResult, reason: String, hint: String| {
        res.manual.push(ManualItem::new(label, reason, hint));
    };
    let mut out = NEXT_AUTH_IMPORT
        .replace_all(src, |c: &regex::Captures| {
            let whole = c[0].to_string();
            let type_kw = c.get(2).map_or("", |g| g.as_str());
            let type_only = !type_kw.is_empty();
            let clause = c[3].trim().to_string();
            let q = &c[4];
            let module = c[5].to_string();
            let (def, named, ns) = parse_import_clause(&clause);
            if module == "next-auth" {
                let mut prefix = "";
                if !def.is_empty() && !type_only {
                    next_auth_local = def.clone();
                    if !placed {
                        placed = true;
                        prefix = PLACEHOLDER;
                    }
                }
                let mut keep = Vec::new();
                for n in &named {
                    if n.imported == "AuthError" {
                        add_name(&mut krate_names, if n.local == "AuthError" { "AuthError".into() } else { format!("AuthError as {}", n.local) });
                        if !placed {
                            placed = true;
                            prefix = PLACEHOLDER;
                        }
                        continue;
                    }
                    if let Some(k) = auth_type_export(&n.imported) {
                        if type_only || n.typ {
                            type_names.push(if k == n.local { k.to_string() } else { format!("{k} as {}", n.local) });
                            continue;
                        }
                    }
                    keep.push(n.text.clone());
                    if type_only || n.typ {
                        res.warnings.push(format!("{label}: type {} is still imported from next-auth; the import is erased at build, but typecheck needs next-auth installed", n.imported));
                    } else if n.imported == "CredentialsSignin" {
                        manual(&mut res, "imports CredentialsSignin from next-auth; @krate/auth has no subclass for it".into(), "throw `new AuthError(\"CredentialsSignin\")` from authorize() instead (AuthError is exported by @krate/auth; error.type and error.code are both \"CredentialsSignin\", which a failed server-side signIn() also throws)".into());
                    } else {
                        manual(&mut res, format!("imports {} from next-auth, which has no @krate/auth equivalent", n.imported), format!("see {AUTH_DOCS}"));
                    }
                }
                let line = if keep.is_empty() {
                    String::new()
                } else {
                    format!("import {type_kw}{{ {} }} from {q}next-auth{q};\n", keep.join(", "))
                };
                return format!("{prefix}{line}");
            }
            if let Some(slug) = module.strip_prefix("next-auth/providers/") {
                let Some(export) = auth_provider_export(slug).filter(|_| !def.is_empty()) else {
                    manual(&mut res, format!("provider next-auth/providers/{slug} has no @krate/auth equivalent"), format!("use genericOAuth({{ id, authorization, token, userinfo, profile }}) from @krate/auth ({AUTH_DOCS})"));
                    return whole;
                };
                add_name(&mut krate_names, if export == def { export } else { format!("{export} as {def}") });
                if !placed {
                    placed = true;
                    return PLACEHOLDER.to_string();
                }
                return String::new();
            }
            match module.as_str() {
                "next-auth/react" => {
                    if !ns.is_empty() {
                        manual(&mut res, format!("`import * as {ns}` from next-auth/react is not rewritten"), "import signIn/signOut from @krate/auth/client".into());
                        return whole;
                    }
                    let mut keep = Vec::new();
                    for n in &named {
                        if auth_client_export(&n.imported) {
                            keep.push(n.text.clone());
                            continue;
                        }
                        manual(&mut res, format!("{} from next-auth/react has no @krate/auth/client equivalent", n.imported), format!("read the session with getSession() from @krate/auth/client, or in a server component with `await auth()` ({AUTH_DOCS})"));
                    }
                    if keep.is_empty() {
                        return String::new();
                    }
                    res.rewrites.push("rewrote next-auth/react to @krate/auth/client".into());
                    format!("import {type_kw}{{ {} }} from {q}@krate/auth/client{q};\n", keep.join(", "))
                }
                "next-auth/jwt" => {
                    if type_only || only_type_names(&clause) {
                        return whole;
                    }
                    manual(&mut res, "next-auth/jwt (getToken/encode/decode) is not available; @krate/auth sessions are not Auth.js tokens".into(), format!("read the session with `await auth(request)` instead ({AUTH_DOCS})"));
                    whole
                }
                _ => {
                    manual(&mut res, format!("import from {module} is not ported"), format!("see {AUTH_DOCS}"));
                    whole
                }
            }
        })
        .into_owned();
    if out != src {
        res.rewrites
            .push("rewrote next-auth imports to @krate/auth".into());
    }
    if !next_auth_local.is_empty() {
        match port_next_auth_call(&out, &next_auth_local, quote, label, &mut res) {
            Some(o) => {
                out = o;
                add_name(&mut krate_names, "defineAuth".into());
                res.ported = true;
            }
            None => manual(
                &mut res,
                "NextAuth() could not be found to port".into(),
                format!("replace it with defineAuth(...) from @krate/auth ({AUTH_DOCS})"),
            ),
        }
    }
    let (o, mw) = port_auth_middleware_exports(&out, label);
    out = o;
    res.rewrites.extend(mw);
    if !krate_names.is_empty() || placed {
        let mut line = String::new();
        if !krate_names.is_empty() {
            krate_names.sort_by_key(|n| n != "defineAuth");
            line = format!(
                "import {{ {} }} from {quote}@krate/auth{quote};\n",
                krate_names.join(", ")
            );
        }
        if placed {
            out = out.replacen(PLACEHOLDER, &line, 1);
        } else {
            out = insert_import_after_directive(&out, &line);
        }
    }
    if !type_names.is_empty() {
        out = insert_import_after_directive(
            &out,
            &format!(
                "import type {{ {} }} from {quote}@krate/auth{quote};\n",
                type_names.join(", ")
            ),
        );
    }
    (out, res)
}

/// Renames NextAuth(...) to defineAuth(...), adds cookies.prefix "authjs"
/// and reports config keys @krate/auth does not read.
fn port_next_auth_call(
    src: &str,
    local: &str,
    quote: &str,
    label: &str,
    res: &mut NextAuthResult,
) -> Option<String> {
    let call_re = go_re(&format!(r"(^|[^\w$.]){}\s*\(", quote_meta(local)));
    let c = call_re.captures(src)?;
    let m = c.get(0)?;
    let name_start = m.start() + c.get(1).map_or(0, |g| g.len());
    let open = m.end() - 1;
    let close = match_bracket(src, open)?;
    let manual = |res: &mut NextAuthResult, reason: &str, hint: String| {
        res.manual.push(ManualItem::new(label, reason, hint));
    };
    let (arg_start, arg_end) = (open + 1, close);
    let arg = src[arg_start..arg_end].trim();
    let mut obj_open: Option<usize> = None;
    let mut pending_ref = false;
    if arg.starts_with('{') {
        obj_open = src[arg_start..arg_end].find('{').map(|i| arg_start + i);
    } else if JS_IDENT.is_match(arg) {
        if let Some(at) = local_object_decl(src, arg) {
            obj_open = Some(at);
        } else if let Some((spec, name)) = imported_binding(src, arg) {
            res.config_refs.push(AuthConfigRef {
                from: label.to_string(),
                spec,
                name,
            });
            pending_ref = true;
        }
    } else if let Some(cm) = AUTH_CONFIG_FUNCTION.captures(&src[arg_start..arg_end]) {
        let params = cm
            .get(1)
            .map_or("", |g| g.as_str())
            .trim()
            .trim_matches(['(', ')'])
            .trim();
        if !params.is_empty() {
            manual(res, "the NextAuth config function takes the request, which Auth.js passes per request", "@krate/auth calls the config function once with no argument; read request data with headers() inside callbacks".into());
        }
        obj_open = Some(arg_start + cm.get(0).map_or(0, |g| g.end()) - 1);
    }
    let mut obj_close = None;
    if let Some(o) = obj_open {
        match match_bracket(src, o) {
            Some(e) => obj_close = Some(e),
            None => obj_open = None,
        }
    }
    let (mut insert, mut insert_at) = (String::new(), None);
    if obj_open.is_none() && !pending_ref {
        manual(
            res,
            "the NextAuth config is not an inline object or a config object the migrator could find, so cookies.prefix was not added",
            format!(
                "add `cookies: {{ prefix: \"authjs\" }}` to the config object every defineAuth instance uses (auth.ts and the middleware) so they agree on the cookie names and existing Auth.js cookies and sessions keep working ({AUTH_DOCS})"
            ),
        );
    }
    if let (Some(oo), Some(oc)) = (obj_open, obj_close) {
        let keys = object_props(src, oo, oc);
        if keys.iter().any(|p| p.spread) {
            manual(
                res,
                "the NextAuth config spreads another object, so it was not checked",
                format!(
                    "check its keys against {AUTH_DOCS} and make sure cookies.prefix is \"authjs\""
                ),
            );
        }
        let mut by_key: HashMap<String, ObjProp> = HashMap::new();
        for p in &keys {
            by_key.insert(p.key.clone(), p.clone());
            if p.spread || auth_config_key(&p.key) {
                continue;
            }
            match auth_config_advice(&p.key) {
                Some(advice) => res.manual.push(ManualItem::new(
                    label,
                    format!("NextAuth option {} has no @krate/auth equivalent", p.key),
                    advice,
                )),
                None => res.manual.push(ManualItem::new(
                    label,
                    format!("NextAuth option {} is not read by @krate/auth", p.key),
                    format!("see {AUTH_DOCS}"),
                )),
            }
        }
        let b = src.as_bytes();
        let check_nested = |res: &mut NextAuthResult, key: &str, allowed: fn(&str) -> bool| {
            let Some(p) = by_key.get(key) else { return };
            let Some(vs) = p.value_start.filter(|&v| v < b.len() && b[v] == b'{') else {
                return;
            };
            let Some(end) = match_bracket(src, vs) else {
                return;
            };
            for np in object_props(src, vs, end) {
                if !np.spread && !allowed(&np.key) {
                    res.manual.push(ManualItem::new(
                        label,
                        format!("NextAuth {key}.{} is not supported by @krate/auth", np.key),
                        format!("see {AUTH_DOCS}"),
                    ));
                }
            }
        };
        check_nested(res, "callbacks", auth_callback_key);
        check_nested(res, "events", auth_event_key);
        match auth_cookie_prefix_edit(src, oo, oc, quote) {
            Err((reason, hint)) => res.manual.push(ManualItem::new(label, reason, hint)),
            Ok(Some((text, at))) => {
                insert = text;
                insert_at = Some(at);
            }
            Ok(None) => {}
        }
        let has_adapter = by_key.contains_key("adapter");
        let strategy = by_key
            .get("session")
            .map(|s| auth_session_strategy(src, s))
            .unwrap_or_default();
        if strategy == "jwt" || (strategy.is_empty() && !has_adapter) {
            res.warnings.push(format!("{label}: JWT sessions: @krate/auth session tokens are not byte-compatible with Auth.js tokens, so users sign in again once"));
        }
        if has_adapter {
            res.warnings.push(format!("{label}: the adapter is unchanged; @auth/drizzle-adapter implements the @krate/auth Adapter interface, so existing tables and database sessions keep working"));
        }
    }
    res.rewrites.push("NextAuth(...) became defineAuth(...) from @krate/auth; handlers, auth, signIn and signOut keep their names, and cookies.prefix \"authjs\" keeps the Auth.js cookie names".into());
    let mut out = src.to_string();
    let mut name_start = name_start;
    if let Some(at) = insert_at {
        out = format!("{}{insert}{}", &out[..at], &out[at..]);
        if at <= name_start {
            name_start += insert.len();
        }
    }
    Some(format!(
        "{}defineAuth{}",
        &out[..name_start],
        &out[name_start + local.len()..]
    ))
}

/// The text that sets cookies.prefix "authjs" in the object and where it
/// goes (None: nothing to add), or the manual item (reason, hint).
fn auth_cookie_prefix_edit(
    src: &str,
    obj_open: usize,
    obj_close: usize,
    quote: &str,
) -> Result<Option<(String, usize)>, (String, String)> {
    let b = src.as_bytes();
    for p in object_props(src, obj_open, obj_close) {
        if p.key != "cookies" || p.spread {
            continue;
        }
        let not_inline = || {
            (
                "NextAuth cookies is not an inline object, so cookies.prefix was not added"
                    .to_string(),
                "set cookies.prefix to \"authjs\" so existing Auth.js cookies keep working"
                    .to_string(),
            )
        };
        let Some(vs) = p.value_start.filter(|&v| v < b.len() && b[v] == b'{') else {
            return Err(not_inline());
        };
        let Some(end) = match_bracket(src, vs) else {
            return Err(not_inline());
        };
        let (mut has_prefix, mut over) = (false, String::new());
        for np in object_props(src, vs, end) {
            if np.key == "prefix" {
                has_prefix = true;
            }
            if auth_cookie_override(&np.key) {
                over = np.key.clone();
            }
        }
        if !over.is_empty() {
            return Err((
                format!("NextAuth cookies.{over} overrides a cookie name; @krate/auth only has cookies.prefix, secure, sameSite and domain"),
                "if the names are the Auth.js defaults set cookies.prefix to \"authjs\"; otherwise rename the cookie in the other places that read it".into(),
            ));
        }
        if has_prefix {
            return Ok(None);
        }
        return Ok(Some((
            auth_prefix_insert(src, vs, &format!("prefix: {quote}authjs{quote},")),
            vs + 1,
        )));
    }
    Ok(Some((
        auth_prefix_insert(
            src,
            obj_open,
            &format!("cookies: {{ prefix: {quote}authjs{quote} }},"),
        ),
        obj_open + 1,
    )))
}

fn auth_prefix_insert(src: &str, open: usize, text: &str) -> String {
    let rest = &src[open + 1..];
    if let Some(nl) = rest.find('\n') {
        if rest[..nl].trim().is_empty() {
            let line = &rest[nl + 1..];
            let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
            return format!("\n{indent}{text}");
        }
    }
    format!(" {text}")
}

fn auth_session_strategy(src: &str, session: &ObjProp) -> String {
    let b = src.as_bytes();
    let Some(vs) = session.value_start.filter(|&v| v < b.len() && b[v] == b'{') else {
        return String::new();
    };
    let Some(end) = match_bracket(src, vs) else {
        return String::new();
    };
    for p in object_props(src, vs, end) {
        if p.key == "strategy" {
            let (s, e) = (p.value_start.unwrap_or(0), p.value_end.unwrap_or(0));
            return src[s..e].trim().trim_matches(['\'', '"', '`']).to_string();
        }
    }
    String::new()
}

#[derive(Clone, Debug, Default)]
struct ObjProp {
    key: String,
    spread: bool,
    value_start: Option<usize>,
    value_end: Option<usize>,
}

/// The top-level properties of the object literal at open..close.
fn object_props(src: &str, open: usize, close: usize) -> Vec<ObjProp> {
    let b = src.as_bytes();
    let mut props = Vec::new();
    let mut i = open + 1;
    while i < close {
        i = skip_space(src, i, close);
        if i >= close {
            break;
        }
        if b[i] == b',' {
            i += 1;
            continue;
        }
        let mut p = ObjProp::default();
        if src[i..close].starts_with("...") {
            p.spread = true;
            p.value_start = Some(i + 3);
            i = skip_value(src, i + 3, close);
            p.value_end = Some(i);
            props.push(p);
            continue;
        }
        if src[i..close].starts_with("async ") {
            i = skip_space(src, i + 6, close);
        }
        let c = b[i];
        if c == b'\'' || c == b'"' {
            let end = skip_string(src, i);
            p.key = src[i + 1..end.saturating_sub(1).max(i + 1)].to_string();
            i = end;
        } else if c == b'[' {
            let Some(end) = match_bracket(src, i) else {
                break;
            };
            p.key = "[computed]".into();
            i = end + 1;
        } else {
            let mut j = i;
            while j < close && is_ident_byte(b[j]) {
                j += 1;
            }
            if j == i {
                i = skip_value(src, i, close);
                continue;
            }
            p.key = src[i..j].to_string();
            i = j;
        }
        i = skip_space(src, i, close);
        if i < close && b[i] == b':' {
            let vs = skip_space(src, i + 1, close);
            p.value_start = Some(vs);
            i = skip_value(src, vs, close);
            p.value_end = Some(i);
        } else if i < close && b[i] == b'(' {
            p.value_start = Some(i);
            i = skip_value(src, i, close);
            p.value_end = Some(i);
        }
        props.push(p);
    }
    props
}

fn skip_space(src: &str, mut i: usize, end: usize) -> usize {
    let b = src.as_bytes();
    while i < end {
        if matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        } else if src[i..end].starts_with("//") {
            while i < end && b[i] != b'\n' {
                i += 1;
            }
        } else if src[i..end].starts_with("/*") {
            match src[i + 2..end].find("*/") {
                Some(k) => i += k + 4,
                None => return end,
            }
        } else {
            return i;
        }
    }
    i
}

/// Advances to the next top-level comma (or end).
fn skip_value(src: &str, mut i: usize, end: usize) -> usize {
    let b = src.as_bytes();
    while i < end {
        let c = b[i];
        if c == b',' {
            return i;
        } else if c == b'\'' || c == b'"' {
            i = skip_string(src, i);
        } else if c == b'`' {
            i = skip_template(src, i);
        } else if matches!(c, b'(' | b'[' | b'{') {
            match match_bracket(src, i) {
                Some(e) => i = e + 1,
                None => return end,
            }
        } else if src[i..end].starts_with("//") || src[i..end].starts_with("/*") {
            i = skip_space(src, i, end);
        } else {
            i += 1;
        }
    }
    end
}

fn skip_string(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 1;
        } else if b[j] == q {
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

fn skip_template(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 1;
        } else if b[j] == b'`' {
            return j + 1;
        } else if b[j] == b'$' && j + 1 < b.len() && b[j + 1] == b'{' {
            match match_bracket(src, j + 1) {
                Some(e) => j = e,
                None => return b.len(),
            }
        }
        j += 1;
    }
    b.len()
}

/// The index of the bracket closing the one at open, skipping strings,
/// templates, comments and nested brackets.
pub(crate) fn match_bracket(src: &str, open: usize) -> Option<usize> {
    let b = src.as_bytes();
    let want = match b.get(open)? {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    let mut i = open + 1;
    while i < b.len() {
        let c = b[i];
        if c == want {
            return Some(i);
        } else if c == b'\'' || c == b'"' {
            i = skip_string(src, i);
        } else if c == b'`' {
            i = skip_template(src, i);
        } else if matches!(c, b'(' | b'[' | b'{') {
            i = match_bracket(src, i)? + 1;
        } else if src[i..].starts_with("//") || src[i..].starts_with("/*") {
            i = skip_space(src, i, b.len());
        } else {
            i += 1;
        }
    }
    None
}

/// The `{` of `const name = {` in src.
fn local_object_decl(src: &str, name: &str) -> Option<usize> {
    let re = go_re(&format!(
        r"(?m)(?:^|[;\s])(?:export\s+)?(?:const|let|var)\s+{}\s*(?::[^=;]*)?=\s*",
        quote_meta(name)
    ));
    let b = src.as_bytes();
    re.find_iter(src)
        .map(|m| m.end())
        .find(|&e| e < b.len() && b[e] == b'{')
}

re!(
    IMPORT_DECL,
    r#"\bimport\s+(type\s+)?([^;'"]*?)\s*from\s*["']([^"']+)["']"#
);

/// The module and exported name a local value import comes from.
fn imported_binding(src: &str, local: &str) -> Option<(String, String)> {
    for m in IMPORT_DECL.captures_iter(src) {
        if m.get(1).is_some() {
            continue;
        }
        let (def, named, _) = parse_import_clause(&m[2]);
        if def == local {
            return Some((m[3].to_string(), "default".into()));
        }
        if let Some(n) = named.iter().find(|n| n.local == local && !n.typ) {
            return Some((m[3].to_string(), n.imported.clone()));
        }
    }
    None
}

/// The project files an import specifier may name.
fn auth_module_candidates(from: &str, spec: &str) -> Vec<String> {
    let bases: Vec<String> = if spec.starts_with("./") || spec.starts_with("../") {
        vec![fp::join(&[&fp::dir(from), spec])]
    } else if let Some(rest) = spec.strip_prefix("@/") {
        vec![fp::join(&["src", rest]), rest.to_string()]
    } else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for b in bases {
        for ext in [
            "",
            ".ts",
            ".tsx",
            ".js",
            ".mjs",
            ".jsx",
            "/index.ts",
            "/index.js",
        ] {
            out.push(format!("{b}{ext}"));
        }
    }
    out
}

re!(EXPORT_DEFAULT_HEAD, r"(?m)(?:^|[;\s])export\s+default\s+");
re!(LEADING_IDENT, r"^[A-Za-z_$][\w$]*");

/// The `{` of the object literal exported as name.
fn exported_object(src: &str, name: &str) -> Option<usize> {
    let b = src.as_bytes();
    if name != "default" {
        let re = go_re(&format!(
            r"(?m)(?:^|[;\s])export\s+(?:const|let|var)\s+{}\s*(?::[^=;]*)?=\s*",
            quote_meta(name)
        ));
        if let Some(m) = re.find(src) {
            if m.end() < b.len() && b[m.end()] == b'{' {
                return Some(m.end());
            }
        }
        if go_re(&format!(
            r"export\s*\{{[^}}]*\b{}\b[^}}]*\}}",
            quote_meta(name)
        ))
        .is_match(src)
        {
            return local_object_decl(src, name);
        }
        return None;
    }
    let m = EXPORT_DEFAULT_HEAD.find(src)?;
    let rest = &src[m.end()..];
    if rest.starts_with('{') {
        return Some(m.end());
    }
    let id = LEADING_IDENT.find(rest)?;
    local_object_decl(src, id.as_str())
}

/// Adds cookies.prefix "authjs" to the shared config objects NextAuth(config)
/// calls import.
fn resolve_auth_config_refs(rep: &mut Report, root: &str, refs: &[AuthConfigRef]) {
    for r in refs {
        let mut target: Option<usize> = None;
        let mut rel = String::new();
        let mut data: Vec<u8> = Vec::new();
        for cand in auth_module_candidates(&r.from, &r.spec) {
            if let Some(i) = rep.files.iter().position(|f| {
                !f.content.is_empty()
                    && (f.source == cand || (f.source.is_empty() && f.target == cand))
            }) {
                target = Some(i);
                rel = cand;
                break;
            }
            if let Ok(b) = std::fs::read(join(root, &cand)) {
                rel = cand;
                data = b;
                break;
            }
        }
        let fail = |rep: &mut Report, why: &str| {
            rep.manual(
                &r.from,
                format!("NextAuth({}) reads its config from {}, {why}, so cookies.prefix was not added", r.name, r.spec),
                format!("add `cookies: {{ prefix: \"authjs\" }}` to that shared config object so every defineAuth instance (auth.ts and the middleware) uses the Auth.js cookie names; instances that disagree never see each other's sessions ({AUTH_DOCS})"),
            );
        };
        if rel.is_empty() {
            fail(rep, "which the migrator could not find");
            continue;
        }
        let src = match target {
            Some(i) => rep.files[i].text(),
            None => String::from_utf8_lossy(&data).into_owned(),
        };
        let Some(open) = exported_object(&src, &r.name) else {
            fail(
                rep,
                &format!("where `{}` is not an exported object literal", r.name),
            );
            continue;
        };
        let Some(close) = match_bracket(&src, open) else {
            fail(rep, "which could not be parsed");
            continue;
        };
        let quote = if src.contains("from \"") && !src.contains("from '") {
            "\""
        } else {
            "'"
        };
        let (insert, at) = match auth_cookie_prefix_edit(&src, open, close, quote) {
            Err((reason, hint)) => {
                rep.manual(&rel, reason, hint);
                continue;
            }
            Ok(None) => continue,
            Ok(Some(x)) => x,
        };
        let out = format!("{}{insert}{}", &src[..at], &src[at..]);
        let note = "added cookies.prefix \"authjs\" to the shared NextAuth config, so every defineAuth instance that uses it keeps the Auth.js cookie names";
        match target {
            Some(i) => {
                rep.files[i].set_text(out);
                rep.files[i].rewrites.push(note.into());
            }
            None => {
                let mut f = PlannedFile::new(FileKind::Module, &rel, &rel).with_content(out);
                f.orig = Some(data);
                f.rewrites.push(note.into());
                rep.files.push(f);
            }
        }
    }
}

re!(
    AUTH_REEXPORT,
    r#"(?m)^([ \t]*)export\s*\{\s*auth\s+as\s+(middleware|proxy|default)\s*,?\s*\}\s*(?:from\s*(["'][^"'\n]+["']))?[ \t]*;?"#
);
re!(
    AUTH_DEFAULT_EXPORT,
    r"(?m)^([ \t]*)export\s+default\s+auth[ \t]*(?:;|$)"
);
re!(DEFINE_AUTH_CALL, r"\bdefineAuth\s*\(");
re!(
    AUTH_WRAPPER_ONLY,
    r"\bauth\s*\(\s*(?:async\s*)?(?:function\b|\([^)]*\)\s*=>|[A-Za-z_$][\w$]*\s*=>)"
);

fn is_middleware_file(label: &str) -> bool {
    let base = fp::base(&label.replace('\\', "/"));
    let base = base.split('.').next().unwrap_or(&base);
    base == "middleware" || base == "proxy"
}

/// Rewrites the Auth.js middleware exports of a middleware or proxy file.
fn port_auth_middleware_exports(src: &str, label: &str) -> (String, Vec<String>) {
    let mut rewrites = Vec::new();
    let mut src = src.to_string();
    if is_middleware_file(label) {
        let mut b = String::new();
        let mut last = 0;
        let mut changed = false;
        let calls: Vec<(usize, usize)> = DEFINE_AUTH_CALL
            .find_iter(&src)
            .map(|m| (m.start(), m.end()))
            .collect();
        for (s, e) in calls {
            if s < last {
                continue;
            }
            let Some(end) = match_bracket(&src, e - 1) else {
                continue;
            };
            let rest = &src[end + 1..];
            let trimmed = rest.trim_start_matches([' ', '\t', '\r', '\n']);
            let Some(after) = trimmed.strip_prefix(".auth") else {
                continue;
            };
            let after = after.trim_start_matches([' ', '\t']);
            if after
                .bytes()
                .next()
                .is_some_and(|c| is_ident_byte(c) || c == b'(')
            {
                continue;
            }
            let dot = end + 1 + (rest.len() - trimmed.len());
            b.push_str(&src[last..dot]);
            b.push_str(".middleware");
            last = dot + ".auth".len();
            changed = true;
        }
        if changed {
            b.push_str(&src[last..]);
            src = b;
            rewrites.push("defineAuth(...).auth became defineAuth(...).middleware: Auth.js runs the authorized callback when its auth is the middleware, the @krate/auth middleware does the same".to_string());
        }
        if AUTH_REEXPORT.is_match(&src) {
            src = AUTH_REEXPORT
                .replace_all(&src, |c: &regex::Captures| {
                    let indent = &c[1];
                    let mut out = String::new();
                    if let Some(from) = c.get(3) {
                        out = format!("{indent}import {{ auth }} from {};\n", from.as_str());
                    }
                    if &c[2] == "default" {
                        format!("{out}{indent}export default auth.middleware;")
                    } else {
                        format!("{out}{indent}export const middleware = auth.middleware;")
                    }
                })
                .into_owned();
            rewrites.push("export { auth as middleware } became auth.middleware, the @krate/auth middleware that runs the authorized callback".into());
        }
        if AUTH_DEFAULT_EXPORT.is_match(&src) {
            src = AUTH_DEFAULT_EXPORT
                .replace_all(&src, "${1}export default auth.middleware;")
                .into_owned();
            rewrites.push("export default auth became auth.middleware, the @krate/auth middleware that runs the authorized callback".into());
        }
    }
    if AUTH_WRAPPER_ONLY.is_match(&src) {
        rewrites.push("auth((req) => ...) works unchanged: @krate/auth runs the authorized callback, then the handler with the session on req.auth".into());
    }
    (src, rewrites)
}
