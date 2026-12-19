//! The QuickJS side of the plugin host: worker threads, each keeping one
//! loaded [`Session`] per plugin module, and the `krate` capabilities a
//! hook calls into.
//!
//! QuickJS runtimes are not `Send`, so a session never leaves the thread
//! that opened it. Hook calls come from any thread (page workers) and
//! queue for the next free worker.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use krate_jseval::{HostFn, Options, Session};

use super::api;

/// Defines `__krateInvoke(hook, optionsJSON)`, through which every hook
/// call goes. The hook context and the `krate` metadata are fetched (one
/// JSON document) only when the plugin implements the hook.
const DRIVER_JS: &str = r#"
globalThis.__krateInvoke = function (hookName, optionsJSON) {
  function fail(e) { return JSON.stringify({ error: (e && e.message) || String(e) }); }
  try {
    var mod = globalThis.__kratePluginModule || {};
    var plugin = mod.default || mod;
    if (typeof plugin === 'function') plugin = plugin(JSON.parse(optionsJSON));
    // Hooks live on the descriptor's .hooks, the module's named `hooks`
    // export (factory style), or the descriptor itself.
    var hooks = (plugin && plugin.hooks) || mod.hooks || plugin || {};
    var fn = hooks[hookName];
    if (typeof fn !== 'function') return JSON.stringify({ skip: true });
    var input = JSON.parse(_krate_hookInput());
    var krate = input.krate;
    krate.resolveFile = function (spec) { return _krate_resolveFile(String(spec)); };
    krate.readFile = function (spec) { return _krate_readFile(String(spec)); };
    krate.emitFile = function (path, content) { _krate_emitFile(String(path), String(content)); };
    krate.writeFileToRoot = function (rel, content) { _krate_writeFileToRoot(String(rel), String(content)); };
    krate.injectHead = function (html) { return JSON.parse(_krate_injectHead(String(html))); };
    krate.injectCSS = function (css) { return JSON.parse(_krate_injectCSS(String(css))); };
    krate.log = function () { _krate_log(Array.prototype.map.call(arguments, __krateText).join(' ')); };
    krate.warn = function () { _krate_warn(Array.prototype.map.call(arguments, __krateText).join(' ')); };
    var out = fn(input.ctx, JSON.parse(optionsJSON), krate);
    if (out && typeof out.then === 'function') {
      return Promise.resolve(out).then(function (v) { return JSON.stringify({ result: v }); }, fail);
    }
    return JSON.stringify({ result: out });
  } catch (e) {
    return fail(e);
  }
};
globalThis.__krateText = function (v) {
  if (typeof v === 'string') return v;
  try { var s = JSON.stringify(v); return s === undefined ? String(v) : s; } catch (e) { return String(v); }
};
globalThis.__krateHookNames = function (optionsJSON) {
  var mod = globalThis.__kratePluginModule || {};
  var plugin = mod.default || mod;
  if (typeof plugin === 'function') plugin = plugin(JSON.parse(optionsJSON));
  var hooks = (plugin && plugin.hooks) || mod.hooks || plugin || {};
  return JSON.stringify(Object.keys(hooks).filter(function (k) { return typeof hooks[k] === 'function'; }));
};
"#;

/// A plugin module the host runs.
#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    pub entry: PathBuf,
    pub options_json: String,
}

/// What one hook call produced besides its return value.
#[derive(Debug, Default)]
pub struct Effects {
    pub files: Vec<(String, String)>,
    pub head: Vec<String>,
    pub css: Vec<String>,
}

/// The outcome of one hook call: the return value JSON (`None` when the
/// plugin does not implement the hook) and the capability effects.
#[derive(Debug)]
pub struct Called {
    pub result: Option<String>,
    pub effects: Effects,
}

struct Job {
    module: usize,
    func: Func,
    input: String,
    reply: mpsc::Sender<Result<Called, String>>,
}

enum Func {
    Hook(&'static str),
    HookNames,
}

/// The per-call state the capability functions read and write.
#[derive(Default)]
struct CallState {
    input: String,
    effects: Effects,
}

/// What a plugin printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    /// `krate.log`: shown when verbose.
    Verbose,
    /// console.log.
    Info,
    /// `krate.warn`, console.warn and console.error.
    Warn,
}

/// Receives what a plugin prints, with the plugin's name.
pub type Logger = Arc<dyn Fn(&str, LogKind, &str) + Send + Sync>;

/// The output directory and where the build stages it: while a build is
/// staged, reads under the output directory see the staged files.
pub type Staging = Arc<Mutex<Option<(PathBuf, PathBuf)>>>;

pub struct Pool {
    modules: Arc<Vec<Module>>,
    root: PathBuf,
    staging: Staging,
    env: Arc<Vec<(String, String)>>,
    logger: Logger,
    size: usize,
    sender: Mutex<Option<mpsc::Sender<Job>>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("modules", &self.modules)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Pool {
    pub fn new(
        modules: Vec<Module>,
        root: &Path,
        env: Vec<(String, String)>,
        logger: Logger,
    ) -> Pool {
        let size = std::thread::available_parallelism()
            .map_or(2, |n| n.get())
            .clamp(1, 8);
        Pool {
            modules: Arc::new(modules),
            root: root.to_path_buf(),
            staging: Staging::default(),
            env: Arc::new(env),
            logger,
            size,
            sender: Mutex::new(None),
            workers: Mutex::new(Vec::new()),
        }
    }

    pub fn modules(&self) -> &[Module] {
        &self.modules
    }

    /// Maps the output directory to the staged output (None when the
    /// build is published or stopped).
    pub fn set_staging(&self, map: Option<(PathBuf, PathBuf)>) {
        *self.staging.lock().expect("plugin staging") = map;
    }

    /// Calls `hook` of module `module` with the hook input JSON
    /// (`{"ctx":...,"krate":...}`).
    pub fn call(&self, module: usize, hook: &'static str, input: String) -> Result<Called, String> {
        self.send(module, Func::Hook(hook), input)
    }

    /// The names of the hooks module `module` implements.
    pub fn hook_names(&self, module: usize) -> Result<Vec<String>, String> {
        let called = self.send(module, Func::HookNames, String::new())?;
        serde_json::from_str(called.result.as_deref().unwrap_or("[]"))
            .map_err(|e| format!("reading the hook names: {e}"))
    }

    fn send(&self, module: usize, func: Func, input: String) -> Result<Called, String> {
        let (reply, rx) = mpsc::channel();
        {
            let mut sender = self.sender.lock().expect("plugin pool");
            let tx = sender.get_or_insert_with(|| self.start());
            tx.send(Job {
                module,
                func,
                input,
                reply,
            })
            .map_err(|_| "the plugin workers stopped".to_string())?;
        }
        rx.recv()
            .map_err(|_| "a plugin worker stopped during the call".to_string())?
    }

    fn start(&self) -> mpsc::Sender<Job> {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let mut workers = self.workers.lock().expect("plugin workers");
        for i in 0..self.size {
            let rx = rx.clone();
            let modules = self.modules.clone();
            let root = self.root.clone();
            let staging = self.staging.clone();
            let env = self.env.clone();
            let logger = self.logger.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("krate-plugin-{i}"))
                .stack_size(8 << 20)
                .spawn(move || worker(&rx, &modules, &root, &staging, &env, &logger));
            if let Ok(h) = spawned {
                workers.push(h);
            }
        }
        tx
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        if let Ok(mut s) = self.sender.lock() {
            s.take();
        }
        if let Ok(mut w) = self.workers.lock() {
            for h in w.drain(..) {
                let _ = h.join();
            }
        }
    }
}

fn worker(
    rx: &Mutex<mpsc::Receiver<Job>>,
    modules: &[Module],
    root: &Path,
    staging: &Staging,
    env: &[(String, String)],
    logger: &Logger,
) {
    let state = Rc::new(RefCell::new(CallState::default()));
    let mut sessions: HashMap<usize, Result<Session, String>> = HashMap::new();
    loop {
        let job = {
            let Ok(rx) = rx.lock() else { return };
            match rx.recv() {
                Ok(j) => j,
                Err(_) => return,
            }
        };
        let Some(module) = modules.get(job.module) else {
            let _ = job.reply.send(Err("unknown plugin".into()));
            continue;
        };
        let session = sessions
            .entry(job.module)
            .or_insert_with(|| open(module, root, staging, env, &state, logger));
        let out = match session {
            Ok(s) => {
                *state.borrow_mut() = CallState {
                    input: job.input,
                    effects: Effects::default(),
                };
                let res = match job.func {
                    Func::Hook(hook) => s.call(
                        "__krateInvoke",
                        &[hook.to_owned(), module.options_json.clone()],
                    ),
                    Func::HookNames => s.call(
                        "__krateHookNames",
                        std::slice::from_ref(&module.options_json),
                    ),
                };
                let effects = std::mem::take(&mut state.borrow_mut().effects);
                match (res, &job.func) {
                    (Ok(json), Func::HookNames) => Ok(Called {
                        result: Some(json),
                        effects,
                    }),
                    (Ok(json), Func::Hook(_)) => {
                        envelope(&json).map(|result| Called { result, effects })
                    }
                    (Err(e), _) => {
                        // A runtime that failed outside the driver's own
                        // catch (a timeout, memory) is not reused.
                        sessions.remove(&job.module);
                        Err(e.to_string())
                    }
                }
            }
            Err(e) => Err(e.clone()),
        };
        let _ = job.reply.send(out);
    }
}

/// The driver's envelope: `{skip}`, `{error}` or `{result}`.
fn envelope(json: &str) -> Result<Option<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("decoding hook invocation result: {e}"))?;
    if v.get("skip").and_then(|s| s.as_bool()) == Some(true) {
        return Ok(None);
    }
    if let Some(e) = v.get("error").and_then(|e| e.as_str())
        && !e.is_empty()
    {
        return Err(e.to_owned());
    }
    Ok(Some(
        v.get("result")
            .map_or_else(|| "null".to_owned(), |r| r.to_string()),
    ))
}

fn open(
    module: &Module,
    root: &Path,
    staging: &Staging,
    env: &[(String, String)],
    state: &Rc<RefCell<CallState>>,
    logger: &Logger,
) -> Result<Session, String> {
    let spec = serde_json::to_string(&module.entry.to_string_lossy()).unwrap_or_default();
    let source = format!(
        "import * as __m from {spec};\nglobalThis.__kratePluginModule = __m;\n{DRIVER_JS}\nglobalThis.__krateEvalResult = true;\n"
    );
    let name = module.name.clone();
    let log = logger.clone();
    let opts = Options {
        source,
        resolve_dir: root.to_path_buf(),
        sourcefile: Some("__krate_plugin_entry.js".into()),
        env: env.iter().cloned().collect(),
        await_jobs: true,
        node_shims: true,
        console: Some(Arc::new(move |level, line| {
            let kind = match level {
                krate_jseval::ConsoleLevel::Log => LogKind::Info,
                _ => LogKind::Warn,
            };
            log(&name, kind, line)
        })),
        ..Default::default()
    };
    let (session, _) = Session::open(&opts, hosts(module, root, staging, state, logger))
        .map_err(|e| format!("loading plugin bundle: {e}"))?;
    Ok(session)
}

fn arg(args: &[String], i: usize, f: &str) -> Result<String, String> {
    args.get(i)
        .cloned()
        .ok_or_else(|| format!("krate.{f} requires {} argument(s)", i + 1))
}

fn hosts(
    module: &Module,
    root: &Path,
    staging: &Staging,
    state: &Rc<RefCell<CallState>>,
    logger: &Logger,
) -> Vec<(String, HostFn)> {
    let mut out: Vec<(String, HostFn)> = Vec::new();
    let st = state.clone();
    out.push((
        "_krate_hookInput".into(),
        Rc::new(move |_| Ok(Some(st.borrow().input.clone()))),
    ));
    let (r, stg) = (root.to_path_buf(), staging.clone());
    out.push((
        "_krate_resolveFile".into(),
        Rc::new(move |a| {
            let map = stg.lock().expect("plugin staging").clone();
            api::resolve_staged(&r, &arg(a, 0, "resolveFile")?, map.as_ref())
                .map(|p| Some(p.to_string_lossy().into_owned()))
        }),
    ));
    let (r, stg) = (root.to_path_buf(), staging.clone());
    out.push((
        "_krate_readFile".into(),
        Rc::new(move |a| {
            let map = stg.lock().expect("plugin staging").clone();
            let spec = arg(a, 0, "readFile")?;
            let p = api::resolve_staged(&r, &spec, map.as_ref())?;
            api::read_path(&p, &spec).map(Some)
        }),
    ));
    let st = state.clone();
    out.push((
        "_krate_emitFile".into(),
        Rc::new(move |a| {
            let (p, c) = (arg(a, 0, "emitFile")?, arg(a, 1, "emitFile")?);
            st.borrow_mut().effects.files.push((p, c));
            Ok(None)
        }),
    ));
    let r = root.to_path_buf();
    out.push((
        "_krate_writeFileToRoot".into(),
        Rc::new(move |a| {
            let (p, c) = (arg(a, 0, "writeFileToRoot")?, arg(a, 1, "writeFileToRoot")?);
            api::write_file_to_root(&r, &p, c.as_bytes()).map(|()| None)
        }),
    ));
    let inject = |st: Rc<RefCell<CallState>>, css: bool, f: &'static str| -> HostFn {
        Rc::new(move |a| {
            let v = arg(a, 0, f)?;
            let mut s = st.borrow_mut();
            if css {
                s.effects.css.push(v);
            } else {
                s.effects.head.push(v);
            }
            Ok(Some(
                serde_json::json!({
                    "headHTML": s.effects.head.concat(),
                    "rawCSS": s.effects.css.join("\n"),
                })
                .to_string(),
            ))
        })
    };
    out.push((
        "_krate_injectHead".into(),
        inject(state.clone(), false, "injectHead"),
    ));
    out.push((
        "_krate_injectCSS".into(),
        inject(state.clone(), true, "injectCSS"),
    ));
    for (name, kind) in [
        ("_krate_log", LogKind::Verbose),
        ("_krate_warn", LogKind::Warn),
    ] {
        let log = logger.clone();
        let plugin = module.name.clone();
        out.push((
            name.into(),
            Rc::new(move |a| {
                log(&plugin, kind, a.first().map_or("", String::as_str));
                Ok(None)
            }),
        ));
    }
    out
}
