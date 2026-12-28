//! Server rendering of Preact islands at build time.
//!
//! Islands whose props are all known at build time are rendered once per
//! build in Node: their modules are bundled for Node with Preact and a
//! vendored preact-render-to-string, and one script renders every island
//! instance and writes the HTML by placeholder key to a result file. An
//! island that throws (a browser-only package, say) stays client-only with
//! a warning naming its error, and so do all of them when Node is missing,
//! the script fails or it runs past its deadline.
//!
//! Protocol: the result goes to a file named on the command line, never
//! to stdout, so whatever a package prints cannot corrupt it. The script
//! exits as soon as the file is written (a timer a package left running
//! cannot keep it alive), and the build kills it at the deadline
//! (`KRATE_ISLAND_SSR_TIMEOUT` seconds, 60 by default). Node runs in a
//! process group of its own (Unix; on Windows `taskkill /T` ends its
//! tree), and the whole group is killed when it exits or times out, so a
//! process a package spawned cannot outlive the render or hold the build
//! on its stderr pipe. Each render works in a directory of its own under
//! `.krate`, so concurrent builds of one project do not share files.
//!
//! Trust: the islands are the project's own components and the packages
//! it installed. Rendering them runs that code in Node with the user's
//! privileges, as running any of the project's build scripts would; it is
//! not sandboxed. The child gets a minimal environment (PATH and the
//! platform's temp and system directories, NODE_ENV=production): build
//! secrets in the parent's environment are not passed to it.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use krate_diag::{Diagnostic, Severity};

use crate::app::{AppConfig, CompiledPage, preact_alias, write_file};
use crate::bundler::{BundleRequest, Bundler, EntryPoint, FileKind, Platform};
use crate::tiers::Tier;

/// preact-render-to-string 6.8.2 (MIT), the same copy the Go compiler
/// vendors; see assets/preact-render-to-string.LICENSE.
pub(crate) const RENDER_TO_STRING: &str = include_str!("../assets/preact-render-to-string.js");

pub(crate) fn warning(msg: impl Into<String>) -> Diagnostic {
    Diagnostic::error(msg)
        .with_code("KR8008")
        .with_severity(Severity::Warning)
}

/// The `useId` mask of a Preact island use (`root.__m`, Preact's
/// `_mask`): Preact numbers ids from `P0-0` in every root, so islands
/// would repeat each other's ids. The island id and the use's ordinal
/// make them unique on the page; the host names it
/// ([`preact_id_mask_attr`]) and island-preact.js gives the hydrating
/// root the same mask.
pub fn preact_id_mask(page: &CompiledPage, u: &crate::app::IslandUse) -> String {
    let prefix = crate::react_ssr::id_prefix(page, u);
    prefix.strip_suffix('-').unwrap_or(&prefix).to_owned()
}

/// The host attribute for [`preact_id_mask`]: none for the first use of
/// an island, whose mask the client derives from `data-island`.
pub fn preact_id_mask_attr(page: &CompiledPage, u: &crate::app::IslandUse) -> Option<String> {
    let mask = preact_id_mask(page, u);
    (mask != format!("{}-0", u.island.id)).then_some(mask)
}

// The browser's StyleTransform imports implicit JSX tags from the island
// shim. Apply the same binding in project modules during Preact prerender.
// Packages may supply their own JSX globals and must stay untouched.
struct IslandTags {
    compiler: std::sync::Arc<crate::client::ClientCompiler>,
    /// Whether the island shim provides the built-in tags.
    tags: bool,
}

impl crate::bundler::SourceTransform for IslandTags {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        if crate::client::is_asset(path) {
            return Some(self.compiler.asset_module(path));
        }
        // A CSS module is its class names, any other stylesheet nothing.
        if path.ends_with(".css") {
            let sheet = self.compiler.stylesheet(path)?;
            return Some(Ok(crate::client::stylesheet_module(&sheet)));
        }
        if !self.tags
            || !krate_ir::modules::is_source_path(path)
            || krate_frontend::resolve::in_node_modules(path)
        {
            return None;
        }
        crate::client::with_builtin_imports(path, source).map(Ok)
    }
}

/// Renders the Preact islands of the pages; HTML by placeholder key.
pub fn render_islands(
    cfg: &AppConfig,
    pages: &[CompiledPage],
    bundler: &dyn Bundler,
    tiers: &std::sync::Arc<crate::tiers::TierAnalyzer>,
    compiler: &std::sync::Arc<crate::client::ClientCompiler>,
) -> Result<IslandHtml, Vec<Diagnostic>> {
    // The islands of a page are listed outermost first.
    let jobs: Vec<_> = pages
        .iter()
        .flat_map(|page| page.islands.iter().map(move |u| (page, u)))
        .filter(|(_, u)| u.island.tier == Tier::Preact && !u.key.is_empty())
        .filter_map(|(page, u)| {
            u.props.as_ref().map(|p| {
                (
                    u,
                    p,
                    preact_id_mask(page, u),
                    crate::app::prerender_nav(&page.page),
                )
            })
        })
        .collect();
    if jobs.is_empty() {
        return Ok(IslandHtml::default());
    }
    let mut req = BundleRequest::new(Platform::Node, &cfg.root);
    crate::actions::add_proxies(&mut req, cfg);
    req.resolve_hook = Some(std::sync::Arc::new(crate::server_islands::ServerResolver(
        tiers.clone(),
    )));
    req.minify = false;
    req.alias = preact_alias();
    req.virtual_modules
        .extend(crate::app::preact_compat_modules(&cfg.runtime_dist));
    let shim = crate::app::island_runtime_modules(cfg);
    req.transform = Some(std::sync::Arc::new(IslandTags {
        compiler: compiler.clone(),
        tags: !shim.is_empty(),
    }));
    crate::client::locate_sources(&mut req, tiers);
    if !shim.is_empty() {
        req.alias
            .push(("@krate/runtime$".into(), crate::app::ISLAND_RUNTIME.into()));
        req.virtual_modules.extend(shim);
    }
    req.jsx_import_source = Some("preact".into());
    req.define = vec![("process.env.NODE_ENV".into(), "\"production\"".into())];
    req.virtual_modules
        .insert("preact-render-to-string".into(), RENDER_TO_STRING.into());
    req.virtual_modules.insert(
        crate::app::PREACT_ACTION_FORMS.into(),
        include_str!("js/preact-action-forms.js").into(),
    );
    req.virtual_modules.insert(
        crate::context_keys::SPECIFIER.into(),
        crate::context_keys::SOURCE.into(),
    );
    req.virtual_modules.insert(
        crate::server_islands::PREACT_SSR.into(),
        crate::server_islands::PREACT_SSR_JS.into(),
    );
    let mut driver = format!(
        "import {{ renderMasked }} from {:?};\n",
        crate::server_islands::PREACT_SSR
    );
    let mut ids: Vec<&str> = Vec::new();
    for (u, _, _, _) in &jobs {
        if !ids.contains(&u.island.id.as_str()) {
            ids.push(&u.island.id);
            let m = format!("krate:island/{}.tsx", u.island.id);
            req.virtual_modules
                .insert(m.clone(), u.island.source.clone());
            driver.push_str(&format!("import I_{} from {m:?};\n", u.island.id));
        }
    }
    driver.push_str("const jobs = [\n");
    for (u, props, mask, nav) in &jobs {
        driver.push_str(&format!(
            "  [{:?}, () => I_{}, () => ({props}), {mask:?}, {}, {}],\n",
            u.key,
            u.island.id,
            nav.as_deref().unwrap_or("undefined"),
            serde_json::to_string(&u.within).unwrap_or_default()
        ));
    }
    driver.push_str(
        "];\nconst out = {};\nconst scopes = {};\nfor (const [key, C, props, mask, nav, within] of jobs) {\n  const outer = within ? scopes[within[0]]?.[within[1]] : null;\n  if (within && !outer) continue;\n  globalThis.__KRATE_PRERENDER__ = nav;\n  try {\n    const r = renderMasked(C(), props(), mask, outer);\n    out[key] = { html: r.html };\n    scopes[key] = r.scopes;\n  } catch (e) { out[key] = { error: String(e && e.message || e) }; }\n}\nconst { writeFileSync } = await import(\"node:fs\");\nwriteFileSync(process.argv[2], JSON.stringify(out));\nprocess.exit(0);\n",
    );
    req.virtual_modules
        .insert("krate:island-ssr".into(), driver);
    req.entries = vec![EntryPoint {
        name: "island-ssr".into(),
        module: "krate:island-ssr".into(),
    }];
    req.entry_names = "[name].mjs".into();
    req.chunk_names = "[name]-[hash].mjs".into();
    let out = match crate::app::bundle_in_session(cfg, "island-ssr", &req, bundler) {
        Ok(o) => o,
        Err(e) => {
            let mut w = vec![warning(
                "Preact islands are rendered in the browser only: their server bundle failed",
            )];
            w.extend(e.into_iter().map(|d| d.with_severity(Severity::Warning)));
            return Err(w);
        }
    };
    let run = || run_islands(cfg, &out);
    let map = match &cfg.session {
        Some(session) => session.render(&out, run)?,
        None => run()?,
    };
    let mut html = BTreeMap::new();
    let mut warnings = Vec::new();
    for (key, r) in map {
        match (r.html, r.error) {
            (Some(h), _) => {
                html.insert(key, h);
            }
            (None, err) => {
                let (id, module) = jobs
                    .iter()
                    .find(|(u, _, _, _)| u.key == key)
                    .map(|(u, _, _, _)| (u.island.id.as_str(), u.island.module.as_str()))
                    .unwrap_or(("", ""));
                warnings.push(
                    warning(format!(
                        "island {id} is rendered in the browser only: it threw on the server ({})",
                        err.unwrap_or_else(|| "unknown error".into())
                    ))
                    .with_span(module, 0, 0),
                );
            }
        }
    }
    Ok(IslandHtml { html, warnings })
}

/// Runs the script of `out` in Node; its results by placeholder key.
fn run_islands(
    cfg: &AppConfig,
    out: &crate::bundler::BundleOutput,
) -> Result<BTreeMap<String, IslandResult>, Vec<Diagnostic>> {
    let dir_guard =
        work_dir(&cfg.root).map_err(|e| vec![warning(format!("island server render: {e}"))])?;
    let dir = dir_guard.path().to_path_buf();
    let mut entry = None;
    for f in &out.files {
        write_file(&dir.join(&f.path), &f.contents)?;
        if matches!(f.kind, FileKind::Entry { .. }) {
            entry = Some(dir.join(&f.path));
        }
    }
    let Some(entry) = entry else {
        return Err(vec![warning("the island server bundle has no entry")]);
    };
    let result_file = dir.join("result.json");
    let run = run_node(&entry, &result_file, &cfg.root, deadline());
    let result = std::fs::read(&result_file);
    drop(dir_guard);
    if let Err(msg) = run {
        return Err(vec![warning(format!(
            "Preact islands are rendered in the browser only: {msg}"
        ))]);
    }
    let result = result.map_err(|e| {
        vec![warning(format!(
            "Preact islands are rendered in the browser only: no result ({e})"
        ))]
    })?;
    serde_json::from_slice(&result).map_err(|e| vec![warning(format!("island server render: {e}"))])
}

/// A directory of this render's own under `<root>/.krate`, removed when
/// dropped: concurrent builds of one project never share it.
pub(crate) fn work_dir(root: &std::path::Path) -> std::io::Result<tempfile::TempDir> {
    let work = root.join(".krate");
    std::fs::create_dir_all(&work)?;
    tempfile::Builder::new()
        .prefix("island-ssr-")
        .tempdir_in(&work)
}

/// Rendered islands by placeholder key, and a warning for each island that
/// could not be rendered.
#[derive(Debug, Default)]
pub struct IslandHtml {
    pub html: BTreeMap<String, String>,
    pub warnings: Vec<Diagnostic>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct IslandResult {
    pub(crate) html: Option<String>,
    pub(crate) error: Option<String>,
}

/// How long the render may take.
pub(crate) fn deadline() -> Duration {
    let secs = std::env::var("KRATE_ISLAND_SSR_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(60);
    Duration::from_secs(secs)
}

/// The environment the render runs with: enough for Node to start and
/// find its temp directory, nothing else.
const PASSED_ENV: &[&str] = &[
    "PATH",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "TEMP",
    "TMP",
    "TMPDIR",
];

/// Runs `node script out`, killing it (and everything it started) at the
/// deadline. stdout and stdin are not used; the first stderr line
/// explains a failure.
pub(crate) fn run_node(
    script: &std::path::Path,
    out: &std::path::Path,
    cwd: &std::path::Path,
    limit: Duration,
) -> Result<(), String> {
    let mut cmd = Command::new("node");
    cmd.arg(script).arg(out);
    run_bounded(cmd, cwd, limit)
}

/// Runs a command in its own process group with a minimal environment,
/// kills the group when the command exits or at the deadline, and waits
/// for its stderr a bounded time.
pub(crate) fn run_bounded(
    cmd: Command,
    cwd: &std::path::Path,
    limit: Duration,
) -> Result<(), String> {
    run_bounded_env(cmd, cwd, limit, &BTreeMap::new())
}

/// [`run_bounded`] with `env` added to the minimal environment (the
/// project's `process.env` for build-time module evaluation).
pub(crate) fn run_bounded_env(
    mut cmd: Command,
    cwd: &std::path::Path,
    limit: Duration,
    env: &BTreeMap<String, String>,
) -> Result<(), String> {
    cmd.current_dir(cwd)
        .env_clear()
        .env("NODE_ENV", "production")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for k in PASSED_ENV {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.envs(env);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| format!("node: {e}"))?;
    // stderr is read on a thread so a chatty child cannot block on a full
    // pipe while the build waits for it. A process the child started may
    // keep the pipe open, so the build never joins the thread: it takes
    // what arrived within a bounded wait.
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = stderr {
            let _ = std::io::Read::read_to_string(&mut e, &mut s);
        }
        let _ = tx.send(s);
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if start.elapsed() >= limit => {
                break Err(format!(
                    "the island render did not finish in {}s and was stopped",
                    limit.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => break Err(format!("node: {e}")),
        }
    };
    kill_tree(&mut child);
    let err = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    match status? {
        st if st.success() => Ok(()),
        _ => Err(err
            .lines()
            .find(|line| line.starts_with("Error ") || line.starts_with("Error:"))
            .or_else(|| err.lines().next())
            .unwrap_or("node failed")
            .to_owned()),
    }
}

/// Kills a child and every process in its group (Unix) or tree (Windows).
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> bool {
        let found = Command::new("node")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if !found && std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
            panic!("KRATE_REQUIRE_E2E=1: node is not installed");
        }
        found
    }

    #[test]
    fn each_render_has_its_own_directory() {
        let root = tempfile::tempdir().unwrap();
        let a = work_dir(root.path()).unwrap();
        let b = work_dir(root.path()).unwrap();
        assert_ne!(a.path(), b.path());
        assert!(a.path().starts_with(root.path().join(".krate")));
        let (pa, pb) = (a.path().to_path_buf(), b.path().to_path_buf());
        drop(a);
        assert!(!pa.exists() && pb.exists());
    }

    /// A grandchild that holds stderr (and outlives node) cannot keep the
    /// build waiting: the group is killed at the deadline or when node
    /// exits, and stderr is read for a bounded time.
    #[test]
    fn a_sleeping_grandchild_cannot_hang_the_render() {
        if !node() {
            eprintln!("skipped: node is not installed");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // The script that exits has long to do it (a busy machine starts node
        // slowly), but less than the grandchild sleeps.
        for (name, tail, want_ok, limit) in [
            ("hangs.mjs", "setInterval(() => {}, 1000);", false, 2),
            ("exits.mjs", "process.exit(0);", true, 300),
        ] {
            let script = dir.path().join(name);
            std::fs::write(
                &script,
                format!(
                    "import {{ spawn }} from 'node:child_process';\nspawn(process.execPath, ['-e', 'setTimeout(() => {{}}, 1200000)'], {{ stdio: ['ignore', 'ignore', 'inherit'] }});\n{tail}\n"
                ),
            )
            .unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let (s, d) = (script.clone(), dir.path().to_path_buf());
            std::thread::spawn(move || {
                let _ = tx.send(run_node(
                    &s,
                    &d.join("out.json"),
                    &d,
                    Duration::from_secs(limit),
                ));
            });
            let r = rx
                .recv_timeout(Duration::from_secs(600))
                .unwrap_or_else(|_| panic!("{name}: the render hung"));
            assert_eq!(r.is_ok(), want_ok, "{name}: {r:?}");
        }
    }
}
