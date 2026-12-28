//! The modules of a page that run in the browser, as a tree-shaking
//! bundler keeps them: a module is kept when something reads one of its
//! exports, or when it has side effects and is imported. A module's
//! stylesheet imports ship with it.
//!
//! A package that declares `"sideEffects": false` (or the list of files
//! that have side effects) promises that its other modules only define
//! their exports, so importing one component from a barrel
//! (`export * from './card/card'` for every component) keeps only that
//! component, its stylesheet and what it uses. Project modules, and
//! packages without the field, are assumed to have side effects.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use krate_frontend::graph::{BindingKind, ImportKind, ImportRecord, ModuleInfo};
use krate_ir::modules::ModuleSet;

use crate::tiers::TierAnalyzer;

/// What a page keeps: module indices in the set, and the global
/// stylesheets they import (canonical paths), in the order the browser
/// runs them.
#[derive(Debug, Default)]
pub(crate) struct Reached {
    pub modules: BTreeSet<usize>,
    pub stylesheets: Vec<String>,
}

/// The modules and stylesheets reached from `roots` (a page and its
/// layouts), in order.
pub(crate) fn reach(set: &ModuleSet<'_>, roots: &[usize], tiers: &TierAnalyzer) -> Reached {
    let mut links: HashMap<(usize, &str), usize> = HashMap::new();
    for l in set.links() {
        if !l.dynamic {
            links.insert((l.from, l.specifier), l.to);
        }
    }
    let mut w = Walk {
        set,
        tiers,
        links,
        infos: HashMap::new(),
        exports: HashMap::new(),
        provided: HashSet::new(),
        out: Reached::default(),
    };
    for &r in roots {
        w.include(r);
    }
    w.out
}

enum Step {
    Include(usize),
    Provide(usize, Vec<String>),
    Style(String),
}

struct Walk<'s, 'a> {
    set: &'s ModuleSet<'a>,
    tiers: &'s TierAnalyzer,
    links: HashMap<(usize, &'a str), usize>,
    infos: HashMap<usize, Arc<ModuleInfo>>,
    /// The names each module exports, `export *` included.
    exports: HashMap<usize, Arc<HashSet<String>>>,
    provided: HashSet<(usize, String)>,
    out: Reached,
}

impl<'a> Walk<'_, 'a> {
    fn info(&mut self, i: usize) -> Arc<ModuleInfo> {
        let set = self.set;
        self.infos
            .entry(i)
            .or_insert_with(|| {
                let m = set.get(i);
                Arc::new(krate_frontend::graph::module_info(
                    m.program, m.source, m.path,
                ))
            })
            .clone()
    }

    fn target(&self, from: usize, r: &ImportRecord) -> Option<usize> {
        self.links.get(&(from, r.specifier.as_str())).copied()
    }

    /// The module runs: its imports run too, in source order.
    fn include(&mut self, i: usize) {
        // Use heap frames for arbitrarily long forwarding chains. Reverse
        // each new batch so imports and CSS still run depth-first in order.
        let mut stack = vec![Step::Include(i)];
        while let Some(step) = stack.pop() {
            let start = stack.len();
            match step {
                Step::Include(m) => self.imports(m, &mut stack),
                Step::Provide(m, names) => self.provide(m, &names, &mut stack),
                Step::Style(path) => {
                    if !self.out.stylesheets.contains(&path) {
                        self.out.stylesheets.push(path);
                    }
                }
            }
            stack[start..].reverse();
        }
    }

    fn imports(&mut self, i: usize, stack: &mut Vec<Step>) {
        if !self.out.modules.insert(i) {
            return;
        }
        let info = self.info(i);
        let m = self.set.get(i);
        let scoping = m.semantic.scoping();
        for r in &info.imports {
            if r.type_only
                || r.elided
                || matches!(r.kind, ImportKind::Dynamic | ImportKind::Require)
            {
                continue;
            }
            let resolved_css = self.tiers.resolve(m.path, &r.specifier).or_else(|| {
                let is_plain_css = r.specifier.to_ascii_lowercase().ends_with(".css")
                    && !r.specifier.to_ascii_lowercase().ends_with(".module.css");
                if !is_plain_css {
                    return None;
                }
                let from_dir = std::path::Path::new(m.path)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                crate::client::resolve_css_specifier(self.tiers, &r.specifier, &from_dir)
            });
            if let Some(path) = resolved_css
                && path.ends_with(".css")
                && !path.ends_with(".module.css")
            {
                let path = krate_diag::paths::canonicalize(&path)
                    .map_or(path, |p| p.to_string_lossy().into_owned());
                stack.push(Step::Style(path));
                continue;
            }
            let Some(t) = self.target(i, r) else { continue };
            if r.kind == ImportKind::SideEffect || has_side_effects(self.set.get(t).path) {
                stack.push(Step::Include(t));
            }
            if r.kind != ImportKind::Static {
                continue;
            }
            let used: Vec<String> = r
                .bindings
                .iter()
                .filter(|b| !b.type_only && !b.elided)
                .filter(|b| {
                    scoping
                        .get_root_binding(b.local.as_str().into())
                        .is_some_and(|s| scoping.get_resolved_references(s).any(|r| r.is_value()))
                })
                .map(|b| match b.kind {
                    BindingKind::Namespace => "*".to_owned(),
                    _ => b.imported.clone(),
                })
                .collect();
            stack.push(Step::Provide(t, used));
        }
    }

    /// Something reads `names` from module `i` ("*": its namespace).
    fn provide(&mut self, i: usize, names: &[String], stack: &mut Vec<Step>) {
        let names: Vec<&String> = names
            .iter()
            .filter(|n| self.provided.insert((i, (*n).clone())))
            .collect();
        if names.is_empty() {
            return;
        }
        stack.push(Step::Include(i));
        let all = names.iter().any(|n| *n == "*");
        let info = self.info(i);
        // Re-exports in source order, so stylesheets keep the order the
        // re-exporting module gives them.
        for r in &info.imports {
            if r.type_only {
                continue;
            }
            let Some(t) = self.target(i, r) else { continue };
            match r.kind {
                ImportKind::ReexportNamed => {
                    let wanted: Vec<String> = r
                        .bindings
                        .iter()
                        .filter(|b| !b.type_only && (all || names.iter().any(|n| **n == b.local)))
                        .map(|b| b.imported.clone())
                        .collect();
                    stack.push(Step::Provide(t, wanted));
                }
                ImportKind::ReexportAll if !r.bindings.is_empty() => {
                    // `export * as ns from`: the whole namespace.
                    if all
                        || names
                            .iter()
                            .any(|n| r.bindings.iter().any(|b| b.local == **n))
                    {
                        stack.push(Step::Provide(t, vec!["*".to_owned()]));
                    }
                }
                ImportKind::ReexportAll => {
                    if all {
                        stack.push(Step::Provide(t, vec!["*".to_owned()]));
                        continue;
                    }
                    let own: HashSet<&str> =
                        info.exports.names.iter().map(String::as_str).collect();
                    let exported = self.exports_of(t);
                    let wanted: Vec<String> = names
                        .iter()
                        .filter(|n| n.as_str() != "default" && !own.contains(n.as_str()))
                        .filter(|n| exported.contains(n.as_str()))
                        .map(|n| (*n).clone())
                        .collect();
                    stack.push(Step::Provide(t, wanted));
                }
                _ => {}
            }
        }
    }

    /// The names module `i` exports, through `export *` too.
    fn exports_of(&mut self, i: usize) -> Arc<HashSet<String>> {
        // Postorder evaluation. A placeholder terminates star cycles,
        // just as in a recursive walk.
        let mut stack = vec![(i, false)];
        while let Some((m, finish)) = stack.pop() {
            if !finish && self.exports.contains_key(&m) {
                continue;
            }
            let info = self.info(m);
            if !finish {
                self.exports.insert(m, Arc::new(HashSet::new()));
                stack.push((m, true));
                for r in info.imports.iter().rev() {
                    if !r.type_only
                        && r.kind == ImportKind::ReexportAll
                        && r.bindings.is_empty()
                        && let Some(t) = self.target(m, r)
                    {
                        stack.push((t, false));
                    }
                }
                continue;
            }
            let mut names: HashSet<String> = info.exports.names.iter().cloned().collect();
            for r in &info.imports {
                if r.type_only {
                    continue;
                }
                match r.kind {
                    ImportKind::ReexportNamed | ImportKind::ReexportAll
                        if !r.bindings.is_empty() =>
                    {
                        names.extend(r.bindings.iter().map(|b| b.local.clone()));
                    }
                    ImportKind::ReexportAll => {
                        if let Some(t) = self.target(m, r) {
                            names.extend(
                                self.exports[&t].iter().filter(|n| *n != "default").cloned(),
                            );
                        }
                    }
                    _ => {}
                }
            }
            self.exports.insert(m, Arc::new(names));
        }
        self.exports[&i].clone()
    }
}

/// The `sideEffects` field of one package.json.
#[derive(Debug)]
struct SideEffects {
    dir: PathBuf,
    /// Every module may have side effects (the field is absent, true or
    /// not understood).
    all: bool,
    patterns: Vec<Vec<String>>,
}

/// Parsed sideEffects fields by package.json path, with its mtime.
type SideEffectsCache = HashMap<PathBuf, (std::time::SystemTime, Arc<SideEffects>)>;

fn package_side_effects(pkg: &Path) -> Arc<SideEffects> {
    static CACHE: OnceLock<Mutex<SideEffectsCache>> = OnceLock::new();
    let mtime = std::fs::metadata(pkg)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::UNIX_EPOCH);
    let cache = CACHE.get_or_init(Default::default);
    if let Some((t, e)) = cache.lock().expect("sideEffects cache").get(pkg)
        && *t == mtime
    {
        return e.clone();
    }
    let dir = pkg.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut e = SideEffects {
        dir,
        all: true,
        patterns: Vec::new(),
    };
    let field = std::fs::read_to_string(pkg)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("sideEffects").cloned());
    match field {
        Some(serde_json::Value::Bool(b)) => e.all = b,
        Some(serde_json::Value::Array(list)) => {
            e.all = false;
            for g in list {
                match g.as_str().and_then(glob_segments) {
                    Some(p) => e.patterns.push(p),
                    None => e.all = true,
                }
            }
        }
        _ => {}
    }
    let e = Arc::new(e);
    cache
        .lock()
        .expect("sideEffects cache")
        .insert(pkg.to_path_buf(), (mtime, e.clone()));
    e
}

/// A sideEffects pattern as bundlers read it: one without a slash matches
/// the file name anywhere in the package, any other is relative to the
/// package directory; `*` stays within a segment, `**` crosses segments.
fn glob_segments(g: &str) -> Option<Vec<String>> {
    let g = g.trim();
    let g = g.strip_prefix("./").unwrap_or(g);
    if g.is_empty() {
        return None;
    }
    let mut segs: Vec<String> = g.split('/').map(str::to_owned).collect();
    if !g.contains('/') {
        segs.insert(0, "**".to_owned());
    }
    Some(segs)
}

fn glob_match(pattern: &[String], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((p, rest)) if p == "**" => (0..=path.len()).any(|k| glob_match(rest, &path[k..])),
        Some((p, rest)) => path.split_first().is_some_and(|(s, tail)| {
            segment_match(p.as_bytes(), s.as_bytes()) && glob_match(rest, tail)
        }),
    }
}

fn segment_match(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|k| segment_match(rest, &s[k..])),
        Some((b'?', rest)) => !s.is_empty() && segment_match(rest, &s[1..]),
        Some((c, rest)) => s.first() == Some(c) && segment_match(rest, &s[1..]),
    }
}

/// Whether importing the module at `path` may do more than define its
/// exports, by the nearest package.json's `sideEffects`.
pub(crate) fn has_side_effects(path: &str) -> bool {
    let p = Path::new(path);
    let Some(pkg) = p
        .ancestors()
        .skip(1)
        .map(|d| d.join("package.json"))
        .find(|f| f.is_file())
    else {
        return true;
    };
    let e = package_side_effects(&pkg);
    if e.all {
        return true;
    }
    let Ok(rel) = p.strip_prefix(&e.dir) else {
        return true;
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    let segs: Vec<&str> = rel.split('/').collect();
    e.patterns.iter().any(|pat| glob_match(pat, &segs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_effect_globs() {
        let m = |g: &str, p: &str| {
            let segs: Vec<&str> = p.split('/').collect();
            glob_match(&glob_segments(g).unwrap(), &segs)
        };
        assert!(m("*.css", "src/card/card.css"));
        assert!(m("*.css", "tokens.css"));
        assert!(!m("*.css", "src/card/card.tsx"));
        assert!(m("./src/polyfill.js", "src/polyfill.js"));
        assert!(!m("./src/polyfill.js", "lib/src/polyfill.js"));
        assert!(m("src/**/*.ts", "src/a/b/c.ts"));
        assert!(m("src/**/*.ts", "src/c.ts"));
    }
}

#[cfg(test)]
mod deep_graph {
    use super::*;

    #[test]
    fn long_forwarding_chain_preserves_reachability() {
        struct Chain;
        impl krate_ir::SourceLoader for Chain {
            fn resolve(&self, _: &str, spec: &str) -> Option<String> {
                Some(spec.to_owned())
            }
            fn load(&self, path: &str) -> Option<String> {
                let n = path.trim_end_matches(".ts").parse::<usize>().unwrap();
                Some(if n == 20000 {
                    "export const x = 1;".to_owned()
                } else {
                    format!("export {{x}} from '{}.ts';", n + 1)
                })
            }
        }
        let alloc = oxc_allocator::Allocator::default();
        let mut set = ModuleSet::new();
        let cfg = Default::default();
        let page = set
            .add_entry(
                &alloc,
                "page.ts",
                "import {x} from '1.ts'; console.log(x);",
                &cfg,
            )
            .unwrap();
        set.load_imports(&alloc, &cfg, &Chain);
        assert!(set.errors.is_empty());
        let tiers = TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
        assert_eq!(reach(&set, &[page], &tiers).modules.len(), 20001);
    }
}
