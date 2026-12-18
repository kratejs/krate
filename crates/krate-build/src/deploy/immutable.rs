//! Immutable caching rules for content-hashed assets, ahead of the user's
//! header rules.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use krate_config::{Config, HeaderRule};

/// The policy of content-hashed files: their name changes with their
/// content, so a cached copy never goes stale.
pub const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// Header rules krate adds ahead of the user's.
#[derive(Debug, Clone, Default)]
pub struct AutoHeaders {
    pub rules: Vec<HeaderRule>,
    /// Hashed files left out to stay under a host's rule limit.
    pub omitted: usize,
}

/// Every file URL of the output ("/a/b.js"), `.krate` left out, sorted.
pub fn output_urls(out_dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if dir == root && e.file_name() == ".krate" {
                    continue;
                }
                walk(root, &p, out);
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push(format!("/{}", crate::check::site_rel(rel)));
            }
        }
    }
    let mut out = Vec::new();
    walk(out_dir, out_dir, &mut out);
    out.sort();
    out
}

/// The directories above a URL, nearest first, the root left out.
pub fn ancestors(url: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = url;
    while let Some(i) = cur.rfind('/') {
        if i == 0 {
            break;
        }
        cur = &cur[..i];
        out.push(cur.to_owned());
    }
    out
}

/// The content-hashed files of the output, as URL paths: the build's
/// hashed asset names (`/assets/<name>-<hash>.<ext>`, image variants).
pub fn hashed_assets(out_dir: &Path) -> Vec<String> {
    output_urls(out_dir)
        .into_iter()
        .filter(|u| is_hashed(u))
        .collect()
}

/// Whether a URL path names a content-hashed build asset (cached
/// forever): `/assets/[dir/]<name>-<hash>.<ext>` with a hash of at least
/// eight `[A-Za-z0-9_-]` characters (Rolldown's base64url hashes contain
/// `-`), or an image variant `/_krate/images/<hex>_q<n>_<n>.<ext>`.
pub fn is_hashed_asset(url: &str) -> bool {
    if let Some(rest) = url.strip_prefix("/_krate/images/") {
        let Some((stem, ext)) = rest.rsplit_once('.') else {
            return false;
        };
        let parts: Vec<&str> = stem.split('_').collect();
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        return !rest.contains('/')
            && !ext.is_empty()
            && ext
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && parts.len() == 3
            && parts[0].len() >= 8
            && parts[0]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && parts[1].strip_prefix('q').is_some_and(digits)
            && digits(parts[2]);
    }
    let Some(rest) = url.strip_prefix("/assets/") else {
        return false;
    };
    let name = rest.rsplit('/').next().unwrap_or(rest);
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let hash_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    // A '-' after a non-empty name, then eight or more hash characters.
    stem.char_indices().any(|(i, c)| {
        c == '-' && i > 0 && stem.len() - i - 1 >= 8 && stem[i + 1..].bytes().all(hash_char)
    })
}

fn is_hashed(url: &str) -> bool {
    is_hashed_asset(url)
}

/// A header rule source as a matcher: literal, a trailing `*` for the
/// rest of the path, other `*` for one segment.
fn source_matches(pattern: &str, url: &str) -> bool {
    let pattern = pattern.trim();
    if !pattern.contains('*') {
        return pattern == url;
    }
    if pattern.ends_with('*') && pattern.matches('*').count() == 1 {
        return url.starts_with(&pattern[..pattern.len() - 1]);
    }
    let mut rest = url;
    let parts: Vec<&str> = pattern.split('*').collect();
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else {
                return false;
            };
            rest = r;
            continue;
        }
        // The `*` before this part matches within one segment.
        let seg_end = rest.find('/').unwrap_or(rest.len());
        let found = if i == parts.len() - 1 {
            rest.len()
                .checked_sub(part.len())
                .filter(|&k| k <= seg_end && rest[k..] == **part)
        } else {
            rest[..seg_end.min(rest.len())]
                .find(part)
                .or_else(|| rest.find(part).filter(|&k| k <= seg_end))
        };
        let Some(k) = found else {
            return false;
        };
        rest = &rest[k + part.len()..];
    }
    rest.is_empty()
}

/// The user's rules that set Cache-Control: the rule source and its
/// literal prefix.
fn user_cache_control(cfg: &Config) -> Vec<(String, String)> {
    cfg.headers
        .iter()
        .filter(|r| !r.source.is_empty())
        .filter(|r| {
            r.headers
                .0
                .as_ref()
                .is_some_and(|m| m.keys().any(|k| k.eq_ignore_ascii_case("Cache-Control")))
        })
        .map(|r| {
            let prefix = r
                .source
                .find(['*', ':'])
                .map_or(r.source.clone(), |i| r.source[..i].to_owned());
            (r.source.clone(), prefix)
        })
        .collect()
}

/// The immutable rules: a directory whose files are all hashed becomes
/// one `/dir/*` rule, other hashed files are listed; a user rule setting
/// Cache-Control for the same files wins.
pub fn rules(cfg: &Config, out_dir: &Path) -> AutoHeaders {
    let urls = output_urls(out_dir);
    let hashed: BTreeSet<&str> = urls
        .iter()
        .map(String::as_str)
        .filter(|u| is_hashed(u))
        .collect();
    if hashed.is_empty() {
        return AutoHeaders::default();
    }
    let counts_hashed = |u: &str| {
        hashed.contains(u)
            || [".br", ".gz"]
                .iter()
                .any(|ext| u.strip_suffix(ext).is_some_and(|s| hashed.contains(s)))
    };
    let mut dirs: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for u in &urls {
        let bad = usize::from(!counts_hashed(u));
        for d in ancestors(u) {
            let st = dirs.entry(d).or_default();
            st.0 += 1;
            st.1 += bad;
        }
    }
    let user = user_cache_control(cfg);
    let covered = |u: &str| user.iter().any(|(s, _)| source_matches(s, u));
    let overlaps = |d: &str| {
        user.iter().any(|(s, prefix)| {
            source_matches(s, &format!("{d}/x"))
                || prefix.starts_with(&format!("{d}/"))
                || format!("{d}/").starts_with(prefix.as_str())
        })
    };
    let mut roots: Vec<&String> = Vec::new();
    for (d, (total, unhashed)) in &dirs {
        if *total == 0 || *unhashed != 0 || overlaps(d) {
            continue;
        }
        if roots
            .last()
            .is_some_and(|r| d.starts_with(&format!("{r}/")))
        {
            continue;
        }
        roots.push(d);
    }
    let under = |u: &str| roots.iter().any(|r| u.starts_with(&format!("{r}/")));
    let mut sources: Vec<String> = roots.iter().map(|r| format!("{r}/*")).collect();
    sources.extend(
        hashed
            .iter()
            .filter(|u| !under(u) && !covered(u))
            .map(|u| (*u).to_owned()),
    );
    AutoHeaders {
        rules: sources
            .into_iter()
            .map(|source| HeaderRule {
                source,
                headers: krate_config::gotype::GoMap(Some(
                    [(
                        "Cache-Control".to_owned(),
                        IMMUTABLE_CACHE_CONTROL.to_owned(),
                    )]
                    .into_iter()
                    .collect(),
                )),
                ..Default::default()
            })
            .collect(),
        omitted: 0,
    }
}

impl AutoHeaders {
    /// At most `limit` rules together with the user's `user_rules`: the
    /// directory rules stay, then the largest files.
    pub fn capped(self, out_dir: &Path, user_rules: usize, limit: usize) -> AutoHeaders {
        let room = limit.saturating_sub(user_rules);
        if self.rules.len() <= room {
            return self;
        }
        let total = self.rules.len();
        let (mut dirs, files): (Vec<HeaderRule>, Vec<HeaderRule>) = self
            .rules
            .into_iter()
            .partition(|r| r.source.ends_with("/*"));
        let mut sized: Vec<(u64, HeaderRule)> = files
            .into_iter()
            .map(|r| {
                let size = std::fs::metadata(out_dir.join(r.source.trim_start_matches('/')))
                    .map_or(0, |m| m.len());
                (size, r)
            })
            .collect();
        sized.sort_by(|a, b| b.0.cmp(&a.0));
        let keep = room.saturating_sub(dirs.len());
        dirs.truncate(room);
        let mut rules = dirs;
        rules.extend(sized.into_iter().take(keep).map(|(_, r)| r));
        AutoHeaders {
            omitted: total - rules.len(),
            rules,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashed_names() {
        assert!(is_hashed("/assets/index-xQ8bdSRk.js"));
        assert!(is_hashed("/assets/fonts/inter-AbCdEf12.woff2"));
        assert!(is_hashed("/_krate/images/0123abcd_q75_800.webp"));
        assert!(!is_hashed("/assets/logo.png"));
        assert!(!is_hashed("/index-xQ8bdSRk.js"));
        assert!(is_hashed("/assets/react-keys-BA7K-5hr.js"));
        assert!(is_hashed("/assets/krate-router--PrM8jXO.js"));
        assert!(!is_hashed("/assets/-AbCdEf12.js"));
    }

    #[test]
    fn header_sources_match_like_go() {
        assert!(source_matches("/assets/*", "/assets/a/b.js"));
        assert!(source_matches("/a/*.js", "/a/x.js"));
        assert!(!source_matches("/a/*.js", "/a/b/x.js"));
        assert!(source_matches("/x", "/x"));
        assert!(!source_matches("/x", "/x/"));
    }

    #[test]
    fn all_hashed_directories_become_one_rule() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "assets/index-xQ8bdSRk.js",
            "assets/index-xQ8bdSRk.js.br",
            "assets/fonts/inter-AbCdEf12.woff2",
            "_krate/images/0123abcd_q75_800.webp",
            "_krate/plugin.0123456789.css",
            "index.html",
        ] {
            let p = dir.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let cfg = Config::default_for(dir.path());
        let r = rules(&cfg, dir.path());
        let sources: Vec<&str> = r.rules.iter().map(|r| r.source.as_str()).collect();
        assert_eq!(sources, ["/_krate/images/*", "/assets/*"]);
    }
}
