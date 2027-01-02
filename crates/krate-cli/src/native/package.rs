//! `krate native package [dir]`, `sign` and `notarize`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native::app::{self, Build, Target};
use krate_native::package::sign::Keys;
use krate_native::package::update::Release;
use krate_native::package::{Package, Packaged, UNIVERSAL, target};

use super::build::is_universal;
use super::update::rollout;
use crate::cli::{
    C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, Project, fail, rel_path, report,
};

/// What to do with the app of a target.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Package,
    Sign,
    Notarize,
}

type Work = fn(&Package, &Path, &NativeConfig) -> Result<Packaged, Vec<Diagnostic>>;

pub fn run(cli: &Cli, task: Task) -> ExitCode {
    let project = match cli.load() {
        Ok(project) => project,
        Err(code) => return code,
    };
    all(cli, &project, task)
}

/// The certificates of the flags and the environment.
pub fn keys(cli: &Cli) -> Keys {
    let f = &cli.flags.native;
    Keys {
        identity: f.identity.clone(),
        installer_identity: f.installer_identity.clone(),
        entitlements: f.entitlements.clone(),
        pfx: f.pfx.clone(),
        thumbprint: f.thumbprint.clone(),
        timestamp_url: f.timestamp_url.clone(),
        gpg_key: f.gpg_key.clone(),
        keychain_profile: f.keychain_profile.clone(),
        vars: Keys::environment(),
    }
}

/// The text of `--notes`, or of the file that an `@` names.
fn notes(text: &str) -> Result<String, String> {
    match text.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)
            .map(|t| t.trim().to_owned())
            .map_err(|e| format!("--notes: {path}: {e}")),
        None => Ok(text.into()),
    }
}

fn release(cli: &Cli) -> Result<Release, String> {
    let f = &cli.flags.native;
    if !f.channel.is_empty() && !krate_native::package::update::is_channel(&f.channel) {
        let given = &f.channel;
        return Err(format!(
            "--channel {given:?}: use lowercase letters, digits, . _ -"
        ));
    }
    let here = std::env::current_dir().unwrap_or_default();
    Ok(Release {
        from: f.delta_from.iter().map(|p| here.join(p)).collect(),
        patches: f.delta_count,
        channel: f.channel.clone(),
        notes: notes(&f.notes)?,
        rollout: rollout(f)?,
        critical: f.critical,
        min_version: f.min_version.clone(),
    })
}

/// The targets of the flags, and which of them are for the Mac App Store.
fn targets(
    cli: &Cli,
    project: &Project,
    task: Task,
) -> Result<Vec<(String, String, bool)>, Vec<Diagnostic>> {
    let flags = &cli.flags.native;
    let mut targets = Vec::new();
    for text in &flags.targets {
        targets.push(target(text).ok_or_else(|| vec![app::unknown_target(text)])?);
    }
    if targets.is_empty() {
        let here = Target::default();
        let os = match task {
            Task::Notarize => "darwin".into(),
            _ => here.os,
        };
        targets.push((os, here.arch, false));
    }
    for (os, arch, _) in &mut targets {
        if (os == "darwin" && is_universal(cli, project)) || (os == "windows" && flags.universal) {
            *arch = UNIVERSAL.into();
        }
    }
    unique_targets(&mut targets);
    Ok(targets)
}

fn unique_targets(targets: &mut Vec<(String, String, bool)>) {
    let mut seen = std::collections::HashSet::new();
    targets.retain(|target| seen.insert(target.clone()));
}

fn all(cli: &Cli, project: &Project, task: Task) -> ExitCode {
    let flags = &cli.flags.native;
    let root = project.builder().root;
    let targets = match targets(cli, project, task) {
        Ok(targets) => targets,
        Err(errors) => {
            report(Path::new("."), &errors);
            return ExitCode::FAILURE;
        }
    };
    let release = match release(cli) {
        Ok(release) => release,
        Err(why) => return fail("Error", why),
    };
    let native = app::effective(&project.config);
    let out: PathBuf = Build::new(&root, &flags.out).out;
    let (doing, work): (_, Work) = match task {
        Task::Package => ("Packaging for", Package::run),
        Task::Sign => ("Signing for", Package::sign),
        Task::Notarize => ("Notarizing for", Package::notarize),
    };
    for (os, arch, store) in targets {
        let shown = if store { "the Mac App Store, " } else { "" };
        krate_diag::outln!("{C_BOLD}{C_CYAN}  {doing} {shown}{os}/{arch}{C_RESET}");
        let mut formats = flags.formats.clone();
        if store && formats.is_empty() {
            formats.push("mas".into());
        }
        let package = Package {
            out: out.clone(),
            os,
            arch,
            formats,
            base_url: flags.update_base_url.clone(),
            tools: None,
            sign: flags.sign || task == Task::Sign,
            notarize: flags.notarize,
            keys: keys(cli),
            release: release.clone(),
        };
        let done = match work(&package, &root, &native) {
            Ok(done) => done,
            Err(errors) => {
                report(&root, &errors);
                krate_diag::errln!("{C_RED}Package error:{C_RESET} packaging failed");
                return ExitCode::FAILURE;
            }
        };
        for a in &done.artifacts {
            let size = std::fs::metadata(&a.path).ok().filter(|m| m.is_file());
            let size = size.map(|m| format!("  {:.1} MB", m.len() as f64 / 1e6));
            let detail = if a.detail.is_empty() {
                String::new()
            } else {
                format!("  ({})", a.detail)
            };
            krate_diag::outln!(
                "    {C_GREEN}+{C_RESET} {:<17} {}{}{detail}",
                a.format,
                rel_path(&root, &a.path),
                size.unwrap_or_default()
            );
        }
        for note in &done.notes {
            krate_diag::outln!("  {C_YELLOW}! {note}{C_RESET}");
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_targets_keep_order_and_store_variants() {
        let mut targets = ["darwin/arm64", "linux/amd64", "macos/arm64", "mas/arm64"]
            .map(|s| target(s).unwrap())
            .to_vec();
        let expected = [targets[0].clone(), targets[1].clone(), targets[3].clone()];
        unique_targets(&mut targets);
        assert_eq!(targets, expected);
    }
}
