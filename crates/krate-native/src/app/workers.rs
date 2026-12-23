//! The programs of the background workers of an app.

use std::path::Path;

use krate_bundler::Bundler;
use krate_config::native::{NativeConfig, NativeWorker};
use krate_diag::Diagnostic;
use krate_native_proto::worker::{RestartPolicy, WorkerSpec};

use super::Build;
use super::shell::executable;
use crate::go::Go;
use crate::{Project, host, runtime};

/// The directory of the programs in the app.
pub const DIR: &str = "host/workers";

/// Makes the program of every worker, in the order of their names.
pub fn write(
    project: &Project<'_>,
    native: &NativeConfig,
    build: &Build,
    bundler: &dyn Bundler,
    app: &Path,
) -> Result<Vec<WorkerSpec>, Vec<Diagnostic>> {
    let mut names: Vec<(&String, &NativeWorker)> = native.workers.iter().collect();
    names.sort_by_key(|(name, _)| *name);
    let each = names.into_iter().map(|(name, worker)| {
        let restart = worker.restart.as_ref();
        let restart = restart.map(|r| RestartPolicy {
            policy: r.policy.clone(),
            max: r.max,
            backoff_ms: r.backoff_ms,
        });
        let mut spec = WorkerSpec {
            name: name.clone(),
            entry: format!("{DIR}/{name}"),
            args: worker.args.clone(),
            permissions: worker.permissions.clone(),
            restart: restart.unwrap_or_default(),
            autostart: worker.autostart,
            ..WorkerSpec::default()
        };
        program(project, native, worker, build, bundler, app, &mut spec)?;
        Ok(spec)
    });
    each.collect()
}

fn program(
    project: &Project<'_>,
    native: &NativeConfig,
    worker: &NativeWorker,
    build: &Build,
    bundler: &dyn Bundler,
    app: &Path,
    spec: &mut WorkerSpec,
) -> Result<(), Vec<Diagnostic>> {
    let name = spec.name.clone();
    let error = |message: &str, hint: &str| vec![project.in_config("", message, hint)];
    let file = |key: &str, path: &str| {
        let file = krate_diag::paths::native(project.root.join(path));
        if file.is_file() {
            return Ok(file);
        }
        let message = format!("native.workers.{name}.{key} {path:?} does not exist");
        Err(error(&message, "the path is relative to the project root"))
    };
    if !worker.entry.is_empty() {
        spec.runtime = match &*worker.runtime {
            "" => "node".into(),
            runtime => runtime.into(),
        };
        spec.entry.push_str(".mjs");
        let module = file("entry", &worker.entry)?;
        spec.command = runtime::command(&spec.runtime, &native.permissions, None);
        let to = app.join(&spec.entry);
        return host::bundle_worker(project, bundler, &module, &spec.runtime, &to);
    }
    if !worker.go.is_empty() {
        spec.runtime = "go".into();
        spec.entry = build.target.program(&spec.entry);
        let to = app.join(&spec.entry);
        let go = Go::find(project.root, build.verbose).map_err(|e| vec![*e])?;
        return go.compile_worker(&name, &worker.go, &to, &build.target);
    }
    spec.runtime = "exec".into();
    spec.entry = build.target.program(&spec.entry);
    let from = file("exec", &worker.exec)?;
    let to = app.join(&spec.entry);
    let copy = || {
        std::fs::create_dir_all(app.join(DIR))?;
        std::fs::copy(&from, &to)?;
        executable(&to)
    };
    copy().map_err(|e| {
        let message = format!("copying the {name} worker: {e}");
        error(&message, "check that the file can be read")
    })
}
