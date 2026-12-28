//! All host code of an app: the TypeScript bundle in the built-in VM, the
//! programs of Go and Rust, and TypeScript hosts on Node, Bun or Deno.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use krate_native_platform::Handler;
use krate_native_proto::manifest::{HostChildSpec, Manifest};
use krate_native_proto::transport::PARENT_ENV;
use tokio::sync::Mutex;

use crate::child::{self, Child, RunDir, SdkSocket, Start, sdk_socket};
use crate::delve::Delve;
use crate::files::AppFiles;
use crate::jshost::{self, JsHost};
use crate::registry::Registry;
use crate::reports::DIR_ENV;
use crate::scheme::{self, Server};
use crate::sdk::crash::CrashArea;
use crate::shell::log;

/// How long one synchronous step of host code may take.
const WATCHDOG: Duration = Duration::from_secs(600);
const GO_READY: Duration = Duration::from_secs(30);
const RUST_READY: Duration = Duration::from_secs(30);
/// A JavaScript runtime may compile a lot before its host code listens.
pub(crate) const JS_READY: Duration = Duration::from_secs(60);
/// Carries the memory profile to a Go host.
const MEMORY_ENV: &str = "KRATE_MEMORY_PROFILE";

/// What the children need to find the SDK.
struct Private {
    dir: Arc<RunDir>,
    sdk: SdkSocket,
}

#[derive(Default)]
struct Running {
    js: Option<Arc<JsHost>>,
    go: Option<Arc<Child>>,
    rust: Option<Arc<Child>>,
    /// By their entry.
    children: HashMap<String, Arc<Child>>,
}

pub struct Hosts {
    pub(crate) registry: Arc<Registry>,
    pub(crate) files: AppFiles,
    /// The cache directory of the app.
    cache: PathBuf,
    pub(crate) dev: bool,
    /// Runs the Go host, when a dev run wants to debug it.
    delve: Option<Delve>,
    crashes: Arc<CrashArea>,
    running: Mutex<Running>,
    /// Set up when the first child starts. Apart from the rest, because host
    /// code that is still loading may start a worker.
    private: Mutex<Option<Private>>,
}

/// Finds a program by name on `PATH`, as a shell would. On Windows that
/// includes `.cmd` files, which npm-style tools are.
fn find_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        return Some(PathBuf::from(name));
    }
    let extensions: Vec<String> = if cfg!(windows) {
        let list = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        let list = list.split(';').filter(|e| !e.is_empty());
        std::iter::once("").chain(list).map(str::to_owned).collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        extensions
            .iter()
            .map(|e| dir.join(format!("{name}{e}")))
            .find(|p| p.is_file() && (!cfg!(windows) || p.extension().is_some()))
    })
}

fn merge(listed: &[String], reported: Vec<String>) -> Vec<String> {
    let mut out = listed.to_vec();
    for id in reported {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

impl Hosts {
    pub fn new(
        registry: Arc<Registry>,
        files: AppFiles,
        cache: PathBuf,
        dev: bool,
        crashes: Arc<CrashArea>,
    ) -> Self {
        Self {
            registry,
            files,
            cache,
            dev,
            delve: dev.then(Delve::of_process).flatten(),
            crashes,
            running: Mutex::default(),
            private: Mutex::default(),
        }
    }

    /// Loads the TypeScript host code, or loads it again after a change.
    pub async fn reload_js(&self, manifest: &Manifest) -> Result<(), String> {
        let mut running = self.running.lock().await;
        self.reload_vm(&mut running, manifest).await?;
        self.restart_children(&mut running, manifest).await
    }

    async fn reload_vm(&self, running: &mut Running, manifest: &Manifest) -> Result<(), String> {
        let Some(spec) = &manifest.host_js else {
            return Ok(());
        };
        let read = |name: &str, what: &str| {
            self.files
                .read(name)
                .map_err(|e| format!("reading {what} {name}: {e}"))
        };
        let source = String::from_utf8(read(&spec.bundle, "the host bundle")?)
            .map_err(|_| format!("the host bundle {} is not UTF-8", spec.bundle))?;
        let map = match spec.map.as_str() {
            "" => None,
            name => Some(read(name, "the host source map")?),
        };
        let host = match &running.js {
            Some(host) => host.clone(),
            None => self.start_vm(manifest, spec.memory_mb)?,
        };
        let exports = host.load(source, map, &spec.bundle).await?;
        self.register("hostjs", exports)?;
        running.js = Some(host);
        Ok(())
    }

    fn register(
        &self,
        owner: &str,
        exports: Vec<crate::registry::Registration>,
    ) -> Result<(), String> {
        self.registry
            .register(owner, exports)
            .map_err(|e| format!("registering host functions: {e}"))
    }

    fn start_vm(&self, manifest: &Manifest, memory_mb: i64) -> Result<Arc<JsHost>, String> {
        let mb = match memory_mb {
            0 => manifest.memory_profile().host_memory_mb(),
            mb => mb,
        };
        let options = jshost::Options {
            memory_mb: usize::try_from(mb).unwrap_or(64),
            watchdog: WATCHDOG,
            dev: self.dev,
            env: HashMap::from([
                ("NODE_ENV".into(), self.node_env().into()),
                (
                    "KRATE_APP_DIR".into(),
                    self.files.dir().to_string_lossy().into_owned(),
                ),
            ]),
            log: Arc::new(|line| log(line)),
        };
        JsHost::start(
            options,
            Arc::downgrade(&self.registry),
            tokio::runtime::Handle::current(),
        )
    }

    pub(crate) fn node_env(&self) -> &'static str {
        if self.dev {
            "development"
        } else {
            "production"
        }
    }

    /// The socket directory, and the address of the SDK for children.
    async fn private(&self) -> Result<(Arc<RunDir>, String), String> {
        let mut private = self.private.lock().await;
        if let Some(p) = &*private {
            return Ok((p.dir.clone(), p.sdk.endpoint.to_string()));
        }
        let failed = |e| format!("opening the private SDK address: {e}");
        let dir = RunDir::create().map_err(failed)?;
        let mut options = scheme::Options::new(self.registry.clone());
        // Host code is the app itself; no permission applies to it.
        options.trusted = true;
        options.dev = self.dev;
        let handler: Arc<dyn Handler> = Server::new(options);
        let sdk = sdk_socket(&dir, handler).await.map_err(failed)?;
        let address = sdk.endpoint.to_string();
        *private = Some(Private {
            dir: dir.clone(),
            sdk,
        });
        Ok((dir, address))
    }

    /// The directory for the sockets of a child.
    pub(crate) async fn sockets(&self) -> Result<Arc<RunDir>, String> {
        Ok(self.private().await?.0)
    }

    pub(crate) fn env(&self, manifest: &Manifest, sdk: String) -> Vec<(String, OsString)> {
        let mut env: Vec<(String, OsString)> = vec![
            ("KRATE_APP_DIR".into(), self.files.dir().into()),
            ("KRATE_APP_ID".into(), manifest.app_id.clone().into()),
            (
                "KRATE_APP_NAME".into(),
                manifest.product_name.clone().into(),
            ),
            ("KRATE_APP_VERSION".into(), manifest.version.clone().into()),
            (PARENT_ENV.into(), sdk.into()),
            // Where the runtime of a Go host leaves its last words.
            (DIR_ENV.into(), self.crashes.reports().dir().into()),
        ];
        if self.dev {
            env.push(("KRATE_DEV".into(), "1".into()));
        }
        env
    }

    pub(crate) fn child(
        prefix: &str,
        any_line: bool,
        ready: Duration,
        dir: Arc<RunDir>,
    ) -> Arc<Child> {
        let options = child::Options {
            prefix: format!("[{prefix}] "),
            ready_any_line: any_line,
            ready_timeout: ready,
            log: Arc::new(|line| log(line)),
        };
        Child::new(options, dir)
    }

    /// Starts the Go host, or replaces it by the program that is on disk now.
    pub async fn restart_go(&self, manifest: &Manifest) -> Result<(), String> {
        let mut running = self.running.lock().await;
        let Some(spec) = &manifest.go_host else {
            // An edit may have taken the last of it away.
            if let Some(child) = running.go.take() {
                child.stop().await;
                self.register("gohost", Vec::new())?;
            }
            return Ok(());
        };
        let (dir, sdk) = self.private().await?;
        let mut env = self.env(manifest, sdk);
        env.push((MEMORY_ENV.into(), manifest.memory_profile().name().into()));
        let unpack = || self.files.program(&spec.binary, &spec.sha256, &self.cache);
        let program = tokio::task::block_in_place(unpack)?;
        let (program, args) = match &self.delve {
            Some(delve) => {
                if running.go.is_some() {
                    delve.end().await;
                }
                delve.command(&program)
            }
            None => (program, Vec::new()),
        };
        let start = Start {
            program,
            args,
            env,
            ..Start::default()
        };
        let child = running
            .go
            .get_or_insert_with(|| Self::child("gohost", false, GO_READY, dir))
            .clone();
        child.start(&start).await?;
        self.collect_crashes(&child);
        let exports = child
            .remote()
            .exports(&spec.funcs, &spec.streams, &spec.signals);
        self.register("gohost", exports)
    }

    /// Reads the last words of a program once it has ended.
    fn collect_crashes(&self, child: &Arc<Child>) {
        let (ended, crashes) = (child.clone(), self.crashes.clone());
        tokio::spawn(async move {
            ended.exited().await;
            let _ = tokio::task::spawn_blocking(move || crashes.collect()).await;
        });
    }

    /// Starts the Rust host, or replaces it by the program that is on disk now.
    pub async fn restart_rust(&self, manifest: &Manifest) -> Result<(), String> {
        let mut running = self.running.lock().await;
        let Some(spec) = &manifest.rust_host else {
            // An edit may have taken the last of it away.
            if let Some(child) = running.rust.take() {
                child.stop().await;
                self.register("rusthost", Vec::new())?;
            }
            return Ok(());
        };
        let (dir, sdk) = self.private().await?;
        let unpack = || self.files.program(&spec.binary, &spec.sha256, &self.cache);
        let start = Start {
            program: tokio::task::block_in_place(unpack)?,
            env: self.env(manifest, sdk),
            ..Start::default()
        };
        let child = running
            .rust
            // Its `init` may print before it listens.
            .get_or_insert_with(|| Self::child("rusthost", true, RUST_READY, dir))
            .clone();
        child.start(&start).await?;
        // Nothing in a Rust program can tell of its own end, so this does.
        let (ended, crashes) = (child.clone(), self.crashes.clone());
        tokio::spawn(async move {
            if let Some(death) = ended.died().await {
                let _ = tokio::task::spawn_blocking(move || crashes.host_died(&death)).await;
            }
        });
        let exports = child
            .remote()
            .exports(&spec.funcs, &spec.streams, &spec.signals);
        self.register("rusthost", exports)
    }

    /// Starts the children the manifest lists, starts running ones again
    /// (their script may have changed) and stops those it no longer lists.
    async fn restart_children(
        &self,
        running: &mut Running,
        manifest: &Manifest,
    ) -> Result<(), String> {
        for spec in &manifest.host_children {
            self.restart_child(running, manifest, spec).await?;
        }
        let listed: HashSet<_> = manifest.host_children.iter().map(|s| &s.entry).collect();
        let gone: Vec<_> = running
            .children
            .keys()
            .filter(|entry| !listed.contains(entry))
            .cloned()
            .collect();
        for entry in gone {
            self.register(&format!("hostchild:{entry}"), Vec::new())?;
            if let Some(child) = running.children.remove(&entry) {
                child.stop().await;
            }
        }
        Ok(())
    }

    async fn restart_child(
        &self,
        running: &mut Running,
        manifest: &Manifest,
        spec: &HostChildSpec,
    ) -> Result<(), String> {
        let (dir, sdk) = self.private().await?;
        let (program, args) = command(self.files.dir(), &spec.runtime, &spec.entry, &spec.command)?;
        let mut env = self.env(manifest, sdk);
        env.push(("NODE_ENV".into(), self.node_env().into()));
        let start = Start {
            program,
            args,
            dir: Some(self.files.dir().to_owned()),
            env,
        };
        let child = running
            .children
            .entry(spec.entry.clone())
            .or_insert_with(|| Self::child(&spec.runtime, true, JS_READY, dir))
            .clone();
        child.start(&start).await?;
        let [funcs, streams, signals] = child.remote().list().await.unwrap_or_else(|e| {
            log(format_args!(
                "the {} host child did not list its ids: {e}",
                spec.runtime
            ));
            Default::default()
        });
        let exports = child.remote().exports(
            &merge(&spec.funcs, funcs),
            &merge(&spec.streams, streams),
            &merge(&spec.signals, signals),
        );
        self.register(&format!("hostchild:{}", spec.entry), exports)
    }

    /// The processes of host code that run, with what they are.
    pub async fn processes(&self) -> Vec<(u32, String)> {
        let running = self.running.lock().await;
        let mut all = Vec::new();
        if let Some(go) = &running.go
            && let Some(pid) = go.pid().await
        {
            all.push((pid, "gohost".to_owned()));
        }
        if let Some(rust) = &running.rust
            && let Some(pid) = rust.pid().await
        {
            all.push((pid, "rusthost".to_owned()));
        }
        for child in running.children.values() {
            if let Some(pid) = child.pid().await {
                all.push((pid, format!("hostchild:{}", child.name())));
            }
        }
        all
    }

    /// Ends all host code.
    pub async fn stop(&self) {
        let mut running = self.running.lock().await;
        if let Some(delve) = self.delve.as_ref().filter(|_| running.go.is_some()) {
            delve.end().await;
        }
        for child in running
            .go
            .take()
            .into_iter()
            .chain(running.rust.take())
            .chain(
                std::mem::take(&mut running.children)
                    .into_values()
                    .collect::<Vec<_>>(),
            )
        {
            child.stop().await;
        }
        if let Some(js) = running.js.take() {
            js.close();
        }
        *self.private.lock().await = None;
    }
}

/// The program and arguments that start a script or an executable of the app.
pub(crate) fn command(
    base: &Path,
    runtime: &str,
    entry: &str,
    command: &[String],
) -> Result<(PathBuf, Vec<OsString>), String> {
    let entry = base.join(entry);
    if !entry.is_file() {
        return Err(format!(
            "the {runtime} host child {} does not exist",
            entry.display()
        ));
    }
    let Some((name, args)) = command.split_first() else {
        return Ok((entry, Vec::new()));
    };
    let program = find_program(name).ok_or_else(|| {
        format!(
            "the {runtime} host child needs {name:?} on PATH (install it, or build the app with native.host.bundle so that the runtime ships inside it)"
        )
    })?;
    let args = args
        .iter()
        .map(|a| match a.as_str() {
            // Alone it may be any path; inside an argument it is text.
            "{entry}" => entry.clone().into(),
            a => a.replace("{entry}", &entry.to_string_lossy()).into(),
        })
        .collect();
    Ok((program, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_name_the_entry_by_its_full_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let entry = dir.path().join("host \u{e9}.mjs");
        std::fs::write(&entry, "").expect("script");
        let list = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let run = |c: &[&str]| command(dir.path(), "node", "host \u{e9}.mjs", &list(c));
        assert_eq!(run(&[]), Ok((entry.clone(), vec![])));
        let (program, args) = run(&["./rt", "--allow={entry}", "{entry}"]).expect("a command");
        assert_eq!(program, PathBuf::from("./rt"));
        let mut inside = OsString::from("--allow=");
        inside.push(&entry);
        assert_eq!(args, [inside, entry.into_os_string()]);
        assert!(
            run(&["no-such-runtime-here", "{entry}"])
                .expect_err("missing")
                .contains("on PATH")
        );
        assert!(
            command(dir.path(), "go", "gone", &[])
                .expect_err("gone")
                .contains("does not exist")
        );
    }

    #[test]
    fn programs_are_found_on_path() {
        let cargo = find_program(if cfg!(windows) { "cmd" } else { "sh" }).expect("a system shell");
        assert!(cargo.is_absolute() && cargo.is_file());
    }
}
