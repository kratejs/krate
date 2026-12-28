//! Next's client-visible environment variables (Go's env.go).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::types::{FileKind, Report};
use super::util::{fp, re};

re!(
    PUBLIC_ENV,
    r#"process\.env(?:\.([A-Za-z_][A-Za-z0-9_]*)|\[\s*["']([^"']+)["']\s*\])"#
);
re!(
    PUBLIC_ENV_DESTRUCTURE,
    r"\{[^}]*\bNEXT_PUBLIC_\w+[^}]*\}\s*=\s*process\.env\b"
);
re!(IDENT, r"^[A-Za-z_][A-Za-z0-9_]*$");
re!(NEXT_PUBLIC_NAME, r"NEXT_PUBLIC_\w+");

const NEXT_PUBLIC_PREFIX: &str = "NEXT_PUBLIC_";

fn krate_env_name(key: &str) -> String {
    format!(
        "KRATE_PUBLIC_{}",
        key.strip_prefix(NEXT_PUBLIC_PREFIX).unwrap_or(key)
    )
}

const PUBLIC_ENV_FILES: [&str; 7] = [
    ".env",
    ".env.local",
    ".env.development",
    ".env.development.local",
    ".env.production",
    ".env.production.local",
    ".env.example",
];

/// Which env files define each NEXT_PUBLIC_* variable (names only).
pub(crate) fn read_public_env(root: &str, extra_dirs: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut seen = HashSet::new();
    let dirs: Vec<&str> = std::iter::once(root)
        .chain(extra_dirs.iter().map(String::as_str))
        .collect();
    for dir in dirs {
        for name in PUBLIC_ENV_FILES {
            let path = fp::join(&[dir, name]);
            if !seen.insert(path.clone()) {
                continue;
            }
            let Ok(data) = std::fs::read(&path) else {
                continue;
            };
            let shown = fp::rel(root, &path).unwrap_or_else(|_| name.to_string());
            for line in String::from_utf8_lossy(&data).split('\n') {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let line = line.strip_prefix("export ").unwrap_or(line);
                let Some((key, _)) = line.split_once('=') else {
                    continue;
                };
                let key = key.trim();
                if key.starts_with(NEXT_PUBLIC_PREFIX) {
                    out.entry(key.to_string()).or_default().push(shown.clone());
                }
            }
        }
    }
    out
}

/// Normalizes public env reads; reports whether the app reads a
/// NEXT_PUBLIC_ variable (when envPrefix is needed).
pub(crate) fn rewrite_public_env(
    rep: &mut Report,
    defined: &BTreeMap<String, Vec<String>>,
    cfg_env: &BTreeMap<String, String>,
) -> bool {
    let mut reads = BTreeSet::new();
    let mut renamed = BTreeSet::new();
    for f in rep.files.iter_mut() {
        if f.content.is_empty()
            || f.kind
                .is(&[FileKind::Public, FileKind::Config, FileKind::Package])
        {
            continue;
        }
        let body = f.text();
        for c in PUBLIC_ENV.captures_iter(&body) {
            let key = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
            if key.starts_with(NEXT_PUBLIC_PREFIX) && key.len() > NEXT_PUBLIC_PREFIX.len() {
                reads.insert(key.to_string());
            }
        }
        let mut changed = false;
        let body = PUBLIC_ENV
            .replace_all(&body, |c: &regex::Captures| {
                let member = c.get(1);
                let key = member.or_else(|| c.get(2)).map_or("", |m| m.as_str());
                if key.starts_with(NEXT_PUBLIC_PREFIX) {
                    if member.is_none() && IDENT.is_match(key) {
                        changed = true;
                        return format!("process.env.{key}");
                    }
                    return c[0].to_string();
                }
                if !cfg_env.contains_key(key) {
                    return c[0].to_string();
                }
                renamed.insert(key.to_string());
                changed = true;
                format!("process.env.{}", krate_env_name(key))
            })
            .into_owned();
        for m in PUBLIC_ENV_DESTRUCTURE.find_iter(&body) {
            for name in NEXT_PUBLIC_NAME.find_iter(m.as_str()) {
                reads.insert(name.as_str().to_string());
            }
        }
        f.set_text(body);
        if changed {
            f.rewrites.push("normalized process.env reads of public variables (next.config env names became KRATE_PUBLIC_*)".into());
        }
    }
    if !reads.is_empty() {
        let mut files = BTreeSet::new();
        let mut missing = Vec::new();
        for k in &reads {
            match defined.get(k).filter(|v| !v.is_empty()) {
                None => missing.push(k.clone()),
                Some(v) => files.extend(v.iter().cloned()),
            }
        }
        let mut msg = "public env vars keep their NEXT_PUBLIC_ names (envPrefix)".to_string();
        if !files.is_empty() {
            let fl: Vec<String> = files.into_iter().collect();
            msg.push_str(&format!(
                "; defined in {}: {} of {}",
                fl.join(", "),
                reads.len() - missing.len(),
                reads.len()
            ));
        }
        if !missing.is_empty() {
            msg.push_str(&format!(
                "; not found in any .env file (set them in the build environment): {}",
                missing.join(", ")
            ));
        }
        rep.note(msg);
    }
    if renamed.is_empty() {
        return !reads.is_empty();
    }
    let parts: Vec<String> = renamed
        .iter()
        .map(|k| format!("{k} -> {} (set in next.config env)", krate_env_name(k)))
        .collect();
    rep.manual(
        "environment",
        format!("next.config env variables are not copied; set them for the Krate build: {}", parts.join("; ")),
        "Krate inlines KRATE_PUBLIC_* (and the prefixes in envPrefix) at build time (process.env.KRATE_PUBLIC_NAME). Define the renamed variables in your .env files or the build environment; values were not written into source",
    );
    !reads.is_empty()
}
