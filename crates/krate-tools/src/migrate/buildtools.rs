//! Build tool checks (Go's buildtools.go, tailwindv3.go and nextintl.go):
//! Tailwind `@plugin` directives and v3 projects, contentlayer, and the
//! next-intl setup Krate does not load.

use std::collections::BTreeMap;

use krate_config::json::Json;

use super::packagedeps::{WalkStep, walk};
use super::types::{FileKind, ManualItem, Report, Severity};
use super::util::{fp, go_re, join, re};
use super::{is_module_source, skip_dir};

re!(
    TAILWIND_PLUGIN_DIRECTIVE,
    r#"(?m)^[ \t]*@plugin[ \t]+["']([^"']+)["']"#
);

/// Reports Tailwind CSS-first `@plugin "..."` directives, which Krate drops.
pub(crate) fn flag_tailwind_plugins(abs: &str, rep: &mut Report) {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    walk(abs, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        if !fp::ext(rel).eq_ignore_ascii_case(".css") {
            return WalkStep::Continue;
        }
        let Ok(data) = std::fs::read(join(abs, rel)) else {
            return WalkStep::Continue;
        };
        let text = String::from_utf8_lossy(&data);
        if !text.contains("@plugin") {
            return WalkStep::Continue;
        }
        for m in TAILWIND_PLUGIN_DIRECTIVE.captures_iter(&text) {
            found
                .entry(rel.to_string())
                .or_default()
                .push(m[1].to_string());
        }
        WalkStep::Continue
    });
    for (f, plugins) in found {
        rep.manual.push(ManualItem {
            source: f,
            reason: format!("Tailwind @plugin {} is not supported: Krate does not run Tailwind JS plugins, removes the directive at build time, and the classes the plugin generates will be missing", plugins.join(", ")),
            hint: "write the equivalent CSS by hand (for @tailwindcss/typography, styles for the prose classes), see Styling in the docs".into(),
            severity: Severity::Advisory,
        });
    }
}

/// The dependencies and devDependencies of package.json as string maps
/// (None when the file is missing or does not decode as Go would).
fn package_deps(abs: &str) -> Option<(BTreeMap<String, String>, BTreeMap<String, String>)> {
    let data = std::fs::read(join(abs, "package.json")).ok()?;
    let pkg = krate_config::json::parse(&data).ok()?;
    let map = |k: &str| -> Option<BTreeMap<String, String>> {
        match pkg.get(k) {
            None | Some(Json::Null) => Some(BTreeMap::new()),
            Some(Json::Object(pairs)) => pairs
                .iter()
                .map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect(),
            Some(_) => None,
        }
    };
    Some((map("dependencies")?, map("devDependencies")?))
}

const CONTENTLAYER_PACKAGES: [&str; 4] = [
    "contentlayer2",
    "contentlayer",
    "next-contentlayer2",
    "next-contentlayer",
];

/// Reports a contentlayer setup: its CLI generates contentlayer/generated,
/// which Krate never runs.
pub(crate) fn flag_contentlayer(abs: &str, rep: &mut Report) {
    let Some((deps, dev)) = package_deps(abs) else {
        return;
    };
    let Some(name) = CONTENTLAYER_PACKAGES
        .iter()
        .find(|n| deps.contains_key(**n) || dev.contains_key(**n))
    else {
        return;
    };
    let cli = name.strip_prefix("next-").unwrap_or(name);
    rep.manual(
        "package.json",
        "contentlayer generates the contentlayer/generated module with its own CLI, which withContentlayer ran during next build; krate build does not run it, so imports of contentlayer/generated fail",
        format!("run `{cli} build` before `krate build` (for example `\"build\": \"{cli} build && krate build\"`, and run `{cli} dev` next to `krate dev`)"),
    );
}

re!(
    TAILWIND_PLUGIN_REF,
    r#"['"]((?:@tailwindcss/|tailwindcss-)[A-Za-z0-9._-]+)['"]"#
);

/// The major version of a version or range string (None for no single major).
fn tailwind_major(v: &str) -> Option<u64> {
    let v = v.trim();
    if v.is_empty() || v.contains("||") {
        return None;
    }
    let v = v.trim_start_matches(['^', '~', '=', '<', '>', 'v', ' ']);
    let digits: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// The installed tailwindcss version, else the declared range.
fn tailwind_version(abs: &str) -> String {
    let Some((deps, dev)) = package_deps(abs) else {
        return String::new();
    };
    let declared = deps
        .get("tailwindcss")
        .filter(|s| !s.is_empty())
        .or_else(|| dev.get("tailwindcss"))
        .cloned()
        .unwrap_or_default();
    if declared.is_empty() {
        return String::new();
    }
    if let Ok(data) = std::fs::read(fp::join(&[
        abs,
        "node_modules",
        "tailwindcss",
        "package.json",
    ])) && let Ok(inst) = krate_config::json::parse(&data)
        && let Some(v) = inst
            .get("version")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
    {
        return v.to_string();
    }
    declared
}

/// A manual item for a project on Tailwind v3 (Krate generates v4 output).
pub(crate) fn flag_tailwind_v3(abs: &str, rep: &mut Report) {
    let version = tailwind_version(abs);
    if tailwind_major(&version) != Some(3) {
        return;
    }
    let mut source = "package.json".to_string();
    let mut plugins: Vec<String> = Vec::new();
    for name in [
        "tailwind.config.ts",
        "tailwind.config.js",
        "tailwind.config.mjs",
        "tailwind.config.cjs",
    ] {
        let Ok(data) = std::fs::read(join(abs, name)) else {
            continue;
        };
        source = name.to_string();
        let text = String::from_utf8_lossy(&data);
        for m in TAILWIND_PLUGIN_REF.captures_iter(&text) {
            let p = &m[1];
            if p == "@tailwindcss/line-clamp"
                || p == "@tailwindcss/container-queries"
                || plugins.iter().any(|x| x == p)
            {
                continue;
            }
            plugins.push(p.to_string());
        }
        break;
    }
    plugins.sort();
    let mut reason = format!(
        "Tailwind v3 project (tailwindcss {version}): Krate generates Tailwind v4 output, so the same classes look different. The default border colour is currentcolor (v3: gray-200), so a bare `border` is now as dark as the text; `shadow-sm` is the old `shadow-xs` (and `shadow` is the old `shadow-sm`), `rounded-sm`, `blur-sm` and `ring` changed the same way (`ring` is 1px currentcolor, not 3px blue), and `outline-none` is `outline-hidden`; `outline-2` and the other outline widths now also set `outline-style: solid`; the default palette is in oklch and some shades differ slightly from the v3 hex values"
    );
    let mut hint = "keep the old border colour with `@layer base { *, ::after, ::before, ::backdrop, ::file-selector-button { border-color: var(--color-gray-200, currentcolor); } }` in the global CSS; rename the classes as listed in Upgrading > Tailwind output follows v4; pin any shade that must stay exact in theme.extend.colors".to_string();
    if plugins.is_empty() {
        reason.push_str("; JS plugins in the config, if you add any, are not run");
    } else {
        reason.push_str(&format!("; the JS plugins {} in the config are not run, so the classes and base styles they add (form field resets, prose, ...) are missing", plugins.join(", ")));
        hint.push_str("; write the styles those plugins provided by hand");
    }
    rep.manual.push(ManualItem {
        source,
        reason,
        hint,
        severity: Severity::Advisory,
    });
}

const NEXT_INTL_HINT: &str = "see the next-intl section of the Next.js migration guide";

re!(
    NEXT_INTL_SERVER_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+["']next-intl/server["']"#
);
re!(
    NEXT_INTL_PROVIDER_TAG,
    r#"<NextIntlClientProvider\b((?:[^>"'{}]|"[^"]*"|'[^']*'|\{[^{}]*\})*)>"#
);
re!(
    NEXT_INTL_MODULE,
    r#"["'](next-intl(?:/[a-z]+)?|next/root-params)["']"#
);
re!(NEXT_INTL_PLUGIN_CALL, r"\bcreateNextIntlPlugin\b");
re!(
    NEXT_INTL_HOOK_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+["']next-intl["']"#
);
re!(
    USE_CLIENT_FIRST,
    r#"^\s*(?://[^\n]*\n\s*|/\*[\s\S]*?\*/\s*)*["']use client["']"#
);

fn import_names(list: &str) -> Vec<String> {
    list.split(',')
        .filter_map(|spec| {
            let s = spec.trim();
            let s = s.strip_prefix("type ").unwrap_or(s).trim();
            let name = s.split_once(" as ").map_or(s, |(a, _)| a.trim());
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect()
}

/// Reports the next-intl setup Krate does not load.
pub(crate) fn flag_next_intl(abs: &str, rep: &mut Report) {
    let Ok(pkg) = std::fs::read_to_string(join(abs, "package.json")) else {
        return;
    };
    if !pkg.contains("\"next-intl\"") {
        return;
    }
    let mut contents: BTreeMap<String, String> = BTreeMap::new();
    for f in &rep.files {
        if !f.source.is_empty()
            && !f.content.is_empty()
            && !f.kind.is(&[FileKind::Package, FileKind::Public])
        {
            contents.insert(f.source.clone(), f.text());
        }
    }
    let mut count = 0;
    walk(abs, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        if contents.contains_key(rel) || !is_module_source(rel) {
            return WalkStep::Continue;
        }
        count += 1;
        if count > 20000 {
            return WalkStep::Stop;
        }
        if let Ok(b) = std::fs::read(join(abs, rel)) {
            let text = String::from_utf8_lossy(&b).into_owned();
            if NEXT_INTL_MODULE.is_match(&text) {
                contents.insert(rel.to_string(), text);
            }
        }
        WalkStep::Continue
    });
    let mut items = Vec::new();
    let mut add =
        |source: &str, reason: String| items.push(ManualItem::new(source, reason, NEXT_INTL_HINT));
    for (source, src) in &contents {
        if fp::base(source).starts_with("next.config.") {
            if NEXT_INTL_PLUGIN_CALL.is_match(src) {
                add(source, "the next-intl plugin (createNextIntlPlugin) is not migrated: it points next-intl/config at the request config (src/i18n/request.ts), which getTranslations, getLocale and getMessages from next-intl/server need, so they fail at request time under Krate".into());
            }
            continue;
        }
        if !NEXT_INTL_MODULE.is_match(src) {
            continue;
        }
        for m in NEXT_INTL_SERVER_IMPORT.captures_iter(src) {
            let names = import_names(&m[1]);
            if names.is_empty() {
                continue;
            }
            if names.len() == 1 && names[0] == "getRequestConfig" {
                add(source, "getRequestConfig from next-intl/server is the request config that only the next-intl plugin loads; Krate never calls it, so load the messages (import(`../messages/${locale}.json`)) where the layout renders NextIntlClientProvider".into());
                continue;
            }
            add(
                source,
                format!(
                    "{} from next-intl/server need the next-intl request config and the locale the next-intl middleware sets, neither of which Krate provides, so they fail at request time (for example with \"`getLocale` is not supported in Client Components\"); use createTranslator({{ locale, messages, namespace }}) from next-intl with the locale from params",
                    names.join(", ")
                ),
            );
        }
        if !USE_CLIENT_FIRST.is_match(src) {
            for m in NEXT_INTL_HOOK_IMPORT.captures_iter(src) {
                let hooks: Vec<String> = import_names(&m[1])
                    .into_iter()
                    .filter(|n| {
                        matches!(
                            n.as_str(),
                            "useLocale"
                                | "useTranslations"
                                | "useFormatter"
                                | "useMessages"
                                | "useNow"
                                | "useTimeZone"
                        )
                    })
                    .collect();
                if !hooks.is_empty() {
                    add(
                        source,
                        format!(
                            "{} from next-intl are React hooks: in a module without \"use client\" that renders in a server component the build fails with KR8013; mark the module \"use client\" and pass locale and messages through NextIntlClientProvider, or compute the strings in the server component with createTranslator({{ locale, messages, namespace }})",
                            hooks.join(", ")
                        ),
                    );
                    break;
                }
            }
        }
        if src.contains("next/root-params") {
            add(source, "next/root-params has no Krate equivalent; read the segment from the page or layout params (await params).locale".into());
        }
        let locale = go_re(r"\blocale\s*=");
        let messages = go_re(r"\bmessages\s*=");
        for m in NEXT_INTL_PROVIDER_TAG.captures_iter(src) {
            let attrs = m.get(1).map_or("", |g| g.as_str());
            if !locale.is_match(attrs) || !messages.is_match(attrs) {
                add(source, "<NextIntlClientProvider> without locale and messages props takes them from the next-intl request config, which Krate does not load; pass locale={...} and messages={...}".into());
                break;
            }
        }
        if go_re(r#"["']next-intl/middleware["']"#).is_match(src) {
            add(source, "createMiddleware from next-intl/middleware runs on next/server and its locale redirects and rewrites are not ported; write the locale redirect (for example / to /<defaultLocale>) as Krate middleware".into());
        }
        if go_re(r#"["']next-intl/navigation["']"#).is_match(src) {
            add(source, "createNavigation from next-intl/navigation wraps next/link and next/navigation, which pull the next package into the build; use Krate's <Link> and the @krate/runtime navigation hooks with the locale prefix".into());
        }
    }
    rep.manual.extend(items);
}

/// Contentlayer 0.3 emits import assertions removed by Node 22. Change only
/// the generated index and only its exact JSON import declarations.
pub fn normalize_contentlayer_index(root: &str) -> Result<(), String> {
    let path = super::target_path(root, ".contentlayer/generated/index.mjs")?;
    let src = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    if !src.starts_with("// NOTE This file is auto-generated by Contentlayer") {
        return Ok(());
    }
    let legacy = go_re(
        r"(?m)^(import [a-zA-Z_$][a-zA-Z0-9_$]* from '\./[a-zA-Z0-9_-]+/_index\.json') assert (\{ type: 'json' \};?\r?)$",
    );
    let updated = legacy.replace_all(&src, "$1 with $2");
    if updated != src {
        super::write_file_atomic(&path, updated.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[test]
fn only_generated_json_assertions_are_updated() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(".contentlayer/generated");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("index.mjs");
    let line = "import allDocs from './Doc/_index.json' assert { type: 'json' }";
    for prefix in ["", "// NOTE This file is auto-generated by Contentlayer\n"] {
        std::fs::write(&path, format!("{prefix}{line}\n// {line}\n")).unwrap();
        normalize_contentlayer_index(tmp.path().to_str().unwrap()).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert_eq!(out.contains(" with "), !prefix.is_empty());
        assert!(out.contains(&format!("// {line}")));
    }
}
