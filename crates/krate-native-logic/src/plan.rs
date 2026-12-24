//! Which pages of a site run on compiled scripts, and why the others do not.

use crate::{lacks, site, survey};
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
    /// How many of them run before the first picture.
    pub blocking: usize,
    /// Those and the module the start script imports for the page.
    pub loads: Vec<String>,
    /// Every script the page can reach, `import()` included.
    pub reaches: BTreeSet<String>,
    /// The markup has popovers.
    pub popovers: bool,
}

#[derive(Debug, Default)]
pub struct Plan {
    /// By path in the site.
    pub pages: BTreeMap<String, Page>,
    /// Scripts by address or, for inline ones, by a name of their own.
    pub scripts: BTreeMap<String, String>,
    /// What the bundler said of the functions in them, by script. A script
    /// with names has direct code for the runtime in it.
    pub names: BTreeMap<String, crate::direct::Names>,
    /// Reads that may be of a member compiled pages lack.
    pub warnings: BTreeSet<String>,
}

impl Plan {
    /// Reads the names the bundler wrote beside the build.
    pub fn read_names(&mut self, dir: &Path) {
        for script in self.scripts.keys() {
            let file = script.rsplit('/').next().unwrap_or(script);
            if let Ok(text) = std::fs::read_to_string(dir.join(format!("{file}.names"))) {
                let names = crate::direct::Names::parse(&text);
                self.names.insert(script.clone(), names);
            }
        }
    }
}

/// Uses that make text into code while the page runs.
const NEEDS_ENGINE: &[&str] = &[
    "eval()",
    "Function()",
    "new Function",
    "with",
    "BigInt literal",
];

/// Shadow trees and custom elements: the compiled DOM has neither yet.
const NEEDS_ENGINE_NAMES: &[&str] = &["attachShadow", "customElements"];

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
    plan_lacking(root, platform, &lacks::table())
}

/// [`plan`] with the members that compiled pages lack.
pub fn plan_lacking(
    root: &Path,
    platform: &BTreeSet<&str>,
    lacking: &BTreeSet<(&str, &str)>,
) -> std::io::Result<Plan> {
    let site = site::load(root)?;
    let mut uses: BTreeMap<String, survey::Uses> = BTreeMap::new();
    let mut out = Plan::default();
    let mut modules = BTreeMap::new();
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
        modules.insert(key.clone(), module);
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
            for n in NEEDS_ENGINE_NAMES
                .iter()
                .filter(|n| u.members.contains_key(**n) || u.globals.contains_key(**n))
            {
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
        let scripts: Vec<(&str, &str, bool)> = seen
            .iter()
            .filter_map(|k| {
                let source = out.scripts.get(k)?;
                Some((k.as_str(), source.as_str(), *modules.get(k)?))
            })
            .collect();
        let found = lacks::check(&scripts, lacking);
        why.extend(found.stays);
        out.warnings.extend(found.may);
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
                blocking: p.blocking,
                loads,
                reaches: seen,
                popovers: p.popovers,
            },
        );
    }
    Ok(out)
}

/// What the config says about one script.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    Engine,
    Compiled,
}

/// Which scripts are worth compiling.
#[derive(Clone, Debug)]
pub struct Budget {
    /// Scripts over this many bytes are candidates to stay on the engine.
    pub max_script: usize,
    /// By [`script_name`].
    pub overrides: BTreeMap<String, Keep>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_script: 256 * 1024,
            overrides: BTreeMap::new(),
        }
    }
}

/// A large script is rare when at most one page in this many can reach it: the
/// rule never takes more than that share of the site off compiled code.
const RARE: usize = 10;

/// A script the budget has something to say about.
#[derive(Clone, Debug, PartialEq)]
pub struct Judged {
    pub script: String,
    /// Bytes of JavaScript.
    pub bytes: usize,
    /// Pages that can reach it, out of `of`.
    pub pages: usize,
    pub of: usize,
    /// Its pages run on the engine. Otherwise it is large and compiled anyway.
    pub engine: bool,
    /// The config said so, not the rule.
    pub asked: bool,
}

/// The name that stays when the content of a chunk changes: `globe-entry` of
/// `assets/globe-entry-BvEfOuZQ.js`. An inline script keeps its own.
pub fn script_name(url: &str) -> &str {
    let base = url.rsplit('/').next().unwrap_or(url);
    let Some(base) = base.strip_suffix(".js") else {
        return base;
    };
    // The bundler ends a name with `-` and eight characters of the hash.
    match base.len().checked_sub(9) {
        Some(at) if at > 0 && base.as_bytes()[at] == b'-' => &base[..at],
        _ => base,
    }
}

/// Moves pages to the engine for the scripts that are too large for what they
/// give. A page cannot mix the two: what imports a script has to call into it,
/// so the whole page follows. Call once, on the result of [`plan`].
pub fn budget(plan: &mut Plan, budget: &Budget) -> Vec<Judged> {
    let of = plan.pages.len();
    let mut out = Vec::new();
    for (url, source) in &plan.scripts {
        let name = script_name(url);
        let asked = budget.overrides.get(name).copied();
        let bytes = source.len();
        let large = bytes > budget.max_script;
        if asked != Some(Keep::Engine) && !large {
            continue;
        }
        let pages = plan
            .pages
            .values()
            .filter(|p| p.reaches.contains(url))
            .count();
        if pages == 0 {
            continue;
        }
        let engine = match asked {
            Some(k) => k == Keep::Engine,
            None => pages * RARE <= of,
        };
        out.push(Judged {
            script: url.clone(),
            bytes,
            pages,
            of,
            engine,
            asked: asked.is_some(),
        });
    }
    // After counting: a page that already left still counts as a user.
    for j in out.iter().filter(|j| j.engine) {
        stay(
            plan,
            &j.script,
            &format!("{} stays on the engine", j.script),
        );
    }
    out
}

/// What compiling `javascript` bytes makes, and how long a first build takes:
/// bytes of library and seconds, fitted to the docs site of Krate (1.6 MB of
/// JavaScript, 15 MB and three minutes; 0.73 MB of it, 8 MB and 45 seconds, on
/// a busy twelve core machine).
pub fn estimate(javascript: usize) -> (usize, usize) {
    const RUNTIME_BYTES: usize = 1_500_000;
    const BYTES_PER_BYTE: usize = 9;
    const RUNTIME_SECONDS: usize = 12;
    const SECONDS_PER_MB: usize = 60;
    (
        RUNTIME_BYTES + javascript * BYTES_PER_BYTE,
        RUNTIME_SECONDS + javascript * SECONDS_PER_MB / 1_000_000,
    )
}

/// Takes the pages that can reach `script` off compiled code. A page cannot
/// mix the two: what imports a script calls into it.
pub fn stay(plan: &mut Plan, script: &str, why: &str) {
    for p in plan
        .pages
        .values_mut()
        .filter(|p| p.reaches.contains(script))
    {
        match &mut p.runs {
            Runs::Engine(all) => all.push(why.to_string()),
            runs => *runs = Runs::Engine(vec![why.to_string()]),
        }
    }
}
