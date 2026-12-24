//! The scripts of a built site and which pages load them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct PageScripts {
    /// Files (relative to the root) and inline scripts (`page#n`).
    pub scripts: BTreeSet<String>,
    /// The same in the order they run; page modules, which the start script
    /// imports, are not in it.
    pub order: Vec<String>,
    /// How many of them a browser runs before it shows the page: up to the
    /// last one without `defer`, `async` or `type=module`.
    pub blocking: usize,
    /// Scripts of another origin.
    pub remote: BTreeSet<String>,
    /// The markup has popovers, which work without a script naming them.
    pub popovers: bool,
    /// The markup declares shadow roots, which compiled pages do not have.
    pub shadow: bool,
    /// The ids of the markup, which are names of the window.
    pub ids: BTreeSet<String>,
}

#[derive(Debug)]
pub struct Script {
    pub source: String,
    pub module: bool,
    pub inline: bool,
}

#[derive(Debug, Default)]
pub struct Site {
    pub pages: BTreeMap<String, PageScripts>,
    pub scripts: BTreeMap<String, Script>,
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(i) = rest.find(name) {
        let before = rest[..i].chars().next_back();
        let after = &rest[i + name.len()..];
        if before.is_some_and(char::is_whitespace) {
            if let Some(v) = after.strip_prefix('=') {
                return Some(match v.chars().next() {
                    Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or("").to_string(),
                    _ => v
                        .split(|c: char| c.is_whitespace() || c == '>')
                        .next()
                        .unwrap_or("")
                        .to_string(),
                });
            }
            return Some(String::new());
        }
        rest = after;
    }
    None
}

/// The path in the site that `url`, written in `from`, names.
pub fn resolve(from: &str, url: &str) -> Option<String> {
    if url.starts_with("//") || url.contains("://") || url.starts_with("data:") {
        return None;
    }
    let url = url.split(['?', '#']).next()?;
    let mut parts: Vec<&str> = if url.starts_with('/') {
        vec![]
    } else {
        let mut v: Vec<&str> = from.split('/').collect();
        v.pop();
        v
    };
    for p in url.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

pub fn load(root: &Path) -> std::io::Result<Site> {
    let mut all = Vec::new();
    files(root, &mut all);
    let mut site = Site::default();
    for path in all
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
    {
        let name = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let html = std::fs::read_to_string(path)?;
        let mut page = PageScripts::default();
        let mut rest = html.as_str();
        let mut n = 0;
        let (mut now, mut later) = (Vec::new(), Vec::new());
        while let Some(i) = rest.find("<script") {
            rest = &rest[i + 7..];
            let Some(end) = rest.find('>') else { break };
            let tag = &rest[..end];
            rest = &rest[end + 1..];
            let body = rest.find("</script").map_or("", |e| &rest[..e]);
            let kind = attr(tag, "type").unwrap_or_default();
            let late = kind == "module" || attr(tag, "defer").is_some();
            if !matches!(kind.as_str(), "" | "module" | "text/javascript") {
                continue;
            }
            for a in ["src", "data-krate-page"] {
                match attr(tag, a) {
                    None => {}
                    Some(url) => match resolve(&name, &url) {
                        Some(file) => {
                            page.scripts.insert(file.clone());
                            if a == "src" {
                                (if late { &mut later } else { &mut now }).push(file.clone());
                                if !late && attr(tag, "async").is_none() {
                                    page.blocking = now.len();
                                }
                            }
                            if let Ok(source) = std::fs::read_to_string(root.join(&file)) {
                                site.scripts.entry(file).or_insert(Script {
                                    source,
                                    module: kind == "module",
                                    inline: false,
                                });
                            }
                        }
                        None => {
                            page.remote.insert(url);
                        }
                    },
                }
            }
            if attr(tag, "src").is_none() && !body.trim().is_empty() {
                // The same inline script on many pages is one script.
                let known = site
                    .scripts
                    .iter()
                    .find(|(_, s)| s.inline && s.source == body)
                    .map(|(k, _)| k.clone());
                let key = known.unwrap_or_else(|| format!("{name}#{n}"));
                n += 1;
                page.scripts.insert(key.clone());
                (if late { &mut later } else { &mut now }).push(key.clone());
                if !late {
                    page.blocking = now.len();
                }
                site.scripts.entry(key).or_insert(Script {
                    source: body.to_string(),
                    module: kind == "module",
                    inline: true,
                });
            }
        }
        now.append(&mut later);
        page.order = now;
        page.shadow = html.contains("shadowrootmode=");
        page.popovers = html.contains("popovertarget") || html.contains(" popover");
        page.ids = ids(&html);
        site.pages.insert(name, page);
    }
    Ok(site)
}

/// The values of the `id` attributes of a document, quoted or not.
fn ids(html: &str) -> BTreeSet<String> {
    let value = |rest: &str| {
        let end = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => return rest[1..].split(q).next().map(str::to_string),
            _ => rest.find(|c: char| c.is_ascii_whitespace() || c == '>'),
        };
        end.map(|end| rest[..end].to_string())
    };
    html.match_indices(" id=")
        .filter_map(|(at, found)| value(&html[at + found.len()..]))
        .filter(|id| !id.is_empty())
        .collect()
}
