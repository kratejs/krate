//! package.json: Krate scripts, @krate dependency ranges and the removal of
//! next, next-auth and @next/env (Go's packagedeps.go and the package plan
//! of nextjs.go).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use krate_config::json::Json;

use super::gojson::{self, decode_any, get, get_mut, marshal_package_json, set, string};
use super::nextauth_decl::mask_comments;
use super::types::{FileKind, ManualItem, PlannedFile, Report, Severity};
use super::util::{file_exists, fp, go_re, join, re};
use super::{is_module_source, skip_dir};

/// One @krate package a release publishes.
#[derive(Clone, Debug)]
pub(crate) struct KrateRelease {
    pub name: String,
    pub dir: String,
    pub version: String,
}

/// The release table Go generates from the package.json files
/// (scripts/gen-krate-versions.mjs); `pnpm check:version` keeps it current.
static KRATE_RELEASES: LazyLock<Vec<KrateRelease>> = LazyLock::new(|| {
    let src = include_str!("../../../../packages/compiler/internal/migrate/krateversions_gen.go");
    let row = go_re(r#"\{Name: "([^"]+)", Dir: "([^"]+)", Version: "([^"]+)"\}"#);
    row.captures_iter(src)
        .map(|c| KrateRelease {
            name: c[1].to_string(),
            dir: c[2].to_string(),
            version: c[3].to_string(),
        })
        .collect()
});

pub(crate) fn krate_release_for(name: &str) -> Option<KrateRelease> {
    #[cfg(test)]
    if let Some(r) = test_releases::lookup(name) {
        return Some(r);
    }
    KRATE_RELEASES.iter().find(|r| r.name == name).cloned()
}

/// Release rows a unit test puts in place of the generated table (Go's
/// tests reassign the package variable).
#[cfg(test)]
pub(crate) mod test_releases {
    use std::cell::RefCell;

    use super::KrateRelease;

    thread_local! {
        static ROWS: RefCell<Vec<KrateRelease>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn set(rows: Vec<(&str, &str, &str)>) {
        ROWS.with(|r| {
            *r.borrow_mut() = rows
                .into_iter()
                .map(|(name, dir, version)| KrateRelease {
                    name: name.into(),
                    dir: dir.into(),
                    version: version.into(),
                })
                .collect()
        });
    }

    pub(crate) fn lookup(name: &str) -> Option<KrateRelease> {
        ROWS.with(|r| r.borrow().iter().find(|x| x.name == name).cloned())
    }
}

/// Picks the dependency range written for each @krate package.
#[derive(Clone, Debug, Default)]
pub(crate) struct KrateSpecs {
    version: String,
    root: String,
    checkout: String,
    fallback: Cell<bool>,
}

impl KrateSpecs {
    pub(crate) fn new(root: &str, version: &str, checkout: &str) -> Self {
        let mut s = KrateSpecs {
            version: version.strip_prefix('v').unwrap_or(version).to_string(),
            root: root.to_string(),
            ..Default::default()
        };
        if s.dev() {
            s.checkout = if checkout.is_empty() {
                find_krate_checkout(root)
            } else {
                checkout.to_string()
            };
        }
        s
    }

    fn dev(&self) -> bool {
        self.version.is_empty() || self.version.starts_with("dev")
    }

    pub(crate) fn spec(&self, name: &str) -> String {
        let rel = krate_release_for(name);
        if !self.dev() {
            return match rel {
                // Source checkouts have an unstamped release table. Published
                // tables can pin different versions for individual packages.
                Some(r)
                    if r.version == "0.1.0"
                        && self.version == env!("CARGO_PKG_VERSION")
                        && KRATE_RELEASES.iter().all(|row| row.version == "0.1.0") =>
                {
                    format!("^{}", self.version)
                }
                Some(r) => format!("^{}", r.version),
                None => format!("^{}", self.version),
            };
        }
        if let Some(r) = rel {
            let dir = fp::join(&[&self.checkout, "packages", &r.dir]);
            if !self.checkout.is_empty()
                && file_exists(join(&dir, "package.json"))
                && let Ok(rel) = fp::rel(&self.root, &dir)
            {
                return format!("link:{rel}");
            }
        }
        self.fallback.set(true);
        "latest".into()
    }

    pub(crate) fn info(&self) -> String {
        if !self.fallback.get() {
            return String::new();
        }
        "this krate is a development build and no Krate checkout was found next to it, so the @krate/* dependencies were written as \"latest\"; pin them to a released version".into()
    }
}

pub(crate) fn spec_or_latest(specs: Option<&KrateSpecs>, name: &str) -> String {
    specs.map_or_else(|| "latest".into(), |s| s.spec(name))
}

fn eval_symlinks(p: &str) -> Option<String> {
    krate_diag::paths::canonicalize(p)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// The Krate repository the running krate belongs to: KRATE_BINARY, the
/// executable, or the @krate/core the project resolves.
fn find_krate_checkout(root: &str) -> String {
    let mut starts = Vec::new();
    if let Ok(p) = std::env::var("KRATE_BINARY")
        && !p.is_empty()
    {
        starts.push(p);
    }
    if let Ok(p) = std::env::current_exe() {
        starts.push(p.to_string_lossy().into_owned());
    }
    let mut d = root.to_string();
    loop {
        starts.push(fp::join(&[&d, "node_modules", "@krate", "core"]));
        let parent = fp::dir(&d);
        if parent == d {
            break;
        }
        d = parent;
    }
    for p in starts {
        let mut abs = fp::abs(&p);
        if let Some(real) = eval_symlinks(&abs) {
            abs = real;
        }
        let mut d = abs;
        let mut i = 0;
        while i < 8 && fp::dir(&d) != d {
            if file_exists(fp::join(&[&d, "packages", "core", "package.json"]))
                && file_exists(fp::join(&[&d, "packages", "compiler", "go.mod"]))
            {
                return eval_symlinks(&d).unwrap_or(d);
            }
            d = fp::dir(&d);
            i += 1;
        }
    }
    String::new()
}

const NEXT_PACKAGES: [&str; 8] = [
    "next",
    "next-auth",
    "@next/env",
    "next-contentlayer",
    "next-contentlayer2",
    "@next/bundle-analyzer",
    "@next/mdx",
    "next-transpile-modules",
];

re!(
    NEXT_PACKAGE_IMPORT,
    r#"(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*|\bdeclare\s+module\s*)["'](next|next-auth|@next/env|next-contentlayer2?|@next/bundle-analyzer|@next/mdx|next-transpile-modules)(?:/[^"']*)?["']"#
);
re!(
    NEXT_INVOCATION,
    r"^((?:npx|bunx)\s+|(?:pnpm|yarn)\s+(?:exec\s+)?)?next(?:\s+(\S+))?(.*)$"
);
re!(NEXT_BUNDLER_FLAG, r"(^|\s)--(?:turbopack|turbo|webpack)\b");
re!(NEXT_PORT_FLAG, r"(^|\s)-p\b");
re!(NEXT_HOST_FLAG, r"(^|\s)-H\b");
re!(NEXT_STANDALONE, r"\.next/standalone");
re!(
    pub(crate) NEXT_BIN,
    r"(?:^|[\s;&|(])(?:npx\s+|pnpm\s+(?:exec\s+)?|yarn\s+|bunx\s+)?next(?:\s|$)"
);
re!(SCRIPT_SEPARATOR, r"&&|\|\||;");
re!(
    SCRIPT_ENV_PREFIX,
    r#"^(?:(?:[A-Za-z_][A-Za-z0-9_]*=(?:"[^"]*"|'[^']*'|\S*)|cross-env(?:-shell)?|env|dotenv(?:\s+(?:-[ecpv]\s+\S+|-\S+))*\s+--)\s+)*"#
);
re!(
    STATIC_SERVE_CMD,
    r"^(?:npx(?:\s+(?:-y|--yes))?\s+|pnpm\s+dlx\s+|bunx\s+)?serve((?:\s+\S+)*)\s*$"
);
re!(
    KRATE_IMPORT_PACKAGE,
    r#"(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)["'](@krate/[a-z0-9-]+)(?:/[^"']*)?["']"#
);

/// Walks root like filepath.WalkDir (lexical order), calling visit with the
/// slash path relative to root and whether it is a directory. visit returns
/// false for a directory to skip it; stop aborts the walk.
pub(crate) fn walk(root: &str, visit: &mut dyn FnMut(&str, &str, bool) -> WalkStep) {
    fn inner(root: &str, dir: &str, visit: &mut dyn FnMut(&str, &str, bool) -> WalkStep) -> bool {
        let Ok(rd) = std::fs::read_dir(if dir.is_empty() {
            root.to_string()
        } else {
            join(root, dir)
        }) else {
            return true;
        };
        let mut entries: Vec<(String, bool)> = rd
            .filter_map(|e| e.ok())
            .map(|e| {
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                (e.file_name().to_string_lossy().into_owned(), is_dir)
            })
            .collect();
        entries.sort();
        for (name, is_dir) in entries {
            let rel = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            match visit(&rel, &name, is_dir) {
                WalkStep::Stop => return false,
                WalkStep::Skip => continue,
                WalkStep::Continue => {
                    if is_dir && !inner(root, &rel, visit) {
                        return false;
                    }
                }
            }
        }
        true
    }
    inner(root, "", visit);
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum WalkStep {
    Continue,
    Skip,
    Stop,
}

/// The project files that still import each of next, next-auth and
/// @next/env after the migration.
fn remaining_next_importers(root: &str, rep: &Report) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut note = |label: &str, src: &str| {
        for m in NEXT_PACKAGE_IMPORT.captures_iter(&mask_comments(src)) {
            out.entry(m[1].to_string())
                .or_default()
                .insert(label.to_string());
        }
    };
    let mut planned_source = BTreeSet::new();
    for f in &rep.files {
        if !f.source.is_empty() {
            planned_source.insert(f.source.clone());
        }
        if f.kind.is(&[FileKind::Package, FileKind::Public]) || f.content.is_empty() {
            continue;
        }
        note(&f.target, &f.text());
    }
    let moved: BTreeSet<&str> = rep.move_aside.iter().map(String::as_str).collect();
    let mut count = 0;
    let mut incomplete = false;
    walk(root, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) || moved.contains(rel) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        if moved.contains(rel)
            || planned_source.contains(rel)
            || (!is_module_source(rel) && !rel.ends_with(".d.ts"))
        {
            return WalkStep::Continue;
        }
        let base = fp::base(rel);
        if base == "next-env.d.ts" || base.starts_with("next.config.") {
            return WalkStep::Continue;
        }
        count += 1;
        if count > 20000 {
            incomplete = true;
            return WalkStep::Stop;
        }
        if let Ok(path) = super::target_path(root, rel)
            && let Ok(data) = std::fs::read(path)
        {
            note(rel, &String::from_utf8_lossy(&data));
        } else {
            incomplete = true;
        }
        WalkStep::Continue
    });
    if incomplete {
        for name in NEXT_PACKAGES {
            out.entry(name.into())
                .or_default()
                .insert("incomplete project scan".into());
        }
    }
    out.into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

/// How the output: 'standalone' translation shows in the package scripts.
#[derive(Clone, Debug, Default)]
pub(crate) struct NodeDeploy {
    pub on: bool,
    pub rel: String,
}

impl NodeDeploy {
    pub(crate) fn script(&self, name: &str) -> String {
        if self.on {
            match name {
                "build" => return "krate deploy".into(),
                "start" => {
                    return if self.rel.is_empty() {
                        "node dist/.krate/server/server.mjs".into()
                    } else {
                        format!("node dist/.krate/server/{}/server.mjs", self.rel)
                    };
                }
                _ => {}
            }
        }
        format!("krate {name}")
    }
}

/// Maps `next <cmd>` in package scripts to Krate commands; reports whether
/// a script still runs next.
fn rewrite_next_scripts(
    scripts: &mut Json,
    node: &NodeDeploy,
    rep: &mut Report,
    rewrites: &mut Vec<String>,
) -> bool {
    let mut next_stays = false;
    let mut names: Vec<String> = gojson::obj(scripts)
        .map(|p| p.iter().map(|(k, _)| k.clone()).collect())
        .unwrap_or_default();
    names.sort();
    names.dedup();
    for name in names {
        let Some(old) = get(scripts, &name)
            .and_then(|v| v.as_str())
            .map(str::to_string)
        else {
            continue;
        };
        if node.on && name == "start" && NEXT_STANDALONE.is_match(&old) {
            let cmd = node.script("start");
            set(scripts, &name, string(&cmd));
            rewrites.push(format!(
                "scripts.{name}: {} -> {} (the original is in the backup)",
                gojson::go_quote(&old),
                gojson::go_quote(&cmd)
            ));
            continue;
        }
        if name == "start"
            && let Some(cmd) = static_serve_to_krate(&old)
        {
            set(scripts, &name, string(&cmd));
            rewrites.push(format!("scripts.{name}: {} -> {} (it served Next's static export directory; the original is in the backup)", gojson::go_quote(&old), gojson::go_quote(&cmd)));
            rep.note(format!("package.json scripts.{name} served the static export (out/); it now runs `{cmd}`, which serves Krate's dist/"));
            continue;
        }
        if !NEXT_BIN.is_match(&old) {
            if old.contains(".next/") {
                rep.note(format!("package.json scripts.{name} refers to .next/, which Krate does not write; check it"));
            }
            continue;
        }
        let mut out = String::new();
        let (mut changed, mut stays) = (false, false);
        let mut last = 0;
        let mut seps: Vec<(usize, usize)> = SCRIPT_SEPARATOR
            .find_iter(&old)
            .map(|m| (m.start(), m.end()))
            .collect();
        seps.push((old.len(), old.len()));
        for (s0, s1) in seps {
            let seg = &old[last..s0];
            let lead = &seg[..seg.len() - seg.trim_start_matches([' ', '\t']).len()];
            let trail = &seg[seg.trim_end_matches([' ', '\t']).len()..];
            let trimmed = seg.trim();
            out.push_str(lead);
            out.push_str(&rewrite_next_command(
                trimmed,
                &name,
                node,
                rep,
                &mut changed,
                &mut stays,
            ));
            if !trimmed.is_empty() {
                out.push_str(trail);
            }
            out.push_str(&old[s0..s1]);
            last = s1;
        }
        if !changed {
            next_stays = next_stays || stays;
            continue;
        }
        set(scripts, &name, string(&out));
        rewrites.push(format!(
            "scripts.{name}: {} -> {} (the original is in the backup)",
            gojson::go_quote(&old),
            gojson::go_quote(&out)
        ));
        next_stays = next_stays || stays;
    }
    next_stays
}

fn rewrite_next_command(
    cmd: &str,
    name: &str,
    node: &NodeDeploy,
    rep: &mut Report,
    changed: &mut bool,
    stays: &mut bool,
) -> String {
    let prefix = SCRIPT_ENV_PREFIX.find(cmd).map_or("", |m| m.as_str());
    let rest = &cmd[prefix.len()..];
    let Some(m) = NEXT_INVOCATION.captures(rest) else {
        if NEXT_BIN.is_match(cmd) {
            *stays = true;
        }
        return cmd.to_string();
    };
    let mut sub = m.get(2).map_or("", |g| g.as_str()).to_string();
    let mut args = m.get(3).map_or("", |g| g.as_str()).trim().to_string();
    if sub.is_empty() || sub.starts_with('-') {
        args = format!("{sub} {args}").trim().to_string();
        sub = "dev".into();
    }
    args = NEXT_BUNDLER_FLAG
        .replace_all(&args, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    args = NEXT_PORT_FLAG.replace_all(&args, "${1}--port").into_owned();
    args = NEXT_HOST_FLAG.replace_all(&args, "${1}--host").into_owned();
    match sub.as_str() {
        "typegen" => {
            *changed = true;
            format!("{prefix}krate types")
        }
        "dev" | "build" | "start" => {
            let mut out = node.script(&sub);
            if !args.is_empty() && out.starts_with("krate ") {
                out = format!("{out} {args}");
            }
            *changed = true;
            format!("{prefix}{out}")
        }
        _ => {
            *stays = true;
            rep.note(format!("package.json scripts.{name} still runs `next {sub}`, which Krate has no equivalent for; next stays installed for it"));
            cmd.to_string()
        }
    }
}

/// Maps a script that only serves Next's static export directory to
/// `krate serve`.
pub(crate) fn static_serve_to_krate(script: &str) -> Option<String> {
    let m = STATIC_SERVE_CMD.captures(script.trim())?;
    let args: Vec<&str> = m
        .get(1)
        .map_or("", |g| g.as_str())
        .split_whitespace()
        .collect();
    let (mut dir, mut port) = (String::new(), String::new());
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        match a {
            "-s" | "--single" => {}
            "-l" | "-p" | "--listen" | "--port" => {
                if i + 1 >= args.len()
                    || !args[i + 1]
                        .trim_matches(|c: char| c.is_ascii_digit())
                        .is_empty()
                {
                    return None;
                }
                port = args[i + 1].to_string();
                i += 1;
            }
            _ => {
                if !dir.is_empty() || a.starts_with('-') {
                    return None;
                }
                let d = a.strip_prefix("./").unwrap_or(a);
                dir = d.strip_suffix('/').unwrap_or(d).to_string();
            }
        }
        i += 1;
    }
    if dir != "out" {
        return None;
    }
    Some(if port.is_empty() {
        "krate serve".into()
    } else {
        format!("krate serve --port {port}")
    })
}

/// The install command of the project's package manager and the directory
/// (relative to root) to run it in.
pub(crate) fn install_command(root: &str) -> (String, String) {
    let mut d = root.to_string();
    loop {
        let skip = d != root && !workspace_includes(&d, root);
        if !skip {
            let has = |n: &str| file_exists(join(&d, n));
            let mgr = if has("pnpm-workspace.yaml") || has("pnpm-lock.yaml") {
                "pnpm install"
            } else if has("yarn.lock") {
                "yarn install"
            } else if has("bun.lock") || has("bun.lockb") {
                "bun install"
            } else if has("package-lock.json") || d != root {
                "npm install"
            } else {
                ""
            };
            if !mgr.is_empty() {
                let rel = fp::rel(root, &d).unwrap_or_else(|_| ".".into());
                return (mgr.into(), rel);
            }
        }
        let parent = fp::dir(&d);
        if parent == d {
            break;
        }
        d = parent;
    }
    ("npm install".into(), ".".into())
}

/// Whether dir declares a workspace whose package globs match member.
pub(crate) fn workspace_includes(dir: &str, member: &str) -> bool {
    let Ok(rel) = fp::rel(dir, member) else {
        return false;
    };
    if rel == "." || rel.starts_with("..") {
        return false;
    }
    let mut globs: Vec<String> = Vec::new();
    if let Ok(data) = std::fs::read_to_string(join(dir, "pnpm-workspace.yaml")) {
        let mut in_packages = false;
        for line in data.split('\n') {
            let trim = line.trim();
            if trim.starts_with("packages:") {
                in_packages = true;
            } else if in_packages && trim.starts_with("- ") {
                globs.push(trim[2..].trim().trim_matches(['"', '\'']).to_string());
            } else if in_packages
                && !trim.is_empty()
                && !trim.starts_with('#')
                && !line.starts_with(' ')
                && !line.starts_with('\t')
            {
                in_packages = false;
            }
        }
    }
    if let Ok(data) = std::fs::read(join(dir, "package.json"))
        && let Ok(pkg) = krate_config::json::parse(&data)
    {
        match pkg.get("workspaces") {
            Some(Json::Array(list)) if list.iter().all(|v| v.as_str().is_some()) => {
                globs.extend(list.iter().filter_map(|v| v.as_str()).map(str::to_string));
            }
            Some(obj @ Json::Object(_)) => {
                if let Some(Json::Array(list)) = obj.get("packages") {
                    globs.extend(list.iter().filter_map(|v| v.as_str()).map(str::to_string));
                }
            }
            _ => {}
        }
    }
    let mut included = false;
    for g in &globs {
        let neg = g.starts_with('!');
        if workspace_glob_match(g.trim_start_matches('!'), &rel) {
            included = !neg;
        }
    }
    included
}

fn workspace_glob_match(glob: &str, rel: &str) -> bool {
    let glob = glob.strip_prefix("./").unwrap_or(glob);
    let glob = glob.strip_suffix('/').unwrap_or(glob);
    if let Some(prefix) = glob.strip_suffix("/**") {
        return rel == prefix || rel.starts_with(&format!("{prefix}/"));
    }
    path_match(glob, rel)
}

/// Go's path.Match (`*`, `?`, `[...]` classes; `*` stops at `/`).
pub(crate) fn path_match(pattern: &str, name: &str) -> bool {
    fn m(p: &[char], n: &[char]) -> bool {
        if p.is_empty() {
            return n.is_empty();
        }
        match p[0] {
            '*' => {
                for i in 0..=n.len() {
                    if i > 0 && n[i - 1] == '/' {
                        break;
                    }
                    if m(&p[1..], &n[i..]) {
                        return true;
                    }
                }
                false
            }
            '?' => !n.is_empty() && n[0] != '/' && m(&p[1..], &n[1..]),
            '[' => {
                if n.is_empty() || n[0] == '/' {
                    return false;
                }
                let Some(end) = p.iter().skip(1).position(|c| *c == ']').map(|i| i + 1) else {
                    return false;
                };
                let class = &p[1..end];
                let (neg, class) = match class.first() {
                    Some('^') => (true, &class[1..]),
                    _ => (false, class),
                };
                let c = n[0];
                let mut hit = false;
                let mut i = 0;
                while i < class.len() {
                    if i + 2 < class.len() && class[i + 1] == '-' {
                        if class[i] <= c && c <= class[i + 2] {
                            hit = true;
                        }
                        i += 3;
                    } else {
                        if class[i] == c {
                            hit = true;
                        }
                        i += 1;
                    }
                }
                hit != neg && m(&p[end + 1..], &n[1..])
            }
            '\\' if p.len() > 1 => !n.is_empty() && n[0] == p[1] && m(&p[2..], &n[1..]),
            c => !n.is_empty() && n[0] == c && m(&p[1..], &n[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    m(&p, &n)
}

/// Whether package.json lists name in dependencies or devDependencies.
pub(crate) fn has_dependency(pkg: &Json, name: &str) -> bool {
    ["dependencies", "devDependencies"].iter().any(|k| {
        matches!(pkg.get(k), Some(Json::Object(_)))
            && pkg.get(k).and_then(|m| m.get(name)).is_some()
    })
}

pub(crate) const PREACT_RANGE: &str = "^10.20.0";

/// Plans the Krate scripts and base dependencies.
pub(crate) fn package_plan(
    root: &str,
    specs: &KrateSpecs,
    node: &NodeDeploy,
    rep: &mut Report,
) -> Option<PlannedFile> {
    let data = std::fs::read(join(root, "package.json")).ok()?;
    let mut pkg = decode_any(&data)?;
    if !matches!(pkg, Json::Object(_)) {
        return None;
    }
    let mut rewrites = Vec::new();
    let mut scripts = match pkg.get("scripts") {
        Some(s @ Json::Object(_)) => s.clone(),
        _ => gojson::empty_object(),
    };
    rewrite_next_scripts(&mut scripts, node, rep, &mut rewrites);
    for name in ["dev", "build", "start"] {
        if get(&scripts, name).and_then(|v| v.as_str()).is_none() {
            let cmd = node.script(name);
            set(&mut scripts, name, string(&cmd));
            rewrites.push(format!("scripts.{name}: added {}", gojson::go_quote(&cmd)));
        }
    }
    if get(&scripts, "serve").is_none() {
        set(&mut scripts, "serve", string("krate serve"));
        rewrites.push("scripts.serve: added \"krate serve\"".into());
    }
    for cli in ["contentlayer2", "contentlayer"] {
        if pkg
            .get("scripts")
            .and_then(|s| s.get("build"))
            .and_then(|b| b.as_str())
            .is_some_and(|s| s.contains("next build"))
            && has_dependency(&pkg, cli)
            && has_dependency(&pkg, &format!("next-{cli}"))
            && let Some(build) = get(&scripts, "build").and_then(|v| v.as_str())
            && build.contains("krate build")
            && !build.contains("contentlayer")
        {
            let command = format!("{cli} build && {build}");
            set(&mut scripts, "build", string(&command));
            rewrites.push(format!(
                "scripts.build: generate content with {cli} before Krate"
            ));
            break;
        }
    }
    set(&mut pkg, "scripts", scripts);
    let mut deps = match pkg.get("dependencies") {
        Some(d @ Json::Object(_)) => d.clone(),
        _ => gojson::empty_object(),
    };
    let mut added = Vec::new();
    let mut wanted = vec!["@krate/core", "@krate/runtime", "@krate/components"];
    if has_dependency(&pkg, "next-auth") {
        wanted.push("@krate/auth");
    }
    for dep in wanted {
        if !has_dependency(&pkg, dep) {
            let spec = specs.spec(dep);
            set(&mut deps, dep, string(&spec));
            added.push(format!("{dep}@{spec}"));
        }
    }
    if !has_dependency(&pkg, "preact") {
        set(&mut deps, "preact", string(PREACT_RANGE));
        added.push(format!(
            "preact@{PREACT_RANGE} (runs islands and \"use client\" components)"
        ));
    }
    if !added.is_empty() {
        rewrites.push(format!("dependencies added: {}", added.join(", ")));
    }
    set(&mut pkg, "dependencies", deps);
    let out = marshal_package_json(&data, &pkg);
    let mut f =
        PlannedFile::new(FileKind::Package, "package.json", "package.json").with_content(out);
    f.rewrites = rewrites;
    Some(f)
}

/// Use the same generated imports for verification and package planning.
pub(super) fn planned_krate_imports(rep: &Report) -> BTreeSet<String> {
    let mut needed = BTreeSet::new();
    for pf in &rep.files {
        if pf.kind.is(&[FileKind::Package, FileKind::Public]) || pf.content.is_empty() {
            continue;
        }
        for m in KRATE_IMPORT_PACKAGE.captures_iter(&pf.text()) {
            needed.insert(m[1].to_string());
        }
    }
    needed
}

/// Completes the planned package.json once every other pass has run.
pub(crate) fn finish_package(rep: &mut Report, root: &str, clean_plugins: bool) {
    let Some(idx) = rep.files.iter().rposition(|f| f.kind == FileKind::Package) else {
        return;
    };
    let Some(mut pkg) = decode_any(&rep.files[idx].content) else {
        return;
    };
    let mut deps = match pkg.get("dependencies") {
        Some(d @ Json::Object(_)) => d.clone(),
        _ => gojson::empty_object(),
    };
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    let needed = planned_krate_imports(rep);
    let specs = rep.specs.clone();
    for n in &needed {
        if krate_release_for(n).is_none() || has_dependency(&pkg, n) {
            continue;
        }
        let spec = spec_or_latest(specs.as_ref(), n);
        set(&mut deps, n, string(&spec));
        added.push(format!("{n}@{spec}"));
    }
    let importers = remaining_next_importers(root, rep);
    let next_stays = pkg.get("scripts").and_then(gojson::obj).is_some_and(|s| {
        s.iter()
            .any(|(_, v)| v.as_str().is_some_and(|c| NEXT_BIN.is_match(c)))
    });
    // Go deletes from the decoded maps; the dependencies map written back is
    // the copy taken above, so a removal from it must happen on deps too.
    for name in NEXT_PACKAGES {
        if !clean_plugins && !matches!(name, "next" | "next-auth" | "@next/env") {
            continue;
        }
        let present = ["dependencies", "devDependencies"]
            .iter()
            .any(|k| matches!(pkg.get(k), Some(m @ Json::Object(_)) if m.get(name).is_some()));
        if !present {
            continue;
        }
        let script_reference = pkg
            .get("scripts")
            .and_then(gojson::obj)
            .is_some_and(|scripts| {
                scripts
                    .iter()
                    .any(|(_, v)| v.as_str().is_some_and(|cmd| cmd.contains(name)))
            });
        if name != "next" && script_reference {
            rep.note(format!(
                "kept {name} in package.json because a script references it"
            ));
            continue;
        }
        if let Some(files) = importers.get(name).filter(|f| !f.is_empty()) {
            rep.note(format!(
                "kept {name} in package.json: {}",
                importer_list(files)
            ));
        } else if name == "next" && next_stays {
        } else {
            for key in ["dependencies", "devDependencies"] {
                if let Some(m @ Json::Object(_)) = get_mut(&mut pkg, key) {
                    gojson::remove(m, name);
                }
            }
            gojson::remove(&mut deps, name);
            removed.push(name.to_string());
        }
    }
    set(&mut pkg, "dependencies", deps.clone());
    if matches!(pkg.get("devDependencies"), Some(Json::Object(m)) if m.is_empty()) {
        gojson::remove(&mut pkg, "devDependencies");
    }
    let f = &mut rep.files[idx];
    if !added.is_empty() {
        f.rewrites
            .push(format!("dependencies added: {}", added.join(", ")));
    }
    if !removed.is_empty() {
        f.rewrites.push(format!(
            "dependencies removed (nothing imports them any more): {}",
            removed.join(", ")
        ));
    }
    let kept: Vec<&str> = ["react", "react-dom"]
        .into_iter()
        .filter(|d| deps.get(d).is_some())
        .collect();
    if !kept.is_empty() {
        f.rewrites.push(format!(
            "dependencies kept: {} (the Preact islands alias them)",
            kept.join(", ")
        ));
    }
    let content = marshal_package_json(&f.content, &pkg);
    f.content = content.into_bytes();
    if let Some(note) = specs
        .as_ref()
        .map(KrateSpecs::info)
        .filter(|n| !n.is_empty())
    {
        rep.note(note);
    }
    let (mgr, dir) = install_command(root);
    let mut hint = format!("run `{mgr}`");
    if dir != "." {
        hint.push_str(&format!(" in {dir} (the workspace root)"));
    }
    rep.manual.push(ManualItem {
        source: "package.json".into(),
        reason: "dependencies changed in package.json and are not installed yet".into(),
        hint,
        severity: Severity::Advisory,
    });
}

fn importer_list(files: &[String]) -> String {
    let (shown, more) = if files.len() > 4 {
        (&files[..4], format!(" (+{} more)", files.len() - 4))
    } else {
        (files, String::new())
    };
    format!("still imported by {}{more}", shown.join(", "))
}

/// Whether the plan rewrites package.json.
pub(crate) fn has_planned_package(rep: &Report) -> bool {
    rep.files.iter().any(|f| f.kind == FileKind::Package)
}

/// Lists Preact as a manual item when the app runs on React without it.
pub(crate) fn plan_preact_dependency(root: &str, rep: &mut Report) {
    let Ok(data) = std::fs::read(join(root, "package.json")) else {
        return;
    };
    let Some(pkg) = decode_any(&data) else {
        return;
    };
    if !has_dependency(&pkg, "react") || has_dependency(&pkg, "preact") {
        return;
    }
    let has = |n: &str| file_exists(join(root, n));
    let install = if has("pnpm-lock.yaml") {
        format!("pnpm add preact@{PREACT_RANGE}")
    } else if has("yarn.lock") {
        format!("yarn add preact@{PREACT_RANGE}")
    } else if has("bun.lock") || has("bun.lockb") {
        format!("bun add preact@{PREACT_RANGE}")
    } else {
        format!("npm install preact@{PREACT_RANGE}")
    };
    rep.manual(
        "package.json",
        "React component packages and \"use client\" components run as Preact islands, and the build fails with KR8009 when preact is not installed",
        format!("run `{install}` (the default package.json update adds it)"),
    );
}
