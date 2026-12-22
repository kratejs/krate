//! `krate upgrade [version|tag] [dir] [--global] [--dry-run]`: moves the
//! project's @krate/* packages together to one version.

use std::cmp::Ordering;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use crate::cli::{Cli, fail, project_dir};
use crate::versions::{self, CORE, Version};
use crate::{pkgmgr, proc};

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
    /// A version or a dist-tag.
    pub target: &'a str,
    pub global: bool,
    pub dry_run: bool,
}

/// Resolves the version, prints the plan and, unless it is a dry run, has
/// the package manager carry it out.
pub fn execute(w: &mut dyn Write, o: &Upgrade) -> Result<(), String> {
    let pm = pkgmgr::detect(o.root);
    let mut say = |line: String| writeln!(w, "{line}").map_err(|e| e.to_string());
    let target = if Version::parse(o.target).is_some() {
        o.target.to_owned()
    } else {
        let v = versions::lookup(&versions::registry(), o.target, Duration::from_secs(15))
            .map_err(|e| {
                format!(
                    "cannot look up {CORE}@{}: {e} (pass an exact version to skip the lookup)",
                    o.target
                )
            })?;
        say(format!("  {} resolves to v{v}", o.target))?;
        v
    };
    let mut commands: Vec<Vec<String>> = Vec::new();
    if o.global {
        commands.push(global_args(pm, &target));
        say(format!(
            "  Upgrading the global krate CLI ({pm} {CORE}) to v{target}"
        ))?;
    } else {
        let deps = krate_deps(o.root)?;
        if deps.is_empty() {
            return Err(format!(
                "{} declares no {SCOPE}* packages; use `krate upgrade --global` to upgrade the installed CLI",
                o.root.join("package.json").display()
            ));
        }
        let count = deps.iter().filter(|d| !d.is_local()).count();
        if count == 0 {
            return say(format!(
                "  Nothing to upgrade: the @krate packages of {} are in this repository.",
                o.root.join("package.json").display()
            ));
        }
        say(format!(
            "  Upgrading {count} @krate package(s) in {} with {pm}",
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
                now => {
                    changed = true;
                    let older = now
                        .as_ref()
                        .and_then(|v| versions::compare(&target, v))
                        .is_some_and(Ordering::is_lt);
                    if older { " (downgrade)" } else { "" }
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
                .filter(|d| d.dev == dev && !d.is_local())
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
        target: &target,
        global: cli.flags.global,
        dry_run: cli.flags.dry_run,
    };
    match execute(&mut std::io::stdout(), &upgrade) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail("Upgrade error", e),
    }
}
