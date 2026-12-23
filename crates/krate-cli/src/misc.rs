//! The small commands: `explain`, `clean`, `info`, `doctor` and `init`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::cli::{
    C_BOLD, C_CYAN, C_GRAY, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, VERSION, fail, rel_path,
};
use crate::{pkgmgr, proc, upgrade, versions};

const DIAGNOSTICS_DOCS: &str = "https://krate.js.org/docs/reference/diagnostics/";

/// "kr7110", "KR-7110" or "7110" as "KR7110".
fn normalize_code(arg: &str) -> Option<String> {
    let s = arg.trim();
    let s = if s.len() >= 2 && s[..2].eq_ignore_ascii_case("kr") {
        &s[2..]
    } else {
        s
    };
    let s = s.strip_prefix(['-', '_', ' ']).unwrap_or(s);
    (s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())).then(|| format!("KR{s}"))
}

/// The registered codes numerically nearest to `code`, ascending.
fn nearby_codes(code: &str, n: usize) -> Vec<String> {
    let target: i64 = code[2..].parse().unwrap_or(0);
    let mut all: Vec<&krate_diag::CodeInfo> = krate_diag::codes().iter().collect();
    all.sort_by_key(|c| (c.code[2..].parse::<i64>().unwrap_or(0) - target).abs());
    let mut out: Vec<String> = all.into_iter().take(n).map(|c| c.code.to_owned()).collect();
    out.sort();
    out
}

/// `krate explain <code> [--json]`.
pub fn explain(cli: &Cli) -> ExitCode {
    let Some(arg) = cli.args.get(1) else {
        krate_diag::err!("{}", crate::help::command("explain").unwrap_or_default());
        return ExitCode::FAILURE;
    };
    let fail = |msg: String| fail("Error", msg);
    let Some(code) = normalize_code(arg) else {
        return fail(format!(
            "{arg:?} is not a diagnostic code (expected KR followed by four digits, such as KR7110)"
        ));
    };
    let Some(info) = krate_diag::lookup(&code) else {
        let mut msg = format!("{code} is not a registered diagnostic code");
        let near = nearby_codes(&code, 5);
        if !near.is_empty() {
            msg.push_str(&format!("; nearest codes: {}", near.join(", ")));
        }
        return fail(format!("{msg} (see {DIAGNOSTICS_DOCS})"));
    };
    let url = format!("{DIAGNOSTICS_DOCS}#{}", code.to_lowercase());
    if cli.flags.json {
        let v = serde_json::json!({
            "code": info.code,
            "title": info.title,
            "explanation": info.explanation,
            "docsUrl": url,
        });
        krate_diag::outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    krate_diag::outln!("{C_BOLD}{}{C_RESET}  {}\n", info.code, info.title);
    krate_diag::outln!("{}\n", info.explanation.trim());
    krate_diag::outln!("{C_GRAY}Docs:{C_RESET} {url}");
    ExitCode::SUCCESS
}

/// Go's FormatBytes: decimal units.
fn format_bytes(n: u64) -> String {
    match n {
        n if n < 1000 => format!("{n} B"),
        n if n < 1_000_000 => format!("{:.1} kB", n as f64 / 1000.0),
        n if n < 1_000_000_000 => format!("{:.2} MB", n as f64 / 1e6),
        n => format!("{:.2} GB", n as f64 / 1e9),
    }
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

fn within(root: &Path, p: &Path) -> bool {
    p.starts_with(root)
}

/// `krate clean [dir] [--dist | --cache | --all]`.
pub fn clean(cli: &Cli) -> ExitCode {
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let root = project.root.clone();
    krate_diag::outln!("{C_BOLD}{C_CYAN}  Cleaning {}{C_RESET}", root.display());
    let (mut dist, mut cache, all) = (cli.flags.dist, cli.flags.cache, cli.flags.all);
    if !dist && !cache && !all {
        dist = true;
        cache = true;
    }
    let builder = project.builder();
    let mut targets = Vec::new();
    if dist || all {
        targets.push(builder.out_dir());
    }
    if all {
        targets.push(root.join(".krate"));
    } else if cache {
        targets.push(root.join(".krate/cache"));
    }
    let keep = [root.clone(), builder.pages_dir(), builder.public_dir()];
    let mut removed = Vec::new();
    let mut freed = 0;
    for t in targets {
        if !within(&root, &t) {
            krate_diag::errln!(
                "{C_RED}Clean error:{C_RESET} refusing to clean {}: outside project root {}",
                t.display(),
                root.display()
            );
            return ExitCode::FAILURE;
        }
        if let Some(k) = keep.iter().find(|k| k.starts_with(&t)) {
            krate_diag::errln!(
                "{C_RED}Clean error:{C_RESET} refusing to clean {}: it is or contains {}, which holds your sources (check outDir and --out-dir)",
                t.display(),
                k.display()
            );
            return ExitCode::FAILURE;
        }
        if !t.is_dir() {
            continue;
        }
        let size = dir_size(&t);
        if let Err(e) = std::fs::remove_dir_all(&t) {
            krate_diag::errln!("{C_RED}Clean error:{C_RESET} removing {}: {e}", t.display());
            return ExitCode::FAILURE;
        }
        freed += size;
        removed.push((t, size));
    }
    // Cargo's output of a project whose path the linker cannot take.
    if (cache || all)
        && let Some(d) = krate_build::cargo::outside_cache(&root).filter(|d| d.is_dir())
    {
        let size = dir_size(&d);
        if let Err(e) = std::fs::remove_dir_all(&d) {
            krate_diag::errln!("{C_RED}Clean error:{C_RESET} removing {}: {e}", d.display());
            return ExitCode::FAILURE;
        }
        freed += size;
        removed.push((d, size));
    }
    if removed.is_empty() {
        krate_diag::outln!("{C_BOLD}{C_GREEN}  Nothing to clean.{C_RESET}");
        return ExitCode::SUCCESS;
    }
    for (dir, size) in &removed {
        let rel = rel_path(&root, dir);
        krate_diag::outln!(
            "  {C_GREEN}+{C_RESET} Removed {rel} {C_GRAY}({}){C_RESET}",
            format_bytes(*size)
        );
    }
    krate_diag::outln!("{C_BOLD}{C_GREEN}  Freed {}{C_RESET}", format_bytes(freed));
    ExitCode::SUCCESS
}

/// `~` for the home directory, so a pasted report carries no user name.
fn short_path(p: &Path) -> String {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = home
        && let Ok(rel) = p.strip_prefix(&home)
    {
        return format!("~/{}", krate_build::check::site_rel(rel));
    }
    p.display().to_string()
}

fn rel_or_dash(root: &Path, p: &Path) -> String {
    let rel = rel_path(root, p);
    if rel.is_empty() { ".".into() } else { rel }
}

/// The config file a command reads.
fn config_file(cli: &Cli, root: &Path) -> PathBuf {
    match cli.flags.config_path.as_str() {
        "" => krate_config::CONFIG_NAMES
            .iter()
            .map(|n| root.join(n))
            .find(|p| p.is_file())
            .unwrap_or_else(|| root.join(krate_config::CONFIG_NAMES[0])),
        p => PathBuf::from(krate_config::paths::abs_from(&root.to_string_lossy(), p)),
    }
}

/// The operating system as Go and npm name it.
fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    }
}

/// `krate info [dir] [--json]`: a paste-ready environment report.
pub fn info(cli: &Cli) -> ExitCode {
    let root = match cli.project_dir() {
        Ok(r) => r,
        Err(code) => return code,
    };
    let pm = pkgmgr::detect(&root);
    let mut rep = serde_json::Map::new();
    rep.insert("krate".into(), VERSION.into());
    rep.insert("implementation".into(), "rust".into());
    rep.insert("os".into(), os_name().into());
    rep.insert("arch".into(), go_arch().into());
    let node = proc::version("node", "--version")
        .trim_start_matches('v')
        .to_owned();
    if !node.is_empty() {
        rep.insert("node".into(), node.into());
    }
    rep.insert("packageManager".into(), pm.into());
    let pmv = proc::version(pm, "--version");
    if !pmv.is_empty() {
        rep.insert("packageManagerVersion".into(), pmv.into());
    }
    let pkgs = pkgmgr::installed(&root);
    if !pkgs.is_empty() {
        rep.insert(
            "packages".into(),
            pkgs.iter()
                .map(|(n, v)| serde_json::json!({"name": n, "version": v}))
                .collect(),
        );
    }
    rep.insert("project".into(), short_path(&root).into());
    match krate_config::cli::load_command(&cli.invocation()) {
        Err(e) => {
            rep.insert("configError".into(), e.trim().into());
        }
        Ok(l) => {
            let cfg = &l.config;
            let b = krate_build::Builder::for_project(&root, cfg.clone());
            let mut c = serde_json::Map::new();
            c.insert("file".into(), short_path(&config_file(cli, &root)).into());
            c.insert(
                "output".into(),
                if cfg.output.is_empty() {
                    "auto".into()
                } else {
                    cfg.output.clone().into()
                },
            );
            if !cfg.runtime.is_empty() {
                c.insert("runtime".into(), cfg.runtime.clone().into());
            }
            c.insert("pagesDir".into(), rel_or_dash(&root, &b.pages_dir()).into());
            c.insert("outDir".into(), rel_or_dash(&root, &b.out_dir()).into());
            let bp = cfg.base_url_path();
            if !bp.is_empty() {
                c.insert("basePath".into(), bp.into());
            }
            let plugins: Vec<String> = cfg
                .plugins
                .iter()
                .filter_map(|p| {
                    if !p.name.is_empty() {
                        Some(p.name.clone())
                    } else {
                        Path::new(&p.module)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                    }
                })
                .collect();
            if !plugins.is_empty() {
                c.insert("plugins".into(), plugins.into());
            }
            if cfg.logs.enabled {
                c.insert("logs".into(), true.into());
            }
            rep.insert("config".into(), serde_json::Value::Object(c));
        }
    }
    if cli.flags.json {
        krate_diag::outln!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Object(rep)).unwrap_or_default()
        );
        return ExitCode::SUCCESS;
    }
    let val = |k: &str| {
        rep.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("not found")
            .to_owned()
    };
    krate_diag::outln!("### Krate environment\n");
    krate_diag::outln!("- krate: v{} (rust)", val("krate"));
    krate_diag::outln!("- OS: {}/{}", val("os"), val("arch"));
    krate_diag::outln!("- Node: {}", val("node"));
    krate_diag::outln!(
        "- Package manager: {} {}",
        val("packageManager"),
        val("packageManagerVersion")
    );
    if pkgs.is_empty() {
        krate_diag::outln!("- @krate packages: none installed in node_modules");
    } else {
        krate_diag::outln!("- @krate packages:");
        for (n, v) in &pkgs {
            krate_diag::outln!("  - {n} {v}");
        }
    }
    krate_diag::outln!("- Project: {}", val("project"));
    if let Some(e) = rep.get("configError").and_then(|v| v.as_str()) {
        krate_diag::outln!("- Config: failed to load: {e}");
    } else if let Some(c) = rep.get("config") {
        krate_diag::outln!("- Config: {}", c["file"].as_str().unwrap_or(""));
        krate_diag::outln!("  - output: {}", c["output"].as_str().unwrap_or(""));
        if let Some(r) = c.get("runtime").and_then(|v| v.as_str()) {
            krate_diag::outln!("  - runtime: {r}");
        }
        krate_diag::outln!(
            "  - pagesDir: {}, outDir: {}",
            c["pagesDir"].as_str().unwrap_or(""),
            c["outDir"].as_str().unwrap_or("")
        );
        if let Some(bp) = c.get("basePath").and_then(|v| v.as_str()) {
            krate_diag::outln!("  - basePath: {bp}");
        }
        if let Some(p) = c.get("plugins").and_then(|v| v.as_array()) {
            let names: Vec<&str> = p.iter().filter_map(|x| x.as_str()).collect();
            krate_diag::outln!("  - plugins: {}", names.join(", "));
        }
        if c.get("logs").is_some() {
            krate_diag::outln!("  - logs: enabled");
        }
    }
    ExitCode::SUCCESS
}

/// Go's GOARCH name of the target.
fn go_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        other => other,
    }
}

fn inside_git_repo(root: &Path) -> bool {
    let mut d = Some(root);
    while let Some(dir) = d {
        if dir.join(".git").exists() {
            return true;
        }
        d = dir.parent();
    }
    false
}

fn gitignore_missing(root: &Path, dirs: &[String]) -> Vec<String> {
    if !inside_git_repo(root) {
        return Vec::new();
    }
    let text = std::fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    dirs.iter()
        .filter(|d| {
            let d = d.trim_matches('/');
            !lines.iter().any(|l| {
                let l = l.trim_start_matches('/');
                l == d || l == format!("{d}/") || l == format!("{d}/*") || l == format!("{d}/**")
            })
        })
        .cloned()
        .collect()
}

fn append_gitignore(root: &Path, entries: &[String]) -> std::io::Result<()> {
    let p = root.join(".gitignore");
    let existing = std::fs::read_to_string(&p).unwrap_or_default();
    let mut b = existing.clone();
    if !existing.is_empty() && !existing.ends_with('\n') {
        b.push('\n');
    }
    if !existing.is_empty() {
        b.push('\n');
    }
    b.push_str("# krate\n");
    for e in entries {
        b.push_str(&format!("{}/\n", e.trim_matches('/')));
    }
    std::fs::write(p, b)
}

/// `krate doctor [dir] [--fix]`: the project and toolchain at a glance.
/// Exit 1 when a check fails.
pub fn doctor(cli: &Cli) -> ExitCode {
    let root = match cli.project_dir_at(cli.dir(), "Doctor error") {
        Ok(r) => r,
        Err(code) => return code,
    };
    krate_diag::outln!("{C_BOLD}Krate doctor{C_RESET}\n");
    krate_diag::outln!("  krate        v{VERSION} (rust)");
    krate_diag::outln!("  os/arch      {}/{}", os_name(), go_arch());
    krate_diag::outln!("  project      {}", root.display());
    let mut problems = 0;
    let mut fixes: Vec<Fix> = Vec::new();
    let loaded = krate_config::cli::load_command(&cli.invocation());
    let mut ignore = vec![".krate".to_owned()];
    match &loaded {
        Err(e) => {
            problems += 1;
            krate_diag::outln!("  {C_RED}x config{C_RESET}     {}", e.trim());
        }
        Ok(l) => {
            crate::notify::start(&l.config, "doctor", cli.flags.json);
            for w in l.stderr.lines().filter(|w| !w.trim().is_empty()) {
                krate_diag::outln!("  {C_YELLOW}! config{C_RESET}     {}", w.trim());
            }
            let b = krate_build::Builder::for_project(&root, l.config.clone());
            krate_diag::outln!(
                "  {C_GREEN}+ config{C_RESET}     {}",
                config_file(cli, &root).display()
            );
            let out = if l.config.output.is_empty() {
                "auto (static pages; SSR/ISR/streaming where a page opts in)".to_owned()
            } else {
                l.config.output.clone()
            };
            krate_diag::outln!("  output       {out}");
            krate_diag::outln!("  pages        {}", rel_or_dash(&root, &b.pages_dir()));
            krate_diag::outln!("  outDir       {}", rel_or_dash(&root, &b.out_dir()));
            let bp = l.config.base_url_path();
            if !bp.is_empty() {
                krate_diag::outln!("  basePath     {bp}");
            }
            if let Ok(rel) = b.out_dir().strip_prefix(&root) {
                let r = krate_build::check::site_rel(rel);
                if !r.is_empty() && !r.starts_with("..") {
                    ignore.push(r);
                }
            }
        }
    }
    let node = proc::version("node", "--version");
    if node.is_empty() {
        krate_diag::outln!(
            "  {C_GRAY}- node{C_RESET}       not found (API/SSR sidecar + generateStaticParams)"
        );
    } else {
        krate_diag::outln!(
            "  {C_GREEN}+ node{C_RESET}       available (API/SSR sidecar + generateStaticParams)"
        );
    }
    // Go builds the Go API routes (src/api/*.go); Go components are not
    // part of krate-rs.
    let go = proc::version("go", "version");
    if go.is_empty() {
        krate_diag::outln!(
            "  {C_GRAY}- go{C_RESET}         not found (optional; only for src/api/*.go)"
        );
    } else {
        krate_diag::outln!("  {C_GREEN}+ go{C_RESET}         available (Go API routes)");
        krate_diag::outln!("             {go}");
    }
    let api_go = count_go_files(&root.join("src/api"));
    if api_go > 0 {
        krate_diag::outln!("  go api       {api_go} file(s) under src/api");
        if let Some(v) = module_go_version(&root) {
            krate_diag::outln!("  go.mod       go {v}");
        }
        if root.join(".krate/goext/go.mod").is_file() {
            krate_diag::outln!("  {C_GREEN}+ goext{C_RESET}      vendored (.krate/goext)");
        } else {
            krate_diag::outln!(
                "  {C_GRAY}- goext{C_RESET}      not vendored yet (`krate go:init` or the next build writes .krate/goext)"
            );
        }
    }
    let api_rs = krate_build::rustapi::route_files(&root).len();
    let rust = krate_build::rustapi::cargo_version(&root);
    match &rust {
        Ok(v) => {
            krate_diag::outln!("  {C_GREEN}+ cargo{C_RESET}      available (Rust API routes)");
            krate_diag::outln!("             {v}");
        }
        Err(e) if api_rs > 0 => {
            problems += 1;
            krate_diag::outln!(
                "  {C_RED}x cargo{C_RESET}      {e}; src/api/*.rs needs it (https://rustup.rs)"
            );
        }
        Err(_) => {
            krate_diag::outln!(
                "  {C_GRAY}- cargo{C_RESET}      not found (optional; only for src/api/*.rs)"
            );
        }
    }
    // Built once, so its sources are host code and not something else.
    let host_rs =
        root.join(".krate/native/rusthost").is_dir() && krate_native::rusthost::has_sources(&root);
    if host_rs && api_rs == 0 && !root.join("Cargo.toml").is_file() {
        krate_diag::outln!(
            "  {C_YELLOW}! Cargo.toml{C_RESET} none: the Rust host code builds, but rust-analyzer and `cargo add` need one"
        );
        fixes.push(cargo_toml_fix(&root, false, true));
    }
    if api_rs > 0 {
        krate_diag::outln!("  rust api     {api_rs} file(s) under src/api");
        let has = |d: &Path| d.join("Cargo.toml").is_file();
        if has(&root) || has(&root.join("src/api")) {
            krate_diag::outln!("  {C_GREEN}+ Cargo.toml{C_RESET}");
        } else {
            krate_diag::outln!(
                "  {C_YELLOW}! Cargo.toml{C_RESET} none: the routes build, but rust-analyzer and `cargo add` need one"
            );
            fixes.push(cargo_toml_fix(&root, true, host_rs));
        }
    }
    if !node.is_empty() {
        let major: u32 = node
            .trim_start_matches('v')
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        if major >= 20 {
            krate_diag::outln!("  {C_GREEN}+ node{C_RESET}       {node}");
        } else {
            krate_diag::outln!(
                "  {C_YELLOW}! node{C_RESET}       {node} (Krate sidecars need Node 20+)"
            );
        }
    }
    match std::fs::read_to_string(root.join("node_modules/@krate/core/package.json")) {
        Ok(t) => {
            krate_diag::outln!("  {C_GREEN}+ deps{C_RESET}       @krate/core present");
            let v = serde_json::from_str::<serde_json::Value>(&t)
                .ok()
                .and_then(|v| v["version"].as_str().map(str::to_owned))
                .unwrap_or_default();
            if !v.is_empty() && v != VERSION {
                krate_diag::outln!(
                    "  {C_YELLOW}! deps{C_RESET}       @krate/core is v{v} but this krate binary is v{VERSION}; reinstall, or run the binary from node_modules/.bin"
                );
                // A newer package is not moved back: the binary is what is
                // old then (`krate upgrade --global`).
                if versions::compare(&v, VERSION).is_some_and(|o| o.is_lt()) {
                    fixes.push(version_fix(&root));
                }
            }
        }
        Err(_) => krate_diag::outln!(
            "  {C_GRAY}- deps{C_RESET}       @krate/core not found (run your package manager install)"
        ),
    }
    let cache = root.join(".krate/cache");
    match std::fs::create_dir_all(&cache) {
        Err(e) => {
            problems += 1;
            krate_diag::outln!(
                "  {C_RED}x cache{C_RESET}      cannot create {}: {e}",
                cache.display()
            );
        }
        Ok(()) => {
            let probe = cache.join(".doctor-write-test");
            match std::fs::write(&probe, "ok") {
                Ok(()) => {
                    let _ = std::fs::remove_file(&probe);
                    krate_diag::outln!(
                        "  {C_GREEN}+ cache{C_RESET}      writable ({})",
                        cache.display()
                    );
                }
                Err(e) => {
                    problems += 1;
                    krate_diag::outln!("  {C_RED}x cache{C_RESET}      not writable: {e}");
                }
            }
        }
    }
    for name in ["tsconfig.json", "krate.state.json"] {
        if root.join(name).exists() {
            krate_diag::outln!("  {C_GREEN}+ {name}{C_RESET}");
        } else {
            krate_diag::outln!("  {C_GRAY}- {name}{C_RESET} (none)");
        }
    }
    let missing = gitignore_missing(&root, &ignore);
    if !missing.is_empty() {
        let names = missing.join(", ");
        krate_diag::outln!("  {C_YELLOW}! gitignore{C_RESET}  {names} not listed in .gitignore");
        fixes.push(gitignore_fix(&root, missing));
    }
    if let Some(why) = krate_build::cache::stale(&root) {
        krate_diag::outln!("  {C_YELLOW}! cache{C_RESET}      stale: {why}");
        fixes.push(cache_fix(&root, &why));
    }
    problems += run_fixes(fixes, cli.flags.fix);
    if problems > 0 {
        krate_diag::errln!("\n{C_RED}Doctor found {problems} problem(s).{C_RESET}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Something `krate doctor --fix` can repair.
struct Fix<'a> {
    name: &'static str,
    problem: String,
    /// Repairs it and says what it did.
    apply: Box<dyn FnOnce() -> Result<String, String> + 'a>,
}

/// Lists the fixes, or applies them. Returns how many failed.
fn run_fixes(fixes: Vec<Fix>, apply: bool) -> usize {
    if fixes.is_empty() {
        if apply {
            krate_diag::outln!("\n  Nothing to fix.");
        }
        return 0;
    }
    if !apply {
        krate_diag::outln!(
            "\n  {} issue(s) can be fixed automatically; run `krate doctor --fix`:",
            fixes.len()
        );
        for f in &fixes {
            krate_diag::outln!("    - {}: {}", f.name, f.problem);
        }
        return 0;
    }
    krate_diag::outln!("\n  Fixing {} issue(s):", fixes.len());
    let mut failed = 0;
    for f in fixes {
        match (f.apply)() {
            Ok(done) => krate_diag::outln!("    {C_GREEN}+{C_RESET} {}: {done}", f.name),
            Err(e) => {
                failed += 1;
                krate_diag::outln!("    {C_RED}x{C_RESET} {}: {e}", f.name);
            }
        }
    }
    failed
}

/// Moves the project's @krate/* packages to this binary's version.
fn version_fix(root: &Path) -> Fix<'_> {
    Fix {
        name: "versions",
        problem: format!("installed @krate/core is older than this binary (v{VERSION})"),
        apply: Box::new(move || {
            let mut plan = Vec::new();
            let upgrade = upgrade::Upgrade {
                root,
                target: Some(VERSION),
                global: false,
                dry_run: false,
            };
            upgrade::execute(&mut plan, &upgrade)?;
            Ok(format!("moved @krate packages to v{VERSION}"))
        }),
    }
}

fn gitignore_fix(root: &Path, missing: Vec<String>) -> Fix<'_> {
    let names = missing.join(", ");
    Fix {
        name: "gitignore",
        problem: format!(".gitignore does not list {names}"),
        apply: Box::new(move || {
            append_gitignore(root, &missing).map_err(|e| e.to_string())?;
            Ok(format!("added {names} to .gitignore"))
        }),
    }
}

/// The manifest rust-analyzer finds the Rust sources through: the API routes
/// and the host code of a native app.
fn cargo_toml_fix(root: &Path, api: bool, host: bool) -> Fix<'_> {
    Fix {
        name: "Cargo.toml",
        problem: if host {
            "write one for the Rust host code"
        } else {
            "write one for the routes in src/api/*.rs"
        }
        .into(),
        apply: Box::new(move || {
            // Never over a file that appeared meanwhile.
            std::fs::File::create_new(root.join("Cargo.toml"))
                .and_then(|mut f| f.write_all(krate_build::cargo::starter(api, host).as_bytes()))
                .map_err(|e| e.to_string())?;
            Ok("written; run `krate build`, then `cargo add` works and rust-analyzer finds the routes".into())
        }),
    }
}

fn cache_fix<'a>(root: &'a Path, why: &str) -> Fix<'a> {
    Fix {
        name: "cache",
        problem: format!("the .krate cache is stale ({why})"),
        apply: Box::new(move || {
            let dir = root.join(".krate").join("cache");
            let size = dir_size(&dir);
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
            Ok(format!("removed .krate/cache ({})", format_bytes(size)))
        }),
    }
}

/// The `.go` files under `dir` whose names do not start with `_` (Go's
/// countGoFiles).
fn count_go_files(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                count_go_files(&p)
            } else {
                let name = e.file_name().to_string_lossy().into_owned();
                usize::from(name.ends_with(".go") && !name.starts_with('_'))
            }
        })
        .sum()
}

/// The `go` directive of the project's go.mod.
fn module_go_version(root: &Path) -> Option<String> {
    std::fs::read_to_string(root.join("go.mod"))
        .ok()?
        .lines()
        .find_map(|l| l.trim().strip_prefix("go ").map(|v| v.trim().to_owned()))
        .filter(|v| !v.is_empty())
}

/// `krate init`: provided by the @krate/core npm wrapper (create-krate-app).
pub fn init(cmd: &str) -> ExitCode {
    krate_diag::errln!(
        "{C_YELLOW}`krate {cmd}` is provided by the @krate/core npm wrapper.{C_RESET}"
    );
    krate_diag::errln!("Run `npx create-krate-app@latest <dir>` or install @krate/core.");
    krate_diag::out!("{}", crate::help::command("init").unwrap_or_default());
    ExitCode::FAILURE
}

/// `krate inspect [dir] [--json]`: builds the site and prints its model:
/// each route with its source, mode, output files and HTML size.
pub fn inspect(cli: &Cli) -> ExitCode {
    let json_out = cli.flags.json;
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let root = project.root.clone();
    let builder = project.builder();
    let report = match project.build(&builder, &krate_build::BuildOptions::default()) {
        Ok(r) if r.succeeded() => r,
        Ok(krate_build::BuildReport { diagnostics, .. })
        | Err(krate_build::BuildFailure { diagnostics, .. }) => {
            crate::cli::report(&project.root, &diagnostics);
            return fail("Build error", "the build failed");
        }
    };
    let out = builder.out_dir();
    let pages_dir = builder.pages_dir();
    let rel = |p: &str| -> String {
        let path = Path::new(p);
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        match abs.strip_prefix(&root) {
            Ok(r) if !r.starts_with("..") => r.to_string_lossy().replace('\\', "/"),
            _ => p.replace('\\', "/"),
        }
    };
    // Status pages (not-found, error, forbidden, unauthorized) by their
    // URL directory, and each file's dependent pages (Go's site graph).
    let mut segments: BTreeMap<String, BTreeMap<&'static str, String>> = BTreeMap::new();
    for r in &report.routes {
        if let krate_build::routes::PageKind::Status(code) = r.kind {
            let key = match code {
                404 => "notFound",
                500 => "error",
                403 => "forbidden",
                401 => "unauthorized",
                _ => continue,
            };
            let dir = format!(
                "/{}",
                r.status_dir().expect("status page").trim_matches('/')
            );
            segments.entry(dir).or_default().insert(key, rel(&r.source));
        }
    }
    let status_for = |source: &str| -> BTreeMap<&'static str, String> {
        let abs = root.join(source);
        let dir = abs.parent().unwrap_or(&abs);
        let url = krate_bundler::metadata::url_dir(&pages_dir, dir);
        let mut found = BTreeMap::new();
        let mut cur = format!("/{url}");
        loop {
            if let Some(s) = segments.get(&cur) {
                for (k, v) in s {
                    found.entry(*k).or_insert_with(|| v.clone());
                }
            }
            if cur == "/" {
                break;
            }
            cur = match cur.rsplit_once('/') {
                Some(("", _)) | None => "/".into(),
                Some((head, _)) => head.to_owned(),
            };
        }
        found
    };
    let mut files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in &report.app.pages {
        let Some(r) = report.routes.iter().find(|r| r.html_file == p.html_file) else {
            continue;
        };
        for i in &p.inputs {
            files.entry(rel(i)).or_default().insert(r.source.clone());
        }
    }
    let params_of = |pattern: &str| -> Vec<String> {
        pattern
            .split('/')
            .filter_map(|s| s.strip_prefix('[')?.strip_suffix(']'))
            .map(|s| {
                s.trim_start_matches('[')
                    .trim_end_matches(']')
                    .trim_start_matches("...")
                    .to_owned()
            })
            .collect()
    };
    let mut routes = Vec::new();
    for r in report
        .routes
        .iter()
        .filter(|r| !matches!(r.kind, krate_build::routes::PageKind::Status(_)))
    {
        let built = report.app.pages.iter().find(|p| p.html_file == r.html_file);
        let mut outputs = vec![r.html_file.clone()];
        for ext in ["br", "gz"] {
            let sib = format!("{}.{ext}", r.html_file);
            if out.join(&sib).exists() {
                outputs.push(sib);
            }
        }
        if let Some(b) = built {
            outputs.extend(b.scripts.iter().cloned());
            outputs.extend(b.stylesheets.iter().cloned());
        }
        let bytes: u64 = outputs
            .iter()
            .filter_map(|o| std::fs::metadata(out.join(o)).ok())
            .map(|m| m.len())
            .sum();
        let route = r.path.trim_end_matches('/');
        let route = if route.is_empty() { "/" } else { route };
        let mut v = serde_json::Map::new();
        v.insert("route".into(), route.into());
        v.insert("source".into(), r.source.clone().into());
        v.insert("mode".into(), r.mode.clone().into());
        if r.template {
            v.insert("params".into(), params_of(route).into());
        }
        v.insert("built".into(), true.into());
        for (k, src) in status_for(&r.source) {
            v.insert(k.into(), src.into());
        }
        if let Some(b) = built {
            let deps: Vec<String> = b.inputs.iter().map(|i| rel(i)).collect();
            v.insert("dependencies".into(), deps.into());
        }
        if let Some(d) = files.get(&r.source) {
            v.insert(
                "dependents".into(),
                d.iter().cloned().collect::<Vec<_>>().into(),
            );
        }
        v.insert("outputs".into(), outputs.into());
        v.insert("bytes".into(), bytes.into());
        routes.push(serde_json::Value::Object(v));
    }
    // Dynamic routes with no page built (no listed params and no fallback).
    let scan = krate_build::routes::scan(&pages_dir);
    for f in scan.routes.iter().filter(|f| f.is_dynamic()) {
        let source = rel(&f.source.to_string_lossy());
        if routes
            .iter()
            .any(|r| r["source"] == source.as_str() && r.get("params").is_some())
        {
            continue;
        }
        let mut v = serde_json::Map::new();
        v.insert("route".into(), f.pattern.clone().into());
        v.insert("source".into(), source.clone().into());
        v.insert("mode".into(), "ssg".into());
        v.insert("params".into(), params_of(&f.pattern).into());
        v.insert("built".into(), false.into());
        for (k, src) in status_for(&source) {
            v.insert(k.into(), src.into());
        }
        if let Some(d) = files.get(&source) {
            v.insert(
                "dependents".into(),
                d.iter().cloned().collect::<Vec<_>>().into(),
            );
        }
        routes.push(serde_json::Value::Object(v));
    }
    routes.sort_by(|a, b| {
        (a["built"] == false, a["route"].as_str()).cmp(&(b["built"] == false, b["route"].as_str()))
    });
    let segs: Vec<serde_json::Value> = segments
        .iter()
        .map(|(dir, pages)| {
            let mut m = serde_json::Map::new();
            m.insert("dir".into(), dir.clone().into());
            for (k, v) in pages {
                m.insert((*k).into(), v.clone().into());
            }
            serde_json::Value::Object(m)
        })
        .collect();
    let api = builder.api_routes();
    if json_out {
        let mut doc = serde_json::json!({ "root": ".", "routes": routes });
        if !api.is_empty() {
            doc["api"] = serde_json::to_value(&api).unwrap_or_default();
        }
        if !segs.is_empty() {
            doc["segments"] = segs.into();
        }
        if !files.is_empty() {
            doc["files"] = serde_json::to_value(&files).unwrap_or_default();
        }
        krate_diag::outln!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    krate_diag::outln!("{C_BOLD}{C_CYAN}  {}{C_RESET}", root.display());
    krate_diag::outln!("  {} route(s)\n", routes.len());
    for r in &routes {
        let unbuilt = if r["built"] == false {
            " (unbuilt)"
        } else {
            ""
        };
        krate_diag::outln!(
            "  {:<7} {:<44} {}{unbuilt}",
            r["mode"].as_str().unwrap_or(""),
            r["route"].as_str().unwrap_or(""),
            r["source"].as_str().unwrap_or("")
        );
    }
    if !api.is_empty() {
        krate_diag::outln!("\n  {} API route(s)\n", api.len());
        for r in &api {
            krate_diag::outln!(
                "  {:<7} {:<44} {} {}",
                r.language,
                r.route,
                r.source,
                r.methods.join(", ")
            );
        }
    }
    if !segs.is_empty() {
        krate_diag::outln!("\n  {} segment page dir(s)\n", segs.len());
        for (dir, pages) in &segments {
            for (k, src) in pages {
                let label = match *k {
                    "notFound" => "not-found",
                    other => other,
                };
                krate_diag::outln!("  {label} {dir:<36} {src}");
            }
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_normalize_like_go() {
        assert_eq!(normalize_code("kr7110").as_deref(), Some("KR7110"));
        assert_eq!(normalize_code("KR-7110").as_deref(), Some("KR7110"));
        assert_eq!(normalize_code("7110").as_deref(), Some("KR7110"));
        assert_eq!(normalize_code("KR71"), None);
        assert_eq!(format_bytes(1234), "1.2 kB");
        assert_eq!(format_bytes(999), "999 B");
    }
}
