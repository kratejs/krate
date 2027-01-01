//! `krate native keygen`, `rollout` and `patch`.

use std::path::Path;
use std::process::ExitCode;

use krate_config::cli::NativeFlags;
use krate_native::package::update::{self, Edit, Kind, PatchOf, Rollout};

use super::package::keys;
use crate::cli::{C_BOLD, C_GREEN, C_RESET, Cli, fail, report};

/// What the flags say of who gets a release.
pub fn rollout(f: &NativeFlags) -> Result<Option<Rollout>, String> {
    if f.critical && f.uncritical {
        return Err("choose either --critical or --uncritical".into());
    }
    if f.halt {
        if !f.rollout.is_empty() || !f.rollout_start.is_empty() || !f.rollout_ramp.is_empty() {
            return Err("--halt cannot be combined with rollout settings".into());
        }
        return Ok(Some(Rollout::default()));
    }
    if f.rollout.is_empty() {
        if f.rollout_start.is_empty() && f.rollout_ramp.is_empty() {
            return Ok(None);
        }
        return Err("--rollout-start and --rollout-ramp-hours need --rollout <percent>".into());
    }
    let number = f
        .rollout
        .strip_suffix('%')
        .unwrap_or(&f.rollout)
        .parse::<f64>()
        .ok();
    let percentage = number
        .filter(|n| (0.0..=100.0).contains(n))
        .ok_or_else(|| {
            format!(
                "--rollout needs a percentage from 0 to 100, got {:?}",
                f.rollout
            )
        })?;
    let ramp_hours = match &*f.rollout_ramp {
        "" => 0.0,
        text => {
            let hours = text.parse::<f64>().ok();
            let hours = hours.filter(|h| h.is_finite() && *h >= 0.0);
            hours.ok_or_else(|| {
                format!("--rollout-ramp-hours needs a number of hours, got {text:?}")
            })?
        }
    };
    Ok(Some(Rollout {
        percentage,
        start: f.rollout_start.clone(),
        ramp_hours,
        ..Rollout::default()
    }))
}

fn failed(errors: &[krate_diag::Diagnostic]) -> ExitCode {
    report(Path::new("."), errors);
    ExitCode::FAILURE
}

pub fn keygen(cli: &Cli) -> ExitCode {
    let out = match &*cli.flags.native.key_out {
        "" => "krate-updater.key",
        out => out,
    };
    let public = match update::keygen(Path::new(out), cli.flags.force) {
        Ok(public) => public,
        Err(errors) => return failed(&errors),
    };
    krate_diag::outln!(
        "{C_BOLD}{C_GREEN}  Wrote the updater private key to {out}{C_RESET}
  Keep it secret and out of git; give it to CI as {}.

  Public key (put it in the config):

    {public}

  native: {{ updater: {{ url: \"https://example.com/updates/latest-{{target}}.json\", publicKey: {public:?} }} }}",
        update::KEY
    );
    ExitCode::SUCCESS
}

/// Changes who gets a release that is out.
pub fn change(cli: &Cli) -> ExitCode {
    let f = &cli.flags.native;
    if f.feeds.is_empty() {
        return fail(
            "Error",
            "krate native rollout needs --feed <latest-*.json> (comma separated or repeated)",
        );
    }
    let rollout = match rollout(f) {
        Ok(rollout) => rollout,
        Err(why) => return fail("Error", why),
    };
    let edit = Edit {
        rollout,
        critical: (f.critical || f.uncritical).then_some(f.critical),
        min_version: match &*f.min_version {
            "" => None,
            "none" => Some(String::new()),
            version => Some(version.into()),
        },
    };
    if edit.rollout.is_none() && edit.critical.is_none() && edit.min_version.is_none() {
        return fail(
            "Error",
            "nothing to change: pass --rollout <percent>, --halt, --critical, --uncritical or --min-version <version|none>",
        );
    }
    for feed in &f.feeds {
        if let Err(errors) = update::edit(Path::new(feed), &edit) {
            return failed(&errors);
        }
        krate_diag::outln!("  {C_GREEN}+{C_RESET} updated {feed}");
    }
    krate_diag::outln!("  Upload the changed feed files; no signature changes.");
    ExitCode::SUCCESS
}

/// Makes one patch by hand, for files that the packager makes no feed for.
pub fn patch(cli: &Cli) -> ExitCode {
    let given = &cli.flags.native.patch;
    let of = |name: &str| given.get(name).map_or("", String::as_str);
    let mut needed = vec![
        "old", "new", "kind", "from", "to", "app-id", "target", "out",
    ];
    if of("kind") == "tree" {
        needed.push("exe");
    }
    needed.retain(|n| of(n).is_empty());
    if !needed.is_empty() {
        let names: Vec<String> = needed.iter().map(|n| format!("--patch-{n}")).collect();
        let names = names.join(" ");
        return fail("Error", format!("krate native patch needs: {names}"));
    }
    let kind = match of("kind") {
        "tree" => Kind::Tree(of("exe")),
        "bundle" => Kind::Bundle,
        "file" => Kind::File,
        other => {
            let why = format!("--patch-kind must be tree, bundle or file, got {other:?}");
            return fail("Error", why);
        }
    };
    let what = PatchOf {
        app_id: of("app-id"),
        target: of("target"),
        from: of("from"),
        to: of("to"),
    };
    let (old, new, out) = (of("old"), of("new"), of("out"));
    let made = update::need_key(&keys(cli)).and_then(|key| {
        let (old, new, out) = (Path::new(old), Path::new(new), Path::new(out));
        update::write_patch(old, new, kind, &what, &key, out, of("url"))
    });
    let made = match made {
        Ok(made) => made,
        Err(errors) => return failed(&errors),
    };
    let json = serde_json::to_string_pretty(&made).unwrap_or_default();
    krate_diag::outln!(
        "  {C_GREEN}+{C_RESET} wrote {out} ({} bytes)\n\n  Add this to \"patches\" in the feed:\n\n    {}",
        made.size,
        json.replace('\n', "\n    ")
    );
    ExitCode::SUCCESS
}
