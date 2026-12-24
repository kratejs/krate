//! An app while it is developed: the dev server of `krate dev` has its pages,
//! and the shell runs its host code from an app directory that follows the
//! edits.

pub mod bundle;
pub mod debug;
pub mod inspect;
pub mod shell;

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use krate_build::Builder;
use krate_build::overlay::Overlays;
use krate_bundler::RolldownBundler;
use krate_config::Config;
use krate_dev::feed::{Event, Mark};
use krate_dev::hub::Hub;
use krate_dev::watch::Batch;
use krate_diag::{Diagnostic, Severity};
use krate_native_proto::manifest::Manifest;

use self::shell::Shell;
use crate::app::manifest::GoBinary;
use crate::app::{self, Build};
use crate::host::{CLIENT, QUICKJS};
use crate::project::{is_compiled, is_go, is_rust, is_script};
use crate::{Before, Code, Project, runtime, webless};

const RELOAD: Duration = Duration::from_secs(30);
/// A Go host may have to leave first.
const RESTART: Duration = Duration::from_secs(60);
const FAILED: &str = "KR7192";

/// The host code of an app that is being developed.
pub struct Dev {
    root: PathBuf,
    config: Config,
    build: Build,
    pub overlays: Arc<Overlays>,
    state: Mutex<State>,
    shell: OnceLock<Arc<Shell>>,
}

/// What the running shell has.
struct State {
    code: Code,
    manifest: Manifest,
    /// The bundles of host code.
    scripts: u64,
    /// The generated part of the Go host, and how often it was built.
    glue: u64,
    builds: usize,
    /// The client of the stubs, with the values of build functions.
    client: Option<Vec<u8>>,
    /// The same as `glue` and `builds` for the Rust host.
    rust_glue: Option<Vec<u8>>,
    rust_builds: usize,
    /// The files that the Rust host was compiled of.
    rust_inputs: BTreeSet<PathBuf>,
    /// Edited, but not compiled since: the edit was broken.
    stale: Stale,
    /// Built, but the shell did not take it.
    reload: bool,
    restart: bool,
    restart_rust: bool,
}

#[derive(Clone, Copy, Default)]
struct Stale {
    go: bool,
    rust: bool,
}

/// A digest of the bundles that run while an app is developed.
fn scripts(code: &Code) -> u64 {
    let mut sum = DefaultHasher::new();
    let runs = |r: &str| r == QUICKJS || runtime::is_child(r);
    for g in code.host.groups.iter().filter(|g| runs(&g.runtime)) {
        (&g.runtime, std::fs::read(&g.bundle).ok()).hash(&mut sum);
    }
    sum.finish()
}

/// A digest of what the Go host is generated from.
fn glue(code: &Code) -> u64 {
    let mut sum = DefaultHasher::new();
    if let Some((_, host)) = &code.go {
        for g in &host.glue {
            (&g.import_path, std::fs::read(&g.file).ok()).hash(&mut sum);
        }
    }
    sum.finish()
}

fn client(code: &Code) -> Option<Vec<u8>> {
    std::fs::read(code.dir.join(CLIENT)).ok()
}

fn has_go(code: &Code) -> bool {
    code.go.as_ref().is_some_and(|(_, h)| !h.glue.is_empty())
}

fn serves(code: &Code) -> bool {
    code.rust.as_ref().is_some_and(|h| h.serves())
}

fn rust_glue(code: &Code) -> Option<Vec<u8>> {
    code.rust.as_ref()?.glue()
}

/// The name of the program of an app after some builds.
fn named(first: GoBinary, builds: usize, compile: bool) -> GoBinary {
    GoBinary {
        name: match builds {
            0 => first.name,
            n => format!("{}-{n}", first.name),
        },
        kept: !compile,
    }
}

/// The warnings of [`webless`] for an app with the native renderer, or
/// everything it found when a use cannot work.
fn engine_uses(project: &Project<'_>, code: &Code) -> Result<Vec<Diagnostic>, Vec<Diagnostic>> {
    let native = app::effective(project.config);
    if !webless::wanted(&native) {
        return Ok(Vec::new());
    }
    let os = app::Target::default().os;
    let found = webless::check(project, &native, &code.placement, &os);
    if found.iter().any(|d| d.severity == Severity::Error) {
        Err(found)
    } else {
        Ok(found)
    }
}

impl Dev {
    /// Builds everything but the UI. Gives the remarks of the build too.
    pub fn start(
        builder: &mut Builder,
        build: Build,
    ) -> Result<(Self, Vec<String>, Vec<Diagnostic>), Vec<Diagnostic>> {
        let dir = build.app();
        app::check_out(&dir)?;
        let config = builder.config.clone();
        let root = builder.root.clone();
        let project = Project::read(&root, &config);
        let code = Code::read(&project, &RolldownBundler, build.verbose, Before::default())?;
        // The shell wants the directory of the UI, also with nothing in it.
        std::fs::create_dir_all(dir.join("dist"))
            .and_then(|()| app::clean(&dir))
            .map_err(|e| app::io_error("cleaning the app directory", &e))?;
        let mut found = engine_uses(&project, &code)?;
        let programs = [GoBinary::default(), GoBinary::rust()];
        let (manifest, notes) = app::build_without_ui(&project, &code, &build, programs)?;
        let overlays = app::prepare(builder, &dir);
        overlays.set(code.host.overlays.clone());
        let mut warnings = code.host.warnings.clone();
        warnings.append(&mut found);
        let state = State {
            manifest,
            scripts: scripts(&code),
            glue: glue(&code),
            client: client(&code),
            rust_glue: rust_glue(&code),
            rust_inputs: code.rust.as_ref().map(|h| h.inputs()).unwrap_or_default(),
            code,
            builds: 0,
            rust_builds: 0,
            stale: Stale::default(),
            reload: false,
            restart: false,
            restart_rust: false,
        };
        let dev = Self {
            root,
            config,
            build,
            overlays,
            state: Mutex::new(state),
            shell: OnceLock::new(),
        };
        Ok((dev, notes, warnings))
    }

    pub fn app(&self) -> PathBuf {
        self.build.app()
    }

    pub fn manifest(&self) -> Manifest {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.manifest.clone()
    }

    /// The shell that later edits are for.
    pub fn attach(&self, shell: Arc<Shell>) {
        let _ = self.shell.set(shell);
    }

    /// Whether a batch can change host code, or how the UI is split from it.
    fn concerns(&self, batch: &Batch) -> bool {
        let module = |p: &Path| self.is_root_file(p, &["go.mod", "go.sum"]);
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        batch.rescan
            || batch.paths.iter().any(|p| {
                is_script(p) || is_go(p) || module(p) || self.is_rust_edit(&state.rust_inputs, p)
            })
    }

    fn is_root_file(&self, path: &Path, names: &[&str]) -> bool {
        path.parent() == Some(&self.root)
            && path
                .file_name()
                .is_some_and(|n| names.iter().any(|name| n == *name))
    }

    /// Whether an edit may change the Rust host. API routes are a program of
    /// their own.
    fn is_rust_edit(&self, inputs: &BTreeSet<PathBuf>, path: &Path) -> bool {
        let api = krate_build::rustapi::api_dir(&self.root);
        let settings = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"];
        is_rust(path) && !path.starts_with(api)
            || self.is_root_file(path, &settings)
            || inputs.contains(path)
    }

    fn tell(&self, line: &str, within: Duration) -> Result<(), Vec<Diagnostic>> {
        let Some(shell) = self.shell.get() else {
            // It reads the app when it starts.
            return Ok(());
        };
        shell.send(line, within).map(drop).map_err(|why| {
            let what = match line {
                "restart-gohost" => "restarting the Go host",
                "restart-rusthost" => "restarting the Rust host",
                _ => "reloading the host code",
            };
            let error = Diagnostic::error(format!("{what}: {why}"));
            vec![
                error
                    .with_code(FAILED)
                    .with_hint("fix the host code: the app takes it over with the next edit"),
            ]
        })
    }

    fn follow(&self, batch: &Batch, hub: &Hub) -> Result<BTreeSet<PathBuf>, Vec<Diagnostic>> {
        let started = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *state;
        let project = Project::read(&self.root, &self.config);
        let go_edited = batch.rescan
            || batch.paths.iter().any(|p| {
                !is_script(p)
                    && !p.to_string_lossy().ends_with("_test.go")
                    && (is_go(p) || p.parent() == Some(&self.root) && !is_rust(p))
            });
        let rust_edited =
            batch.rescan || (batch.paths.iter()).any(|p| self.is_rust_edit(&state.rust_inputs, p));
        state.stale.go |= go_edited;
        state.stale.rust |= rust_edited;
        let last = Before {
            go: (!state.stale.go).then_some(&state.code),
            rust: (!state.stale.rust).then_some(&state.code),
        };
        let code = Code::read(&project, &RolldownBundler, self.build.verbose, last)?;
        // A new use that cannot work shows as an error of the edit.
        engine_uses(&project, &code)?;
        let (scripts, glue) = (scripts(&code), glue(&code));
        let reload = scripts != state.scripts || state.reload;
        let compile =
            has_go(&code) && (state.stale.go || glue != state.glue || !has_go(&state.code));
        let gone = has_go(&state.code) && !has_go(&code);
        let new_glue = rust_glue(&code);
        let rust = serves(&code)
            && (state.stale.rust || new_glue != state.rust_glue || !serves(&state.code));
        let rust_gone = serves(&state.code) && !serves(&code);
        if reload || compile || gone || rust || rust_gone {
            let builds = state.builds + usize::from(compile);
            let rust_builds = state.rust_builds + usize::from(rust);
            let programs = [
                named(GoBinary::default(), builds, compile),
                named(GoBinary::rust(), rust_builds, rust),
            ];
            let made = app::build_without_ui(&project, &code, &self.build, programs)?;
            state.manifest = made.0;
            (state.builds, state.rust_builds) = (builds, rust_builds);
            state.reload |= reload;
            state.restart |= compile || gone;
            state.restart_rust |= rust || rust_gone;
        }
        state.stale = Stale::default();
        (state.scripts, state.glue) = (scripts, glue);
        state.rust_glue = new_glue;
        if rust || rust_gone {
            let read = code.rust.as_ref().map(|h| h.inputs());
            state.rust_inputs = read.unwrap_or_default();
        }
        let (changed, client) = (self.overlays.set(code.host.overlays.clone()), client(&code));
        let other_client = client != state.client;
        state.client = client;
        let before = std::mem::replace(&mut state.code, code);
        self.hand_over(state, hub, started)?;

        let split = |p: &PathBuf| {
            let all: [&BTreeMap<PathBuf, String>; 2] =
                [&before.host.overlays, &state.code.host.overlays];
            all.iter().any(|o| o.contains_key(p))
        };
        // A file that was split is a change for the UI when its text there is
        // another one, and a file of the Go or Rust host never is.
        let mut ui: BTreeSet<PathBuf> = batch
            .paths
            .iter()
            .filter(|p| !split(p) && !is_compiled(p))
            .cloned()
            .collect();
        ui.extend(changed);
        if other_client {
            ui.insert(state.code.dir.join(CLIENT));
        }
        Ok(ui)
    }

    /// Lets the shell take what was built.
    fn hand_over(
        &self,
        state: &mut State,
        hub: &Hub,
        started: Instant,
    ) -> Result<(), Vec<Diagnostic>> {
        let done = |what: &str, how: &str, mark| {
            let event = Event::new(mark, what, how).took(started.elapsed());
            hub.event(event, &format!("  * {what} {how}"));
        };
        if state.reload {
            self.tell("reload-hostjs", RELOAD)?;
            state.reload = false;
            done("host code", "reloaded", Mark::Change);
        }
        if state.restart {
            self.tell("restart-gohost", RESTART)?;
            state.restart = false;
            self.remove_old_hosts(&state.manifest);
            done("Go host", "restarted", Mark::Restart);
        }
        if state.restart_rust {
            self.tell("restart-rusthost", RESTART)?;
            state.restart_rust = false;
            self.remove_old_hosts(&state.manifest);
            done("Rust host", "restarted", Mark::Restart);
        }
        Ok(())
    }

    /// Removes the programs of earlier builds. One that something still holds
    /// goes with a later one.
    fn remove_old_hosts(&self, now: &Manifest) {
        for (dir, host) in [("gohost", &now.go_host), ("rusthost", &now.rust_host)] {
            let current = host.as_ref().map(|h| self.app().join(&h.binary));
            let all = std::fs::read_dir(self.app().join(dir));
            for entry in all.into_iter().flatten().flatten() {
                if current.as_ref() != Some(&entry.path()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

impl krate_dev::HostChanges for Dev {
    fn changed(&self, batch: &Batch, hub: &Hub) -> Result<BTreeSet<PathBuf>, Vec<Diagnostic>> {
        if self.concerns(batch) {
            self.follow(batch, hub)
        } else {
            Ok(batch.paths.clone())
        }
    }

    fn inputs(&self) -> BTreeSet<PathBuf> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.rust_inputs.clone()
    }
}
