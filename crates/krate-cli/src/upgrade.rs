//! `krate upgrade [version|tag] [dir] [--global] [--dry-run]`: moves the
//! project's @krate/* packages together to one version.

use std::cmp::Ordering;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use crate::cli::{Cli, VERSION, fail, project_dir};
use crate::versions::{self, CORE, Published, Version};
use crate::{pkgmgr, proc, selfexe};

const SCOPE: &str = "@krate/";

/// One @krate/* dependency package.json declares.
#[derive(Debug, PartialEq, Eq)]
struct Dep {
    name: String,
    declared: String,
    dev: bool,
    installed: Option<String>,
}

impl Dep {
    /// Whether it names a directory of this repository, not a version.
    fn is_local(&self) -> bool {
        ["workspace:", "link:", "file:", "portal:"]
            .iter()
            .any(|p| self.declared.starts_with(p))
    }
}

fn krate_deps(root: &Path) -> Result<Vec<Dep>, String> {
    let manifest = pkgmgr::manifest(root)?;
    let installed: std::collections::BTreeMap<_, _> = pkgmgr::installed(root).into_iter().collect();
    let mut deps = Vec::new();
    for (key, dev) in [
        ("dependencies", false),
        ("optionalDependencies", false),
        ("devDependencies", true),
    ] {
        for (name, declared) in manifest
            .get(key)
            .and_then(|v| v.as_object())
            .into_iter()
            .flatten()
        {
            if name.starts_with(SCOPE) {
                deps.push(Dep {
                    name: name.clone(),
                    declared: declared.as_str().unwrap_or("").to_owned(),
                    dev,
                    installed: installed.get(name).cloned(),
                });
            }
        }
    }
    deps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(deps)
}

/// The version a project is on: its @krate/core's, installed or declared,
/// else the newest of its other packages.
fn project_version(root: &Path, deps: &[Dep]) -> Option<String> {
    let installed = pkgmgr::installed(root);
    let core = installed.into_iter().find(|(n, _)| n == CORE).map(|p| p.1);
    let declared = || {
        let range = &deps.iter().find(|d| d.name == CORE)?.declared;
        let version = range.trim_start_matches(['^', '~', '>', '=', ' ']);
        Version::parse(version).map(|_| version.to_owned())
    };
    let others = || {
        deps.iter()
            .filter_map(|d| d.installed.clone())
            .filter_map(|v| Some((Version::parse(&v)?, v)))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, v)| v)
    };
    core.or_else(declared).or_else(others)
}

fn is_newer(a: &str, b: &str) -> bool {
    versions::compare(a, b).is_some_and(Ordering::is_gt)
}

fn global_args(pm: &str, target: &str) -> Vec<String> {
    let spec = format!("{CORE}@{target}");
    match pm {
        "yarn" => vec!["global".into(), "add".into(), spec],
        "pnpm" | "bun" => vec!["add".into(), "-g".into(), spec],
        _ => vec!["install".into(), "-g".into(), spec],
    }
}

pub struct Upgrade<'a> {
    pub root: &'a Path,
    /// A version or a dist-tag. None for the newest version of the channel
    /// in use, which never moves anything back.
    pub target: Option<&'a str>,
    pub global: bool,
    pub dry_run: bool,
}

/// Resolves the version, prints the plan and, unless it is a dry run, has
/// the package manager carry it out.
pub fn execute(w: &mut dyn Write, o: &Upgrade) -> Result<(), String> {
    let pm = pkgmgr::detect(o.root);
    let mut say = |line: String| writeln!(w, "{line}").map_err(|e| e.to_string());
    let deps = if o.global {
        Vec::new()
    } else {
        krate_deps(o.root)?
    };
    if !o.global {
        let manifest = o.root.join("package.json");
        if deps.is_empty() {
            return Err(format!(
                "{} declares no {SCOPE}* packages; use `krate upgrade --global` to upgrade the installed CLI",
                manifest.display()
            ));
        }
        if deps.iter().all(Dep::is_local) {
            return say(format!(
                "  Nothing to upgrade: the @krate packages of {} are in this repository.",
                manifest.display()
            ));
        }
    }
    let registry = versions::registry();
    let timeout = Duration::from_secs(15);
    let hint = "(pass an exact version to skip the lookup)";
    let target = match o.target {
        Some(v) if Version::parse(v).is_some() => v.to_owned(),
        Some(tag) => {
            let v = versions::lookup(&registry, tag, timeout)
                .map_err(|e| format!("cannot look up {CORE}@{tag}: {e} {hint}"))?;
            say(format!("  {tag} resolves to v{v}"))?;
            v
        }
        None => {
            let current = if o.global {
                Some(VERSION.to_owned())
            } else {
                project_version(o.root, &deps)
            };
            let current = current.unwrap_or_default();
            let published = Published::fetch(&registry, &current, timeout)
                .map_err(|e| format!("cannot look up the newest {CORE}: {e} {hint}"))?;
            let (tag, found) = published
                .newest()
                .ok_or_else(|| format!("the registry has no {CORE}@latest {hint}"))?;
            say(format!("  {tag} resolves to v{found}"))?;
            if is_newer(&current, found) {
                say(format!(
                    "  v{current} is newer and stays; name a version or a tag to go back."
                ))?;
                if o.global {
                    return Ok(());
                }
                current
            } else {
                found.to_owned()
            }
        }
    };
    // Without a version named, a package ahead of the target stays there.
    let moves = |d: &Dep| {
        let ahead = d.installed.as_ref().is_some_and(|v| is_newer(v, &target));
        !d.is_local() && !(ahead && o.target.is_none())
    };
    let mut commands: Vec<Vec<String>> = Vec::new();
    if o.global {
        commands.push(global_args(pm, &target));
        say(format!(
            "  Upgrading the global krate CLI ({pm} {CORE}) to v{target}"
        ))?;
    } else {
        say(format!(
            "  Upgrading {} @krate package(s) in {} with {pm}",
            deps.iter().filter(|d| moves(d)).count(),
            o.root.display()
        ))?;
        let mut changed = false;
        for d in &deps {
            if d.is_local() {
                say(format!(
                    "    {:<34} {} (a package of this repository, left as it is)",
                    d.name, d.declared
                ))?;
                continue;
            }
            let note = match &d.installed {
                Some(v) if *v == target => " (already there)",
                Some(v) if !moves(d) => {
                    say(format!("    {:<34} {v} (newer, left as it is)", d.name))?;
                    continue;
                }
                now => {
                    changed = true;
                    match now {
                        Some(v) if is_newer(v, &target) => " (downgrade)",
                        _ => "",
                    }
                }
            };
            let from = d
                .installed
                .clone()
                .unwrap_or_else(|| format!("{} (not installed)", d.declared));
            say(format!("    {:<34} {from} -> {target}{note}", d.name))?;
        }
        if !changed {
            return say(format!("  Everything is already at v{target}."));
        }
        // Regular and dev dependencies each stay where they are declared.
        for dev in [false, true] {
            let specs: Vec<String> = deps
                .iter()
                .filter(|d| d.dev == dev && moves(d))
                .map(|d| format!("{}@{target}", d.name))
                .collect();
            if !specs.is_empty() {
                commands.push(pkgmgr::add_args(pm, o.root, &specs, dev));
            }
        }
    }
    for c in &commands {
        say(format!("  $ {pm} {}", c.join(" ")))?;
    }
    if o.dry_run {
        return say("  Dry run: nothing was changed.".into());
    }
    if let Err(e) = selfexe::step_aside() {
        say(format!(
            "  ! {pm} may not be able to replace this krate while it runs ({e}). If it fails, run the command above yourself."
        ))?;
    }
    for c in &commands {
        let status = proc::run(o.root, pm, c, None)
            .map_err(|e| format!("{pm} {} failed: {e}", c.join(" ")))?;
        if !status.success() {
            return Err(match status.code() {
                Some(code) => format!("the package manager exited with status {code}"),
                None => "the package manager was stopped".into(),
            });
        }
    }
    if !o.global {
        say("  Installed:".into())?;
        for (name, version) in pkgmgr::installed(o.root) {
            say(format!("    {name:<34} {version}"))?;
        }
    }
    say(
        "  Done. Read https://krate.js.org/docs/guides/upgrading/ for changes between versions."
            .into(),
    )
}

pub fn run(cli: &Cli) -> ExitCode {
    let mut rest = cli.args[1..].iter().map(String::as_str).peekable();
    // `krate upgrade ./site` names a directory; anything else is a version.
    let first_dir = rest.next_if(|a| Path::new(a).is_dir() && Version::parse(a).is_none());
    let target = rest.next().unwrap_or("");
    let dir = rest.next().or(first_dir).unwrap_or(".");
    let plan = versions::parse_target(target).and_then(|t| Ok((t, project_dir(dir)?)));
    let (target, root) = match plan {
        Ok(p) => p,
        Err(e) => return fail("Error", e),
    };
    let upgrade = Upgrade {
        root: &root,
        target: target.as_deref(),
        global: cli.flags.global,
        dry_run: cli.flags.dry_run,
    };
    match execute(&mut std::io::stdout(), &upgrade) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail("Upgrade error", e),
    }
}
