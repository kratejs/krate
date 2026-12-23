//! `krate native <command>`: desktop apps from a project.

mod build;
mod dev;
mod init;
mod package;
mod release;
mod test;
mod update;

use std::process::ExitCode;

use krate_native::capability::Needs;
use krate_native::{HostModule, Project, lean, placement, target};

use self::package::Task;
use crate::cli::{C_BOLD, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, report};

const USAGE: &str = "Usage: krate native <command> [dir] [flags]

Build desktop apps from a Krate project (experimental).

Commands:
  check      Check host code placement, permissions and native target restrictions
  init       Create a native app in a directory (--go adds Go host code)
  dev        Run the app with hot reload (--browser serves it on a loopback port)
  build      Build the app directory (dist-native/app) that the shell runs, and with the shell
             of this machine a runnable dist-native/<os>-<arch>/<name> with app/ next to it;
             with --release one executable for each target, with the app inside
  package    Make installers and archives of what build made (dist-native/packages)
  sign       Sign what was packaged, and make its archives and installers again
  notarize   Have Apple check the signed macOS app and staple the answer to it
  keygen     Create the pair of keys that signs update files
  rollout    Change who gets a release, in feeds that are written (--halt stops it)
  patch      Write one signed patch between two update files
  test       Build the app and run its *.native.test.ts files against the real shell

Build flags:
  --release        One executable: dist-native/<os>-<arch>/<name>, and dist-native/report.json
  --layout executable   The same as --release
  --out <dir>      Output directory (default dist-native); the app is <dir>/app
  --target <o/a>   Platform to build for, for example linux/arm64; with --release several, with commas
  --shell <path>   Shell binary (default: $KRATE_SHELL, or the krate-shell next to the krate executable)

  --package        Package every target after building it
  --arch universal For macOS: build for both processors

Package flags:
  --target <o/a>   Platform to package for, also darwin/universal, windows/universal (a bundle for the Microsoft
                   Store) and mas (the Mac App Store); default this machine, several with commas
  --arch universal One app or bundle of the builds for both processors
  --format <list>  macOS: app, zip, dmg, pkg, mas. Windows: zip, nsis, msix, msix-store. Linux: tar.gz, deb, rpm, appimage,
                   flatpak, snap
                   (default: the config; the zip and the tar.gz are always made)
  --out <dir>      Directory of the build (default dist-native)
  --update-base-url <url>   Where the packages will be hosted, for the Flathub manifest

Signing flags (package --sign, sign, notarize); passwords come from the environment only:
  --sign, --notarize        Sign, and have Apple check the app, before the archives are made
  --identity <name>         macOS: the identity of codesign ($KRATE_MACOS_IDENTITY; without one, ad hoc)
  --installer-identity <n>  macOS: the identity that signs a .pkg, for the Mac App Store too
  --entitlements <plist>    macOS: in place of those made for the app
  --keychain-profile <n>    macOS: what notarytool store-credentials saved ($KRATE_NOTARY_PROFILE)
  --pfx <file>              Windows: the certificate ($KRATE_WINDOWS_PFX, $KRATE_WINDOWS_PFX_PASSWORD)
  --thumbprint <sha1>       Windows: a certificate of the store of Windows ($KRATE_WINDOWS_CERT_SHA1)
  --timestamp-url <url>     A timestamp server, or none
  --gpg-key <id>            Linux: the key for signatures beside the packages ($KRATE_GPG_KEY)

Update flags (package, sign, notarize; they need $KRATE_UPDATER_PRIVATE_KEY or $KRATE_UPDATER_PRIVATE_KEY_FILE):
  --delta-from <dirs>       Make patches from the earlier releases found there (--delta-count <n>, default 3)
  --channel <name>          Write latest-<name>-<target>.json
  --notes <text|@file>      Release notes in the feed
  --rollout <percent>       Offer it to a part (--rollout-start <RFC 3339>, --rollout-ramp-hours <h>)
  --critical, --min-version <v>   Offer it to everybody, or to those with an older version

Keygen, rollout and patch flags:
  --key-out <file>          keygen: where the private key goes (default krate-updater.key; --force replaces one)
  --feed <files>            rollout: the feeds to change, with --rollout, --halt, --critical, --uncritical, --min-version
  --patch-old, --patch-new, --patch-kind tree|bundle|file, --patch-exe, --patch-from, --patch-to, --patch-app-id,
  --patch-target, --patch-out, --patch-url   patch: the two files, and what the patch is signed for

Dev flags:
  --browser        No window: print a tokenized http://127.0.0.1 URL instead
  --port <n>       Port of --browser (default: any free port)
  --debug-host     Start the node, bun and deno host children with --inspect (ports from 9229)
  --debug-go       Run the Go host under Delve (dlv), listening for a debugger
  --debug-addr <a> Where Delve listens (default 127.0.0.1:2345, or a free port when that is taken)
  --debug-config vscode   Write how VS Code attaches to .vscode/launch.json
  --eager, --warm  Build every page at the start, or while idle (default: when a window opens it)

Test flags (krate native test [dir] [patterns...]):
  patterns         Test files, directories, globs (tests/**/*.native.test.ts) or parts of paths (default: every *.native.test.ts)
  --grep <re>      Run only the tests whose name matches
  --workers <n>    Test files run at once (default 1: tests open real windows)
  --list           Print the test files and stop
";

/// The commands that only the Go version has so far.
const LATER: [&str; 3] = ["profile", "doctor", "plugin"];

/// Takes the arguments after `native`.
pub fn run(argv: Vec<String>) -> ExitCode {
    let cli = match Cli::parse(argv) {
        Ok(cli) => cli,
        Err(message) => {
            krate_diag::err!("{message}");
            return ExitCode::FAILURE;
        }
    };
    match cli.command() {
        "help" | "--help" | "-h" => {
            krate_diag::out!("{USAGE}");
            ExitCode::SUCCESS
        }
        "check" => check(&cli),
        "build" => match build::run(&cli) {
            ExitCode::SUCCESS if cli.flags.native.package => package::run(&cli, Task::Package),
            code => code,
        },
        "package" => package::run(&cli, Task::Package),
        "sign" => package::run(&cli, Task::Sign),
        "notarize" => package::run(&cli, Task::Notarize),
        "keygen" => update::keygen(&cli),
        "rollout" => update::change(&cli),
        "patch" => update::patch(&cli),
        "dev" => dev::run(&cli),
        "test" => test::run(&cli),
        "init" => init::run(&cli),
        "" => {
            krate_diag::err!("{USAGE}");
            ExitCode::FAILURE
        }
        name if LATER.contains(&name) => {
            krate_diag::errln!(
                "{C_RED}Error:{C_RESET} krate native {name} is not part of this version yet"
            );
            ExitCode::FAILURE
        }
        name => {
            krate_diag::errln!("{C_RED}Unknown native command:{C_RESET} {name}\n");
            krate_diag::err!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn warn(message: &str) {
    krate_diag::outln!("{C_YELLOW}  ! {message}{C_RESET}");
}

fn check(cli: &Cli) -> ExitCode {
    let loaded = match cli.load() {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let root = &loaded.root;
    let project = Project::read(root, &loaded.config);
    let placed = placement::analyze(&project);
    let mut errors = placed.errors.clone();
    errors.extend(target::check(&project));
    errors.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    let warnings = lean::check(&project, &placed);

    if loaded.config.native.is_none() {
        warn("No `native` block in the config; using defaults.");
    }
    placed.warnings.iter().for_each(|w| warn(w));
    report(root, &errors);
    report(root, &warnings);
    if !warnings.is_empty() {
        warn(&format!(
            "{} lean-page warning(s): memory hygiene for the webview (see docs native/memory)",
            warnings.len()
        ));
    }
    summary(&placed.modules);
    let allowed = loaded.config.native.as_ref().map(|n| &n.permissions[..]);
    let allowed = allowed.unwrap_or_default();
    let needs = Needs::of(&project, &placed);
    krate_diag::outln!("\ncapabilities");
    for line in needs.report(allowed).lines() {
        krate_diag::outln!("  {line}");
    }
    let refused = needs.refused(allowed);
    report(root, &refused);
    errors.extend(refused);
    if errors.is_empty() {
        krate_diag::outln!("\n{C_BOLD}{C_GREEN}  + Native check passed.{C_RESET}");
        ExitCode::SUCCESS
    } else {
        krate_diag::errln!(
            "\n{C_BOLD}{C_RED}  x Native check failed: {} error(s).{C_RESET}",
            errors.len()
        );
        ExitCode::FAILURE
    }
}

/// Lists the modules with host code and their functions.
fn summary(modules: &[HostModule]) {
    if modules.is_empty() {
        krate_diag::outln!("host modules: none");
        return;
    }
    krate_diag::outln!("host modules: {}", modules.len());
    for m in modules {
        let kind = m.whole.map_or("inline", placement::Source::as_str);
        let names: Vec<&str> = m.funcs.iter().map(|f| &*f.name).collect();
        let list = if names.is_empty() {
            String::new()
        } else {
            format!(": {}", names.join(", "))
        };
        krate_diag::outln!("  {} ({kind}){list}", m.rel);
    }
}
