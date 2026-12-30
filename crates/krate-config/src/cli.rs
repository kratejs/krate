//! The `krate config` command: Go's runConfig and the config loading of
//! cmd/krate (loadConfig, loadProjectEnv, formatConfigError). It returns the
//! output instead of printing it, so tests can run it in process.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::{Config, ConfigError, Environ, LoadOptions, load_with, paths};

const C_RESET: &str = "\x1b[0m";
const C_RED: &str = "\x1b[31m";
const C_YELLOW: &str = "\x1b[33m";

/// The flags of every command. Go accepts each flag for all commands and
/// rejects the ones it does not know, and so does [`parse_flags`].
#[derive(Debug, Default, Clone)]
pub struct Flags {
    pub config_path: String,
    pub mode: String,
    pub schema: bool,
    pub out_dir: String,
    pub sourcemap: bool,
    pub no_dce: bool,
    pub precompress: bool,
    pub open: bool,
    pub watch: bool,
    pub verbose: bool,
    pub profile: bool,
    pub cpu_profile: String,
    pub mem_profile: String,
    /// Plain output: no progress tree, no redrawn lines, no keys.
    pub simple: bool,
    /// `krate build --table`: print the size of every route.
    pub table: bool,
    /// `--keep-going` and `--replace-out-dir` (`krate build`).
    pub keep_going: bool,
    pub replace_out_dir: bool,
    pub static_only: bool,
    pub target: String,
    pub json: bool,
    pub http: bool,
    pub apply: bool,
    pub verify: bool,
    pub force: bool,
    pub no_update_package: bool,
    pub report: String,
    pub backup_dir: String,
    pub install: bool,
    pub diff: bool,
    pub offline: bool,
    pub skip_libs: bool,
    pub latest: bool,
    pub clean: bool,
    pub serve_check: bool,
    pub probe_paths: Vec<String>,
    pub browser_check: bool,
    pub responsive: bool,
    pub compare_origin: String,
    pub visual_threshold: Option<u8>,
    pub generate_content: bool,
    /// `--port`, checked to be 0 (any free one) to 65535.
    pub port: Option<u16>,
    pub host: String,
    pub token: String,
    pub roots: Vec<String>,
    pub allow_tasks: Vec<String>,
    pub tools: String,
    pub client: String,
    pub no_build: bool,
    /// `krate clean --dist`, `--cache` and `--all`.
    pub dist: bool,
    pub cache: bool,
    pub all: bool,
    pub global: bool,
    pub dry_run: bool,
    pub fix: bool,
    pub qr: bool,
    pub repl: bool,
    /// `krate dev --eager` and `--warm`.
    pub eager: bool,
    pub warm: bool,
    pub native: NativeFlags,
}

/// The flags that only `krate native` has a use for.
#[derive(Debug, Default, Clone)]
pub struct NativeFlags {
    /// `--out`, the directory of the output.
    pub out: String,
    pub shell: String,
    /// `--renderer` and `--window`, which beat the config.
    pub renderer: String,
    pub renderer_window: String,
    pub layout: String,
    /// Every `--target`, which a release can have several of.
    pub targets: Vec<String>,
    pub release: bool,
    /// Packages what was built.
    pub package: bool,
    /// One app for both processors of Macs.
    pub universal: bool,
    pub formats: Vec<String>,
    pub update_base_url: String,
    pub sign: bool,
    pub notarize: bool,
    pub identity: String,
    pub installer_identity: String,
    pub entitlements: String,
    pub pfx: String,
    pub thumbprint: String,
    pub timestamp_url: String,
    pub gpg_key: String,
    pub keychain_profile: String,
    pub key_out: String,
    pub notes: String,
    pub delta_from: Vec<String>,
    pub delta_count: usize,
    pub channel: String,
    pub rollout: String,
    pub rollout_start: String,
    pub rollout_ramp: String,
    pub min_version: String,
    pub critical: bool,
    pub uncritical: bool,
    pub halt: bool,
    pub feeds: Vec<String>,
    /// The flags of `patch` by their names, without `--patch-`.
    pub patch: BTreeMap<String, String>,
    /// `init --go`.
    pub go: bool,
    pub rust: bool,
    pub browser: bool,
    pub debug_go: bool,
    pub debug_addr: String,
    pub debug_config: String,
    pub debug_host: bool,
    /// Commands of the inspector are read from the terminal.
    pub inspector: bool,
    pub grep: String,
    pub workers: String,
    pub list: bool,
    pub memory: bool,
    pub idle: String,
    pub scriptc: bool,
    pub scriptc_fail_on: String,
}

/// Flags that take a value (`--flag value` or `--flag=value`), as in Go.
const VALUED_FLAGS: &[&str] = &[
    "--config",
    "--out-dir",
    "--target",
    "--mode",
    "--probe",
    "--compare-origin",
    "--visual-threshold",
    "--report",
    "--backup-dir",
    "--backup",
    "--token",
    "--root",
    "--allow-tasks",
    "--tools",
    "--client",
    "--cpuprofile",
    "--memprofile",
    "--host",
    "--port",
    "--out",
    "--shell",
    "--renderer",
    "--window",
    "--layout",
    "--format",
    "--arch",
    "--update-base-url",
    "--identity",
    "--installer-identity",
    "--entitlements",
    "--pfx",
    "--thumbprint",
    "--timestamp-url",
    "--gpg-key",
    "--keychain-profile",
    "--key-out",
    "--notes",
    "--delta-from",
    "--delta-count",
    "--channel",
    "--rollout",
    "--rollout-start",
    "--rollout-ramp-hours",
    "--min-version",
    "--feed",
    "--patch-old",
    "--patch-new",
    "--patch-kind",
    "--patch-from",
    "--patch-to",
    "--patch-app-id",
    "--patch-target",
    "--patch-exe",
    "--patch-out",
    "--patch-url",
    "--scriptc-fail-on",
    "--idle",
    "--grep",
    "--workers",
    "--debug-addr",
    "--debug-config",
];

/// Flags that do nothing: accepted everywhere, as in Go.
const OTHER_FLAGS: &[&str] = &["--no-summary", "--update-package"];

/// A `--port` or `PORT` value (Go's parsePortValue).
pub fn parse_port(source: &str, v: &str) -> Result<u16, String> {
    match v.trim().parse::<u32>() {
        Ok(n) if n <= 65535 => Ok(n as u16),
        _ => Err(format!(
            "invalid {source} {v:?}: expected an integer between 0 and 65535"
        )),
    }
}

/// The non-empty items of a comma list.
fn comma_list(v: &str) -> impl Iterator<Item = String> + '_ {
    v.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

/// Parses the CLI arguments like Go's parseFlagsChecked. Err carries the
/// stderr text.
pub fn parse_flags(args: &[String]) -> Result<(Flags, Vec<String>), String> {
    let mut flags = Flags::default();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (a.as_str(), None),
        };
        if VALUED_FLAGS.contains(&name) {
            let val = match inline {
                Some(v) => v.to_string(),
                None => {
                    if i + 1 >= args.len() {
                        return Err(format!("{C_RED}Error:{C_RESET} {name} requires a value\n"));
                    }
                    i += 1;
                    args[i].clone()
                }
            };
            let fail = |m: String| format!("{C_RED}Error:{C_RESET} {m}\n");
            match name {
                "--config" => flags.config_path = val,
                "--mode" => flags.mode = val,
                "--out-dir" => flags.out_dir = val,
                "--target" => {
                    flags.native.targets.extend(comma_list(&val));
                    flags.target = val;
                }
                "--compare-origin" => {
                    let Some((host, port)) = val
                        .strip_prefix("http://")
                        .and_then(|s| s.trim_end_matches('/').rsplit_once(':'))
                    else {
                        return Err(fail(
                            "--compare-origin expects http://127.0.0.1:PORT".into(),
                        ));
                    };
                    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]")
                        || !port.bytes().all(|b| b.is_ascii_digit())
                        || !matches!(port.parse::<u16>(), Ok(1..))
                    {
                        return Err(fail(
                            "--compare-origin requires an HTTP loopback origin with a port".into(),
                        ));
                    }
                    flags.compare_origin = format!("http://{host}:{port}");
                    flags.browser_check = true;
                    flags.serve_check = true;
                }
                "--visual-threshold" => {
                    flags.visual_threshold = Some(
                        val.parse::<u8>()
                            .ok()
                            .filter(|n| *n <= 100)
                            .ok_or_else(|| {
                                fail("--visual-threshold expects a percentage from 0 to 100".into())
                            })?,
                    );
                }
                "--probe" => {
                    if !val.starts_with('/')
                        || val.starts_with("//")
                        || val.contains(['#', '\\', '[', ']', '*'])
                        || val.chars().any(|c| c.is_control() || c.is_whitespace())
                    {
                        return Err(
                            "--probe requires a concrete local path such as /posts/hello".into(),
                        );
                    }
                    flags.serve_check = true;
                    flags.probe_paths.push(val);
                }
                "--report" => flags.report = val,
                "--backup-dir" | "--backup" => flags.backup_dir = val,
                "--token" => flags.token = val,
                "--root" => flags.roots.push(val),
                "--allow-tasks" => flags.allow_tasks.extend(comma_list(&val)),
                "--tools" if val == "core" || val == "all" => flags.tools = val,
                "--tools" => {
                    return Err(fail(format!("--tools must be core or all, got {val:?}")));
                }
                "--client" => flags.client = val,
                "--cpuprofile" => flags.cpu_profile = val,
                "--memprofile" => flags.mem_profile = val,
                "--host" => flags.host = val,
                "--port" => flags.port = Some(parse_port("--port", &val).map_err(fail)?),
                "--out" => flags.native.out = val,
                "--shell" => flags.native.shell = val,
                "--renderer" => flags.native.renderer = val,
                "--window" => flags.native.renderer_window = val,
                "--layout" if val == "shell" || val == "executable" => flags.native.layout = val,
                "--layout" => {
                    return Err(fail(format!(
                        "--layout must be shell or executable, got {val:?}"
                    )));
                }
                "--arch" if val == "universal" => flags.native.universal = true,
                "--arch" => {
                    return Err(fail(format!(
                        "--arch must be universal, got {val:?}; --target names one processor"
                    )));
                }
                "--format" => flags.native.formats.extend(comma_list(&val)),
                "--update-base-url" => flags.native.update_base_url = val,
                "--identity" => flags.native.identity = val,
                "--installer-identity" => flags.native.installer_identity = val,
                "--entitlements" => flags.native.entitlements = val,
                "--pfx" => flags.native.pfx = val,
                "--thumbprint" => flags.native.thumbprint = val,
                "--timestamp-url" => flags.native.timestamp_url = val,
                "--gpg-key" => flags.native.gpg_key = val,
                "--keychain-profile" => flags.native.keychain_profile = val,
                "--key-out" => flags.native.key_out = val,
                "--notes" => flags.native.notes = val,
                "--delta-from" => flags.native.delta_from.extend(comma_list(&val)),
                "--delta-count" => match val.parse() {
                    Ok(n) if n > 0 => flags.native.delta_count = n,
                    _ => {
                        return Err(fail(format!(
                            "--delta-count needs a positive number, got {val:?}"
                        )));
                    }
                },
                "--channel" => flags.native.channel = val,
                "--rollout" => flags.native.rollout = val,
                "--rollout-start" => flags.native.rollout_start = val,
                "--rollout-ramp-hours" => flags.native.rollout_ramp = val,
                "--min-version" => flags.native.min_version = val,
                "--feed" => flags.native.feeds.extend(comma_list(&val)),
                name if name.starts_with("--patch-") => {
                    let name = name.trim_start_matches("--patch-").to_owned();
                    flags.native.patch.insert(name, val);
                }
                "--debug-addr" => flags.native.debug_addr = val,
                "--debug-config" => flags.native.debug_config = val,
                "--grep" => flags.native.grep = val,
                "--workers" => flags.native.workers = val,
                "--idle" => flags.native.idle = val,
                "--scriptc-fail-on" => flags.native.scriptc_fail_on = val,
                _ => {}
            }
            i += 1;
            continue;
        }
        match a.as_str() {
            "--schema" => flags.schema = true,
            "--sourcemap" => flags.sourcemap = true,
            "--no-dce" => flags.no_dce = true,
            "--precompress" => flags.precompress = true,
            "--open" => flags.open = true,
            "--watch" => flags.watch = true,
            "--verbose" => flags.verbose = true,
            "--profile" => flags.profile = true,
            "--simple" => flags.simple = true,
            "--table" => flags.table = true,
            "--keep-going" => flags.keep_going = true,
            "--replace-out-dir" => flags.replace_out_dir = true,
            "--static-only" => flags.static_only = true,
            "--json" => flags.json = true,
            "--http" => flags.http = true,
            "--apply" => flags.apply = true,
            "--verify" => flags.verify = true,
            "--force" => flags.force = true,
            "--no-update-package" => flags.no_update_package = true,
            "--install" => flags.install = true,
            "--diff" => flags.diff = true,
            "--offline" => flags.offline = true,
            "--skip-libs" => flags.skip_libs = true,
            "--latest" => flags.latest = true,
            "--clean" => flags.clean = true,
            "--serve-check" => flags.serve_check = true,
            "--responsive" => {
                flags.responsive = true;
                flags.browser_check = true;
                flags.serve_check = true;
            }
            "--browser-check" => {
                flags.browser_check = true;
                flags.serve_check = true;
            }
            "--generate-content" => flags.generate_content = true,
            "--no-build" => flags.no_build = true,
            "--dist" => flags.dist = true,
            "--cache" => flags.cache = true,
            "--all" => flags.all = true,
            "--dry-run" => flags.dry_run = true,
            "--fix" => flags.fix = true,
            "--qr" => flags.qr = true,
            "--repl" => flags.repl = true,
            "--eager" => flags.eager = true,
            "--warm" => flags.warm = true,
            "--release" => flags.native.release = true,
            "--package" => flags.native.package = true,
            "--sign" => flags.native.sign = true,
            "--notarize" => flags.native.notarize = true,
            "--critical" => flags.native.critical = true,
            "--uncritical" => flags.native.uncritical = true,
            "--halt" => flags.native.halt = true,
            "--go" => flags.native.go = true,
            "--rust" => flags.native.rust = true,
            "--browser" => flags.native.browser = true,
            "--debug-go" => flags.native.debug_go = true,
            "--debug-host" => flags.native.debug_host = true,
            "--inspector" => flags.native.inspector = true,
            "--list" => flags.native.list = true,
            "--memory" => flags.native.memory = true,
            "--scriptc" => flags.native.scriptc = true,
            "--global" | "-g" => flags.global = true,
            "--help" | "-h" | "--version" | "-v" => rest.push(a.clone()),
            s if OTHER_FLAGS.contains(&s) => {}
            s if s.starts_with('-') => {
                return Err(format!("{C_RED}Unknown flag:{C_RESET} {s}\n"));
            }
            _ => rest.push(a.clone()),
        }
        i += 1;
    }
    if flags.visual_threshold.is_some() && flags.compare_origin.is_empty() {
        return Err("--visual-threshold requires --compare-origin".into());
    }
    Ok((flags, rest))
}

/// Go's checkProjectDir.
fn check_project_dir(root: &str) -> Result<(), String> {
    match std::fs::metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "project directory {root} does not exist (check the path; `krate init` creates a new project)"
        )),
        Err(e) => Err(format!(
            "cannot read project directory {root}: {}",
            crate::load::go_io_error("stat", root, &e)
        )),
        Ok(m) if !m.is_dir() => Err(format!("project path {root} is not a directory")),
        Ok(_) => Ok(()),
    }
}

/// Go's formatConfigError.
fn format_config_error(err: &ConfigError) -> String {
    if let Some(d) = &err.diagnostic
        && d.line > 0
    {
        return format!(
            "\n{}",
            krate_diag::format_diagnostics(std::slice::from_ref(d))
        );
    }
    err.message.clone()
}

enum LoadFail {
    Config(ConfigError),
    Env(String),
}

/// Go's loadConfig for the `config` command.
fn load_config(
    inv: &Invocation,
    flags: &Flags,
    args: &[String],
    stderr: &mut String,
) -> Result<(String, Config), LoadFail> {
    let arg = args.get(1).map_or(".", String::as_str);
    let root = paths::abs_from(&inv.cwd, arg);
    check_project_dir(&root).map_err(|e| LoadFail::Config(ConfigError::msg(e)))?;
    // Match the physical module identities returned by the resolver before
    // resolving config paths.
    let root = krate_diag::paths::canonicalize(&root)
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or(root);
    let command = args.first().cloned().unwrap_or_default();
    let default_mode = if command == "dev" {
        "development"
    } else {
        "production"
    };
    let mut env = Environ {
        shell: inv.env.clone(),
        ..Default::default()
    };
    if !flags.mode.is_empty() {
        env.set_shell("KRATE_ENV", &flags.mode);
    }
    let files = load_project_env(&mut env, &root, default_mode)?;
    let mode = env.mode(default_mode);
    let mut opts = LoadOptions {
        config_path: flags.config_path.clone(),
        command,
        mode,
        env: env.merge(&files),
        cwd: inv.cwd.clone(),
    };
    let (r, mut warnings) = load_with(&root, &opts);
    let mut cfg = r.map_err(LoadFail::Config)?;
    if !cfg.env_dir.is_empty() {
        let is_dir = std::fs::metadata(&cfg.env_dir).is_ok_and(|m| m.is_dir());
        if !is_dir {
            return Err(LoadFail::Config(ConfigError::msg(format!(
                "invalid config: envDir {} is not a directory",
                cfg.env_dir
            ))));
        }
        env.dir = Some(cfg.env_dir.clone());
        let files = load_project_env(&mut env, &root, default_mode)?;
        opts.env = env.merge(&files);
        let (r, w) = load_with(&root, &opts);
        cfg = r.map_err(LoadFail::Config)?;
        warnings = w;
    }
    for w in &warnings {
        let _ = writeln!(stderr, "  {C_YELLOW}! config:{C_RESET} {w}");
    }
    // Validate `checks` up front so a bad failOn fails every command.
    if !cfg.checks.is_nil()
        && let Err(e) = crate::checks::from_map(cfg.checks.0.as_ref(), &root, None)
    {
        return Err(LoadFail::Config(ConfigError::msg(format!(
            "invalid config: {e}"
        ))));
    }
    for w in crate::plugin_warnings::config_warnings(&cfg) {
        let _ = writeln!(stderr, "  {C_YELLOW}! config:{C_RESET} {w}");
    }
    cfg.resolve(&root);
    if !flags.out_dir.is_empty() {
        cfg.out_dir = if paths::is_abs(&flags.out_dir) {
            flags.out_dir.clone()
        } else {
            paths::join2(&root, &flags.out_dir)
        };
    }
    if flags.open {
        cfg.dev_server.open = true;
    }
    if flags.sourcemap {
        cfg.sourcemap = true;
    }
    if flags.no_dce {
        cfg.dce.css = Some(false);
        cfg.dce.js = Some(false);
    }
    if flags.precompress {
        cfg.compress.brotli = Some(true);
        cfg.compress.gzip = Some(true);
    }
    Ok((root, cfg))
}

/// Go's loadProjectEnv.
fn load_project_env(
    env: &mut Environ,
    root: &str,
    default_mode: &str,
) -> Result<BTreeMap<String, String>, LoadFail> {
    let mode = env.mode(default_mode);
    env.load(root, &mode).map_err(LoadFail::Env)
}

const USAGE: &str = "Usage: krate config [dir] [--mode <mode>] [--config <path>] [--schema]\n\nPrint the fully resolved configuration as JSON (--schema prints a JSON Schema).\n";

/// One run of the command: arguments (after the program name), working
/// directory and shell environment.
#[derive(Debug, Clone, Default)]
pub struct Invocation {
    pub args: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

impl Invocation {
    /// The arguments with this process's working directory and environment.
    pub fn from_process(args: Vec<String>) -> Self {
        Invocation {
            args,
            cwd: paths::getwd(),
            env: Environ::from_process().shell,
        }
    }
}

/// What the command printed and its exit code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// Runs `krate config` (args start with "config").
pub fn run_config(inv: &Invocation) -> Output {
    let mut out = Output::default();
    let (flags, args) = match parse_flags(&inv.args) {
        Ok(v) => v,
        Err(msg) => {
            out.stderr = msg;
            out.code = 1;
            return out;
        }
    };
    if args.len() >= 2 && (args[1] == "--help" || args[1] == "-h") {
        out.stdout = USAGE.to_string();
        return out;
    }
    if flags.schema {
        out.stdout = format!("{}\n", crate::schema_json());
        return out;
    }
    match load_config(inv, &flags, &args, &mut out.stderr) {
        Ok((_, cfg)) => {
            out.stdout = format!("{}\n", cfg.to_json());
        }
        Err(LoadFail::Config(e)) => {
            let _ = writeln!(
                out.stderr,
                "{C_RED}Config error:{C_RESET} {}",
                format_config_error(&e)
            );
            out.code = 1;
        }
        Err(LoadFail::Env(e)) => {
            let _ = writeln!(out.stderr, "{C_RED}Env error:{C_RESET} {e}");
            out.code = 1;
        }
    }
    out
}

/// A command's project and config, loaded as `krate config` loads them
/// (flags, `.env` files, `--out-dir`, `--precompress`, ...): the parsed
/// flags, the project root and config, and what was printed (warnings).
/// Err is the message to print, with the exit code 1.
#[derive(Debug)]
pub struct Loaded {
    pub flags: Flags,
    pub args: Vec<String>,
    pub root: String,
    pub config: Config,
    pub stderr: String,
}

/// Loads the config for a command (`args` start with the command name).
pub fn load_command(inv: &Invocation) -> Result<Loaded, String> {
    let (flags, args) = parse_flags(&inv.args)?;
    let mut stderr = String::new();
    match load_config(inv, &flags, &args, &mut stderr) {
        Ok((root, config)) => Ok(Loaded {
            flags,
            args,
            root,
            config,
            stderr,
        }),
        Err(LoadFail::Config(e)) => Err(match e.diagnostic {
            Some(d) if d.line > 0 => {
                let d = d.with_code("KR1005");
                let root = args.get(1).map_or(".", String::as_str);
                let root = paths::abs_from(&inv.cwd, root);
                stderr + &krate_diag::report::for_terminal(std::path::Path::new(&root), &[d])
            }
            _ => format!("{stderr}{C_RED}Config error:{C_RESET} {}\n", e.message),
        }),
        Err(LoadFail::Env(e)) => Err(format!("{stderr}{C_RED}Env error:{C_RESET} {e}\n")),
    }
}
