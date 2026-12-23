//! Which JavaScript runtime runs which host function
//! (`native.host.runtime` and `native.host.islands`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use krate_diag::{Diagnostic, Severity};
use regex::Regex;

use super::Registration;
use crate::project::Project;

const CONFLICT: &str = "KR7231";
const UNUSED: &str = "KR7232";

/// What a module of the host bundle imports, by the id of the module. What is
/// left external has its specifier.
pub type Graph = BTreeMap<String, Vec<String>>;

/// One entry of `native.host.islands`.
struct Rule {
    key: String,
    runtime: String,
    /// For files. An entry without one names a package.
    files: Option<Regex>,
}

/// A name such as `sharp` or `@scope/name`, and not a path.
fn is_package(key: &str) -> bool {
    let endings = ["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "go"];
    let file = key
        .rsplit_once('.')
        .is_some_and(|(_, e)| endings.contains(&e));
    if key.is_empty() || key.starts_with(['.', '/']) || key.contains(['*', '?', '[', '\\']) || file
    {
        return false;
    }
    key.matches('/').count() == usize::from(key.starts_with('@'))
}

/// `**` stands for any part of a path, `*` and `?` stay in one directory. A path
/// without them is that file, or everything below that directory.
fn pattern(path: &str) -> Regex {
    let mut out = String::from("^");
    let mut rest = path.trim_start_matches("./").trim_end_matches('/');
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("**/") {
            out.push_str("(?:.*/)?");
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("**") {
            out.push_str(".*");
            rest = after;
            continue;
        }
        match c {
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            c => out.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
        rest = &rest[c.len_utf8()..];
    }
    out.push_str("(?:/.*)?$");
    Regex::new(&out).expect("an escaped pattern")
}

/// The package that a specifier, or a path in `node_modules`, belongs to.
pub fn package_of(path: &str) -> &str {
    let ends = path.match_indices('/').map(|(at, _)| at);
    let end = ends
        .chain([path.len()])
        .nth(usize::from(path.starts_with('@')));
    &path[..end.unwrap_or(path.len())]
}

/// The package a file is installed in.
pub fn installed_in(rel: &str) -> Option<&str> {
    let (_, inside) = rel.rsplit_once("node_modules/")?;
    Some(package_of(inside))
}

impl Rule {
    fn is_for_module(&self, rel: &str) -> bool {
        match &self.files {
            Some(files) => files.is_match(rel),
            None => installed_in(rel) == Some(&self.key),
        }
    }

    fn is_for_external(&self, specifier: &str) -> bool {
        self.files.is_none() && package_of(specifier) == self.key
    }
}

/// The functions of each runtime, and warnings.
pub type Assigned = (BTreeMap<String, Vec<Registration>>, Vec<Diagnostic>);

/// Gives every function a runtime: that of the island its code imports, or
/// `default`. `rel` turns the id of a module into its path below the root.
pub fn assign(
    project: &Project<'_>,
    all: Vec<Registration>,
    default: &str,
    islands: &BTreeMap<String, String>,
    graph: &Graph,
    rel: impl Fn(&str) -> String,
) -> Result<Assigned, Vec<Diagnostic>> {
    let rules: Vec<Rule> = islands
        .iter()
        .map(|(key, runtime)| Rule {
            key: key.clone(),
            runtime: runtime.clone(),
            files: (!is_package(key)).then(|| pattern(&key.replace('\\', "/"))),
        })
        .collect();
    // The rules that each module meets by itself.
    let own: HashMap<&str, BTreeSet<usize>> = graph
        .iter()
        .map(|(id, imports)| {
            let path = rel(id);
            let external = imports.iter().filter(|i| !graph.contains_key(*i));
            let external: Vec<&String> = external.collect();
            let meets =
                |r: &Rule| r.is_for_module(&path) || external.iter().any(|e| r.is_for_external(e));
            let met = rules.iter().enumerate().filter(|(_, r)| meets(r));
            (&**id, met.map(|(n, _)| n).collect())
        })
        .collect();
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut errors = Vec::new();
    let mut out: BTreeMap<String, Vec<Registration>> = BTreeMap::new();
    for r in all {
        // Everything the function's module reaches.
        let (mut seen, mut open) = (BTreeSet::new(), vec![&*r.from]);
        let mut met: BTreeSet<usize> = BTreeSet::new();
        while let Some(id) = open.pop() {
            if seen.insert(id) {
                met.extend(own.get(id).into_iter().flatten());
                open.extend(graph.get(id).into_iter().flatten().map(|i| &**i));
            }
        }
        used.extend(met.iter().copied());
        let others: Vec<&Rule> = met
            .iter()
            .map(|n| &rules[*n])
            .filter(|r: &&Rule| r.runtime != default)
            .collect();
        let runtimes: BTreeSet<&str> = others.iter().map(|r| &*r.runtime).collect();
        if runtimes.len() > 1 {
            let names: Vec<String> = others
                .iter()
                .map(|r| format!("{:?} ({})", r.key, r.runtime))
                .collect();
            let message = format!(
                "{} imports code assigned to different host runtimes by native.host.islands: {}",
                r.id,
                names.join(", ")
            );
            let hint = "split the export so each part imports one island, or give those entries the same runtime";
            let error = Diagnostic::new(&r.file, r.line as i64, 1, message, hint, "");
            errors.push(error.with_code(CONFLICT));
            continue;
        }
        let runtime = runtimes.first().copied().unwrap_or(default);
        out.entry(runtime.to_owned()).or_default().push(r);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let unused = rules.iter().enumerate().filter(|(n, _)| !used.contains(n));
    let warnings = unused.map(|(_, r)| {
        let message = format!("native.host.islands entry {:?} matches no host code", r.key);
        let hint = "a package name must match an imported package; a path is relative to the project root and may use * and **";
        let warning = project.in_config(UNUSED, &message, hint);
        warning.with_severity(Severity::Warning)
    });
    Ok((out, warnings.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_packages_and_paths() {
        for (key, package) in [
            ("sharp", true),
            ("@scope/name", true),
            ("@scope", false),
            ("src/lib", false),
            ("./sharp", false),
            ("db.ts", false),
            ("src/*.ts", false),
        ] {
            assert_eq!(is_package(key), package, "{key}");
        }
        assert_eq!(package_of("@a/b/c/d"), "@a/b");
        assert_eq!(package_of("sharp/lib/x"), "sharp");
        assert_eq!(
            installed_in("node_modules/.pnpm/x/node_modules/@a/b/i.js"),
            Some("@a/b")
        );
        assert_eq!(installed_in("src/a.ts"), None);
    }

    #[test]
    fn patterns_of_paths() {
        for (path, is, is_not) in [
            ("src/lib", "src/lib/a/b.ts", "src/library.ts"),
            ("./src/a.ts", "src/a.ts", "src/a_ts"),
            ("src/*.ts", "src/a.ts", "src/x/a.ts"),
            ("src/**/db.ts", "src/x/y/db.ts", "src/xdb.ts"),
            ("src/**/db.ts", "src/db.ts", "db.ts"),
            ("src/?.ts", "src/a.ts", "src/ab.ts"),
        ] {
            let re = pattern(path);
            assert!(re.is_match(is), "{path} {is}");
            assert!(!re.is_match(is_not), "{path} {is_not}");
        }
    }
}
