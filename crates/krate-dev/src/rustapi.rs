//! Compiles the Rust API routes (`src/api/*.rs`) while the server runs.
//! Pages never wait for cargo, and an edit during a compile stops it: only
//! the newest sources matter.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use krate_build::Builder;
use krate_build::rustapi::{self, CompileError, Plan, Profile};
use krate_diag::Diagnostic;
use krate_serve::rustapi::RouteSpec;
use krate_serve::server::App;
use tokio::sync::Notify;

use crate::feed::{Event, Mark, count};
use crate::site::{Inner, diag_line};

const KEY: &str = "rust";
const LABEL: &str = "Rust API";

/// Tells the compile loop what happened.
#[derive(Default)]
pub(crate) struct Compiler {
    kick: Notify,
    cancel: Arc<AtomicBool>,
    stopped: AtomicBool,
    /// What the last compile read: path dependencies and included files.
    inputs: Mutex<BTreeSet<PathBuf>>,
}

impl Compiler {
    /// The sources changed: a running compile stops and another starts.
    pub fn changed(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.kick.notify_one();
    }

    /// Ends the loop, and cargo with it.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.changed();
    }

    /// Whether an edit of `p` may change the host.
    pub fn reads(&self, root: &Path, p: &Path) -> bool {
        rustapi::is_source(root, p) || self.inputs.lock().expect("rust inputs").contains(p)
    }
}

fn specs(plan: &Plan) -> Vec<RouteSpec> {
    plan.entries()
        .into_iter()
        .map(|e| RouteSpec {
            pattern: e.pattern,
            methods: e.methods,
            file: e.file,
            max_duration: e.max_duration,
        })
        .collect()
}

/// Names the routes to the server before their host is compiled.
pub(crate) fn announce(site: &Inner, app: &App) {
    let builder = Builder::for_project(site.session.root(), site.session.config().clone());
    if let Ok(Some(plan)) = builder.rust_api_plan() {
        app.rust.compiling(specs(&plan));
    }
}

/// Runs until [`Compiler::stop`].
pub(crate) async fn compile_changes(site: Arc<Inner>) {
    let compiler = &site.rust;
    let mut running: Option<PathBuf> = None;
    // Whether the last compile failed.
    let mut broken = false;
    loop {
        compiler.kick.notified().await;
        if compiler.stopped.load(Ordering::SeqCst) {
            return;
        }
        compiler.cancel.store(false, Ordering::SeqCst);
        let Some(app) = site.app() else {
            return;
        };
        let host = &app.rust;
        let started = Instant::now();
        let builder = Builder::for_project(site.session.root(), site.session.config().clone());
        let plan = tokio::task::spawn_blocking(move || builder.rust_api_plan()).await;
        let plan = match plan {
            Ok(Ok(Some(p))) => p,
            Ok(Ok(None)) => {
                site.hub.clear_server_error(KEY);
                let was_broken = std::mem::take(&mut broken);
                if running.take().is_some() || host.active() || was_broken {
                    host.stop().await;
                    site.hub.event(
                        Event::new(Mark::Change, LABEL, "removed"),
                        "  Rust API routes removed",
                    );
                    if was_broken {
                        // Open tabs show the error until then.
                        site.hub.reload(None, false);
                    }
                } else {
                    host.unchanged();
                }
                rustapi::remove_output(site.session.root(), Profile::Dev);
                continue;
            }
            Ok(Err(d)) => {
                broken = true;
                failed(&site, host, &d, started);
                continue;
            }
            Err(_) => continue,
        };
        host.compiling(specs(&plan));
        if rustapi::is_first_build(site.session.root(), Profile::Dev) {
            // It takes a while: later edits do not.
            site.hub.event(
                Event::new(Mark::Note, LABEL, "compiling crates, once"),
                "  Compiling the Rust API routes and their crates (once; later edits are quick)...",
            );
        } else {
            site.hub.quiet("  Compiling the Rust API routes...");
        }
        let cancel = compiler.cancel.clone();
        let built = tokio::task::spawn_blocking(move || {
            rustapi::compile(&plan, Profile::Dev, Some(&cancel))
        })
        .await;
        let built = match built {
            Ok(Ok(b)) => b,
            // The newer edit has kicked the loop.
            Ok(Err(CompileError::Cancelled)) => continue,
            Ok(Err(CompileError::Failed(d))) => {
                broken = true;
                failed(&site, host, &d, started);
                continue;
            }
            Err(e) => {
                broken = true;
                failed(&site, host, &[Diagnostic::error(e.to_string())], started);
                continue;
            }
        };
        site.watch_outside(&built.inputs);
        *compiler.inputs.lock().expect("rust inputs") = built.inputs;
        let first = running.is_none();
        if running.as_ref() == Some(&built.binary) && host.active() {
            host.unchanged();
            site.hub.clear_server_error(KEY);
            if std::mem::take(&mut broken) {
                site.hub.event(
                    Event::new(Mark::Done, format!("{LABEL} fixed"), "").took(started.elapsed()),
                    "  Rust API routes compile again",
                );
                site.hub.reload(None, false);
            }
            site.report(&built.warnings);
            continue;
        }
        match host.restart().await {
            Ok(n) => {
                running = Some(built.binary);
                site.hub.clear_server_error(KEY);
                let routes = count(n, "route");
                let fixed = std::mem::take(&mut broken);
                let event = match (fixed, first) {
                    (true, _) => Event::new(Mark::Done, format!("{LABEL} fixed"), routes),
                    (false, true) => Event::new(Mark::Done, LABEL, routes),
                    (false, false) => {
                        Event::new(Mark::Change, LABEL, format!("restarted, {routes}"))
                    }
                };
                site.hub.event(
                    event.took(started.elapsed()),
                    &format!(
                        "  * Rust API host started ({n} routes, {:.1?})",
                        started.elapsed()
                    ),
                );
                site.report(&built.warnings);
                if !first || fixed {
                    site.hub.reload(None, false);
                }
            }
            Err(e) => {
                broken = true;
                failed(&site, host, &[Diagnostic::error(e)], started);
            }
        }
    }
}

fn failed(site: &Inner, host: &krate_serve::rustapi::RustHost, d: &[Diagnostic], started: Instant) {
    host.broken(d.first().map_or_else(String::new, diag_line));
    site.api_errors(KEY, LABEL, d, started.elapsed());
}
