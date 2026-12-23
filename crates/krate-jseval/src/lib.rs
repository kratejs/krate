//! Project configuration executes trusted code and may read shared files outside
//! the project. Config and module reads accept regular files up to 64 MiB.
//! A blocking system call can delay a timeout until the call returns.
//!
//! Embedded JavaScript/TypeScript evaluator, the Rust port of Go's
//! `internal/jseval` on top of `packages/native/jsruntime`.
//!
//! Unlike Go, nothing is bundled: the entry runs as a native ES module in
//! QuickJS (rquickjs). A custom resolver/loader resolves every import
//! (virtual files, Node built-ins, the caller's hook, `@krate/*`, then
//! oxc_resolver for paths and node_modules) and compiles each TS/TSX/JS file
//! with oxc on load. CommonJS files run through a synchronous require().
//! Before compiling, Krate tier decorators are blanked ([`tiers`]); a
//! TypeScript file takes experimentalDecorators and the class field options
//! of its nearest tsconfig, as esbuild applies them.
//!
//! Deferred (not ported in this stage): the Node/Bun worker pool, the
//! MarkerPackagesPlugin, Cloudflare shim imports, ApplyNodeESM, the esbuild
//! `Bundle` output API, the React default-namespace forwarding of
//! resolve.go, and the SourceTransform/External/Plugins options.

pub mod bytecode;
mod cache;
pub use cache::ModuleCache;
mod compile;
pub use compile::implicit_jsx_tags;
mod error;
mod host;
pub use host::read_regular;
mod resolve;
mod runtime;
pub mod tiers;
mod tsconfig;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub use error::{EvalError, ModuleMessage, ThrownError};
pub use resolve::{ResolveHook, resolve_krate_package};

/// The global the entry assigns its result to; `eval` returns its JSON.
pub const RESULT_GLOBAL: &str = "__krateEvalResult";
/// The global a script sets to a message when it catches its own failure;
/// `eval` turns a non-empty string into `EvalError::Thrown`.
pub const ERROR_GLOBAL: &str = "__krateEvalError";

/// Default QuickJS heap limit of one evaluation; `KRATE_JS_MEMORY_MB`
/// overrides it.
pub const DEFAULT_MEMORY_LIMIT: usize = 128 << 20;
/// Default wall-clock limit of one evaluation; `KRATE_JS_TIMEOUT` (a Go
/// duration such as "30s" or "2m") overrides it.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Severity of a console call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleLevel {
    Log,
    Warn,
    Error,
}

/// Receives console output. Without one, log lines go to stdout and warnings
/// and errors to stderr with Go's "WARN: "/"ERROR: " prefixes.
pub type ConsoleHook = Arc<dyn Fn(ConsoleLevel, &str) + Send + Sync>;

/// Configures `eval`.
#[derive(Clone, Default)]
pub struct Options {
    /// Entry module source (TS/TSX/JS, by the extension of `sourcefile`).
    pub source: String,
    /// Directory the entry lives in: its imports resolve from here, and
    /// process.cwd() and relative fs paths use it.
    pub resolve_dir: PathBuf,
    /// Entry file name in diagnostics (default "__krate_entry.ts"). It is
    /// joined to `resolve_dir`; its extension picks the entry's syntax.
    pub sourcefile: Option<String>,
    /// Exposed to the script as process.env.
    pub env: HashMap<String, String>,
    /// Runs pending jobs and timers after the entry evaluates, so a result
    /// assigned from a resolved Promise becomes visible.
    pub await_jobs: bool,
    /// Provides node:path, node:url, node:fs and node:os (and their bare
    /// names), process.cwd/argv/platform, Buffer and the global module
    /// object; other built-ins load a stub that throws a precise message.
    pub node_shims: bool,
    /// Compiles JSX with the automatic runtime from this package (for example
    /// "@krate/runtime/server"); the classic runtime otherwise.
    pub jsx_import_source: Option<String>,
    /// Absolute paths mapped to module source that does not exist on disk.
    /// Their own imports resolve relative to that path as if it were real.
    pub virtual_files: HashMap<PathBuf, String>,
    /// Consulted before the built-in resolution for every specifier.
    pub resolve_import: Option<ResolveHook>,
    /// Heap limit in bytes; `KRATE_JS_MEMORY_MB` or the default when unset.
    pub memory_limit: Option<usize>,
    /// Wall-clock limit; `KRATE_JS_TIMEOUT` or the default when unset.
    pub timeout: Option<Duration>,
    /// Receives console output.
    pub console: Option<ConsoleHook>,
    /// Resolved and compiled modules shared with other evaluations.
    pub modules: Option<ModuleCache>,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("resolve_dir", &self.resolve_dir)
            .field("sourcefile", &self.sourcefile)
            .field("await_jobs", &self.await_jobs)
            .field("node_shims", &self.node_shims)
            .field("jsx_import_source", &self.jsx_import_source)
            .field(
                "virtual_files",
                &self.virtual_files.keys().collect::<Vec<_>>(),
            )
            .field("resolve_import", &self.resolve_import.is_some())
            .finish_non_exhaustive()
    }
}

/// Evaluates the entry module in a fresh QuickJS runtime and returns the
/// JSON value assigned to `globalThis.__krateEvalResult`.
pub fn eval(opts: &Options) -> Result<serde_json::Value, EvalError> {
    let raw = eval_raw(opts)?;
    serde_json::from_str(&raw).map_err(|e| EvalError::Engine {
        message: format!("decoding {RESULT_GLOBAL}: {e}"),
    })
}

/// Like `eval`, returning the JSON text unparsed.
pub fn eval_raw(opts: &Options) -> Result<String, EvalError> {
    runtime::run(opts)
}

/// A host function a [`Session`] exposes as a global: it takes the string
/// arguments of the call and returns a string, nothing (undefined), or a
/// message the caller sees thrown as a TypeError.
pub type HostFn = Rc<dyn Fn(&[String]) -> Result<Option<String>, String>>;

/// A QuickJS runtime that stays loaded: the entry module is evaluated once
/// and global functions are then called many times (plugin hooks). It is
/// not `Send`; keep it on the thread that opened it. Every call gets the
/// full time limit.
pub struct Session {
    engine: runtime::Engine,
}

impl Session {
    /// Evaluates the entry with the host functions installed. Returns the
    /// session and the entry's result JSON.
    pub fn open(
        opts: &Options,
        hosts: Vec<(String, HostFn)>,
    ) -> Result<(Session, String), EvalError> {
        let engine = runtime::Engine::new(opts)?;
        let result = engine.evaluate(opts, |ctx| {
            for (name, f) in hosts {
                ctx.globals().set(
                    name.as_str(),
                    rquickjs::Function::new(
                        ctx.clone(),
                        move |ctx: rquickjs::Ctx<'_>, args: rquickjs::function::Rest<String>| {
                            f(&args.0).map_err(|m| rquickjs::Exception::throw_type(&ctx, &m))
                        },
                    )?,
                )?;
            }
            Ok(())
        })?;
        Ok((Session { engine }, result))
    }

    /// Calls the global function `func` with string arguments and returns
    /// its string result, awaiting a returned Promise.
    pub fn call(&self, func: &str, args: &[String]) -> Result<String, EvalError> {
        self.engine.call(func, args)
    }

    /// Runs `src` as a script in the session's global scope.
    pub fn exec(&self, src: &str) -> Result<(), EvalError> {
        self.engine.exec(src)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

/// The heap limit an evaluation uses: the option, else `KRATE_JS_MEMORY_MB`,
/// else the default.
pub(crate) fn memory_limit(opts: &Options) -> usize {
    if let Some(n) = opts.memory_limit {
        return n;
    }
    std::env::var("KRATE_JS_MEMORY_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .map_or(DEFAULT_MEMORY_LIMIT, |n| n << 20)
}

/// The wall-clock limit an evaluation uses.
pub(crate) fn timeout(opts: &Options) -> Result<Duration, EvalError> {
    if let Some(t) = opts.timeout {
        return Ok(t);
    }
    let raw = std::env::var("KRATE_JS_TIMEOUT").unwrap_or_default();
    parse_go_duration(raw.trim()).map(|d| d.filter(|v| !v.is_zero()).unwrap_or(DEFAULT_TIMEOUT))
}

/// Parses the Go duration forms KRATE_JS_TIMEOUT takes ("1h2m3.5s", "500ms").
fn parse_go_duration(s: &str) -> Result<Option<Duration>, EvalError> {
    duration_seconds(s)
        .map(|total| {
            Duration::try_from_secs_f64(total).map_err(|_| EvalError::Engine {
                message: "KRATE_JS_TIMEOUT is out of range".into(),
            })
        })
        .transpose()
}

fn duration_seconds(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let mut total = 0f64;
    let mut rest = s;
    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let n: f64 = rest[..num_end].parse().ok()?;
        rest = &rest[num_end..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let scale = match &rest[..unit_end] {
            "ns" => 1e-9,
            "us" | "\u{b5}s" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total += n * scale;
        rest = &rest[unit_end..];
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_durations() {
        assert!(parse_go_duration("999999999999999999999h").is_err());
        assert_eq!(
            parse_go_duration("30s").unwrap(),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            parse_go_duration("1m30s").unwrap(),
            Some(Duration::from_secs(90))
        );
        assert_eq!(
            parse_go_duration("250ms").unwrap(),
            Some(Duration::from_millis(250))
        );
        assert_eq!(parse_go_duration("10").unwrap(), None);
    }
}
