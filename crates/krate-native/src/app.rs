//! The directory of an app, which the shell runs:
//!
//! ```text
//! app/app.json
//! app/icon.png
//! app/dist/            the UI
//! app/host/            TypeScript host code and workers
//! app/gohost/          the Go host
//! app/rusthost/        the Rust host
//! app/extensions/
//! app/scripts/         scripts of the UI, compiled for the native renderer
//! ```

mod bytecode;
mod icon;
pub(crate) mod manifest;
mod scripts;
pub mod shell;
pub(crate) mod workers;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_build::overlay::Overlays;
use krate_build::{BuildOptions, BuildReport, Builder};
use krate_bundler::RolldownBundler;
use krate_config::native::NativeConfig;
use krate_diag::{Diagnostic, Severity};
use krate_native_proto::manifest::{MANIFEST_FILE, Manifest};

pub use self::shell::{Lookup, Target};
use crate::capability::Needs;
use crate::features::{self, Uses};
use crate::go::Purpose;
use crate::project::is_script;
use crate::{Before, Code, Project, lean, webless};

/// The output of native builds below the root.
pub const OUT: &str = "dist-native";
/// Is in an app directory until its manifest is written. A build that failed,
/// such as one whose host code does not compile, leaves it for the next one.
pub(crate) const UNFINISHED: &str = ".krate-unfinished";
const TARGET: &str = "KR7204";
const FAILED: &str = "KR7192";

/// What to build.
#[derive(Debug, Clone, Default)]
pub struct Build {
    /// The directory of the output. The app is `app` in it.
    pub out: PathBuf,
    pub target: Target,
    pub verbose: bool,
    /// Leaves out the programs that are compiled for a target: the Go and Rust
    /// hosts and the workers. A release makes them for each.
    pub pages_only: bool,
    /// Set by `krate native dev` and `test`.
    pub develop: Option<Develop>,
}

/// What an app has only while it is developed.
#[derive(Debug, Clone, Default)]
pub struct Develop {
    /// Where debuggers attach to the host children, one after the other.
    pub inspect: Vec<String>,
    /// Compiles the Go and Rust hosts for a debugger.
    pub debug_go: bool,
}

impl Build {
    /// A build for this machine. `out` may be relative to the root.
    pub fn new(root: &Path, out: &str) -> Self {
        let out = if out.is_empty() { OUT } else { out };
        Self {
            out: krate_diag::paths::native(root.join(out)),
            ..Self::default()
        }
    }

    pub fn app(&self) -> PathBuf {
        self.out.join("app")
    }
}

/// The error for a `--target` that does not exist.
pub fn unknown_target(target: &str) -> Diagnostic {
    let message = format!("unknown native target {target:?}");
    let hint = "use <os>/<arch>, for example linux/amd64, darwin/arm64 or windows/amd64";
    Diagnostic::new("--target", 1, 1, message, hint, "").with_code(TARGET)
}

/// A finished app directory.
pub struct App {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub code: Code,
    pub site: BuildReport,
    /// The permissions with their places, but not while an app is developed.
    pub needs: Option<Needs>,
    pub warnings: Vec<Diagnostic>,
    /// Remarks without a place.
    pub notes: Vec<String>,
}

/// The config with its defaults, also without a `native` block.
pub fn effective(config: &krate_config::Config) -> NativeConfig {
    config.effective_native().unwrap_or_else(|| {
        let native = Some(NativeConfig::default());
        let config = krate_config::Config {
            native,
            ..krate_config::Config::default()
        };
        config.effective_native().unwrap_or_default()
    })
}

pub(crate) fn io_error(what: &str, e: &io::Error) -> Vec<Diagnostic> {
    vec![Diagnostic::error(format!("{what}: {e}")).with_code(FAILED)]
}

/// Makes a site builder for the UI of an app: no code of the site runs on a
/// server, and the shell serves the files as they are.
pub fn prepare(builder: &mut Builder, app: &Path) -> Arc<Overlays> {
    let native = builder.config.native.as_ref();
    if !native.is_some_and(|n| n.view_transitions == "auto") {
        builder.config.view_transitions = "off".into();
    }
    let compress = &mut builder.config.compress;
    (compress.brotli, compress.gzip) = (Some(false), Some(false));
    builder.config.out_dir = app.join("dist").to_string_lossy().into_owned();
    let overlays = Arc::new(Overlays::default());
    builder.overlays = Some(overlays.clone());
    overlays
}

/// Refuses to write over a directory `app` that is something else.
pub(crate) fn check_out(app: &Path) -> Result<(), Vec<Diagnostic>> {
    let Ok(entries) = std::fs::read_dir(app) else {
        return Ok(());
    };
    // A build that failed early left nothing but the UI.
    let ours =
        |name: &std::ffi::OsStr| name == "dist" || name.to_string_lossy().starts_with(".dist.");
    let mut other = entries
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| !ours(n));
    let begun = [MANIFEST_FILE, UNFINISHED]
        .iter()
        .any(|f| app.join(f).is_file());
    if begun || other.next().is_none() {
        return Ok(());
    }
    let message = format!("{} exists and is no app directory", app.display());
    let hint = "choose another directory with --out, or remove this one";
    Err(vec![
        Diagnostic::error(message).with_code(FAILED).with_hint(hint),
    ])
}

/// Removes what an earlier build left beside the UI.
pub(crate) fn clean(app: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(app)? {
        let entry = entry?;
        if entry.file_name() == "dist" {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    // What servers need of a site.
    match std::fs::remove_dir_all(app.join("dist/.krate")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Builds the app directory of a project.
pub fn build(mut builder: Builder, options: &Build) -> Result<App, Vec<Diagnostic>> {
    let app = options.app();
    check_out(&app)?;
    let (root, config) = (builder.root.clone(), builder.config.clone());
    let project = Project::read(&root, &config);
    let native = effective(&config);
    let bundler = RolldownBundler;
    let code = Code::read(&project, &bundler, options.verbose, Before::default())?;
    let mut warnings = code.host.warnings.clone();
    if webless::wanted(&native) {
        let found = webless::check(&project, &native, &code.placement, &options.target.os);
        if found.iter().any(|d| d.severity == Severity::Error) {
            return Err(found);
        }
        warnings.extend(found);
    }
    let needs = options.develop.is_none().then(|| {
        warnings.extend(lean::check(&project, &code.placement));
        Needs::of(&project, &code.placement)
    });
    if let Some(needs) = &needs {
        fail(needs.refused(&native.permissions))?;
    }

    if native.renderer == "native" && options.develop.is_none() {
        // The compiled page scripts have some functions of the runtime in
        // Rust; the bundler says which those are.
        let names = crate::logic::names_dir(&root);
        let _ = std::fs::remove_dir_all(&names);
        krate_bundler::names::write_to(names);
    }
    let overlays = prepare(&mut builder, &app);
    overlays.set(code.host.overlays.clone());
    let site = BuildOptions {
        replace_out_dir: true,
        ..BuildOptions::default()
    };
    let mut site = builder.build(&site).map_err(|f| f.diagnostics)?;
    warnings.append(&mut site.diagnostics);
    clean(&app).map_err(|e| io_error("cleaning the app directory", &e))?;
    let uses = Uses::of_directory(&app.join("dist"));

    let mut made = manifest::Making {
        project: &project,
        native: &native,
        build: options,
        app: &app,
        code: &code,
        uses: &uses,
        go: manifest::GoBinary {
            kept: options.pages_only,
            ..manifest::GoBinary::default()
        },
        rust: manifest::GoBinary {
            kept: options.pages_only,
            ..manifest::GoBinary::rust()
        },
        notes: Vec::new(),
        warnings,
    };
    let (manifest, needs) = made.write(Some(&site), needs, &bundler)?;
    if webless::wanted(&native) && options.develop.is_none() {
        scripts::compile(&app).map_err(|e| io_error("compiling the scripts", &e))?;
    }
    let manifest::Making {
        mut notes,
        warnings,
        ..
    } = made;
    // A release compiles them for each of its targets.
    if native.renderer == "native" && options.develop.is_none() && !options.pages_only {
        notes.extend(crate::logic::Scripts::of(&root, &native, &app, &app, options).build()?);
    }
    Ok(App {
        dir: app,
        manifest,
        code,
        site,
        needs,
        warnings,
        notes,
    })
}

/// Builds everything of an app but its UI, which a dev server has.
pub(crate) fn build_without_ui(
    project: &Project<'_>,
    code: &Code,
    options: &Build,
    [go, rust]: [manifest::GoBinary; 2],
) -> Result<(Manifest, Vec<String>), Vec<Diagnostic>> {
    let (app, native) = (options.app(), effective(project.config));
    let texts = project.files.iter().filter(|f| is_script(&f.path));
    let uses = texts.map(|f| features::scan(&f.rel, &f.text));
    let uses = uses.fold(Uses::default(), Uses::and);
    let mut made = manifest::Making {
        project,
        native: &native,
        build: options,
        app: &app,
        code,
        uses: &uses,
        go,
        rust,
        notes: Vec::new(),
        warnings: Vec::new(),
    };
    let (manifest, _) = made.write(None, None, &RolldownBundler)?;
    Ok((manifest, made.notes))
}

/// The errors, when there are any.
fn fail(errors: Vec<Diagnostic>) -> Result<(), Vec<Diagnostic>> {
    if errors.iter().any(|d| d.severity == Severity::Error) {
        Err(errors)
    } else {
        Ok(())
    }
}

/// How a Go or Rust host is compiled in a build.
fn purpose(build: &Build) -> Purpose<'_> {
    match &build.develop {
        Some(d) if d.debug_go => Purpose::Debug,
        Some(_) => Purpose::Develop,
        None => Purpose::Release(None),
    }
}
