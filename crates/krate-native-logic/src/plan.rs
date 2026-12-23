//! Which pages of a site run on compiled scripts, and why the others do not.

use crate::{site, survey};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// What a page runs on in a release.
#[derive(Clone, Debug, PartialEq)]
pub enum Runs {
    Compiled,
    /// Compiled, with these scripts of other origins in an engine beside it.
    Beside(Vec<String>),
    /// All its scripts in the engine, for these reasons.
    Engine(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Page {
    pub runs: Runs,
    /// The scripts in the order they run.
    pub order: Vec<String>,
    /// Those and the module the start script imports for the page.
    pub loads: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Plan {
    /// By path in the site.
    pub pages: BTreeMap<String, Page>,
    /// Scripts by address or, for inline ones, by a name of their own.
    pub scripts: BTreeMap<String, String>,
}

/// Uses that make text into code while the page runs.
const NEEDS_ENGINE: &[&str] = &[
    "eval()",
    "Function()",
    "new Function",
    "with",
    "BigInt literal",
];

/// Names a page finds on `globalThis` without any script.
pub fn platform() -> BTreeSet<&'static str> {
    include_str!("platform.txt").split_whitespace().collect()
}

/// The globals of a script that no page of the platform has: what a script of
/// another origin may define.
fn foreign(u: &survey::Uses, platform: &BTreeSet<&str>) -> Vec<String> {
    u.globals
        .keys()
        .filter(|g| !platform.contains(g.as_str()))
        .cloned()
        .collect()
}

/// Reads the built site in `root`. `platform` has the names compiled pages
/// find on `globalThis`.
pub fn plan(root: &Path, platform: &BTreeSet<&str>) -> std::io::Result<Plan> {
    let site = site::load(root)?;
    let mut uses: BTreeMap<String, survey::Uses> = BTreeMap::new();
    let mut out = Plan::default();
    let mut queue: Vec<String> = site.scripts.keys().cloned().collect();
    while let Some(key) = queue.pop() {
        if uses.contains_key(&key) {
            continue;
        }
        let (source, module) = match site.scripts.get(&key) {
            Some(s) => (s.source.clone(), s.module),
            None => match std::fs::read_to_string(root.join(&key)) {
                Ok(s) => (s, true),
                Err(_) => continue,
            },
        };
        let u = survey::survey(&source, module);
        queue.extend(
            u.imports
                .iter()
                .chain(&u.dynamic)
                .filter_map(|i| site::resolve(&key, i)),
        );
        uses.insert(key.clone(), u);
        out.scripts.insert(key, source);
    }
    for (page, p) in &site.pages {
        let mut seen = BTreeSet::new();
        let mut queue: Vec<String> = p.scripts.iter().cloned().collect();
        let mut why = BTreeSet::new();
        while let Some(k) = queue.pop() {
            if !seen.insert(k.clone()) {
                continue;
            }
            let Some(u) = uses.get(&k) else {
                why.insert(format!("{k} is not in the site"));
                continue;
            };
            for n in NEEDS_ENGINE.iter().filter(|n| u.features.contains_key(**n)) {
                why.insert(format!("{k} uses {n}"));
            }
            // Without a script of another origin a missing global is the
            // page's own mistake, in every engine.
            if !p.remote.is_empty() {
                for g in foreign(u, platform) {
                    why.insert(format!(
                        "{k} reads `{g}`, which a script of another origin may define"
                    ));
                }
            }
            queue.extend(
                u.imports
                    .iter()
                    .chain(&u.dynamic)
                    .filter_map(|i| site::resolve(&k, i)),
            );
        }
        let runs = if !why.is_empty() {
            Runs::Engine(why.into_iter().collect())
        } else if !p.remote.is_empty() {
            Runs::Beside(p.remote.iter().cloned().collect())
        } else {
            Runs::Compiled
        };
        let loads = p.scripts.iter().cloned().collect();
        out.pages.insert(
            page.clone(),
            Page {
                runs,
                order: p.order.clone(),
                loads,
            },
        );
    }
    Ok(out)
}
