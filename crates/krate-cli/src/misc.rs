//! The small commands: `explain`, `clean`, `info`, `doctor` and `init`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_YELLOW: &str = "\x1b[33m";
const C_CYAN: &str = "\x1b[36m";
const C_GRAY: &str = "\x1b[90m";
const C_BOLD: &str = "\x1b[1m";
const C_RESET: &str = "\x1b[0m";

const DIAGNOSTICS_DOCS: &str = "https://krate.js.org/docs/reference/diagnostics/";

fn has(argv: &[String], flag: &str) -> bool {
    argv.iter().any(|a| a == flag)
}

/// The first positional argument after the command.
fn positional(argv: &[String]) -> Option<&str> {
    let mut it = argv.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--config" || a == "--mode" {
            it.next();
            continue;
        }
        if !a.starts_with('-') {
            return Some(a);
        }
    }
    None
}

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
pub fn explain(argv: &[String]) -> ExitCode {
    let Some(arg) = positional(argv) else {
        eprint!(
            "Usage: krate explain <code> [--json]\n\nPrint the cause, the fix and a docs link for a diagnostic code, e.g. krate explain KR7110.\n"
        );
        return ExitCode::FAILURE;
    };
    let fail = |msg: String| {
        eprintln!("{C_RED}Error:{C_RESET} {msg}");
        ExitCode::FAILURE
    };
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
    if has(argv, "--json") {
        let v = serde_json::json!({
            "code": info.code,
            "title": info.title,
            "explanation": info.explanation,
            "docsUrl": url,
        });
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    println!("{C_BOLD}{}{C_RESET}  {}\n", info.code, info.title);
    println!("{}\n", info.explanation.trim());
    println!("{C_GRAY}Docs:{C_RESET} {url}");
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

fn project_root(argv: &[String]) -> Result<PathBuf, String> {
    let root = positional(argv).unwrap_or(".");
    let abs = std::path::absolute(root).map_err(|e| e.to_string())?;
    if !abs.exists() {
        return Err(format!(
            "project directory {} does not exist (check the path; `krate init` creates a new project)",
            abs.display()
        ));
    }
    if !abs.is_dir() {
        return Err(format!("project path {} is not a directory", abs.display()));
    }
    Ok(abs)
}

fn load(argv: &[String]) -> Result<krate_config::cli::Loaded, String> {
    krate_config::cli::load_command(&krate_config::cli::Invocation::from_process(argv.to_vec()))
}

/// `krate clean [dir] [--dist | --cache | --all]`.
pub fn clean(argv: &[String]) -> ExitCode {
    let loaded = match load(
        &argv
            .iter()
            .filter(|a| !matches!(a.as_str(), "--dist" | "--cache" | "--all"))
            .cloned()
            .collect::<Vec<_>>(),
    ) {
        Ok(l) => l,
        Err(msg) => {
            eprint!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    let root = PathBuf::from(&loaded.root);
    println!("{C_BOLD}{C_CYAN}  Cleaning {}{C_RESET}", loaded.root);
    let (mut dist, mut cache) = (has(argv, "--dist"), has(argv, "--cache"));
    let all = has(argv, "--all");
    if !dist && !cache && !all {
        dist = true;
        cache = true;
    }
    let builder = krate_build::Builder::for_project(&root, loaded.config.clone());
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
            eprintln!(
                "{C_RED}Clean error:{C_RESET} refusing to clean {}: outside project root {}",
                t.display(),
                root.display()
            );
            return ExitCode::FAILURE;
        }
        if let Some(k) = keep.iter().find(|k| k.starts_with(&t)) {
            eprintln!(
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
            eprintln!("{C_RED}Clean error:{C_RESET} removing {}: {e}", t.display());
            return ExitCode::FAILURE;
        }
        freed += size;
        removed.push((t, size));
    }
    // Cargo's output of a project whose path the linker cannot take.
    if (cache || all)
        && let Some(d) = krate_build::rustapi::outside_cache(&root).filter(|d| d.is_dir())
    {
        let size = dir_size(&d);
        if let Err(e) = std::fs::remove_dir_all(&d) {
            eprintln!("{C_RED}Clean error:{C_RESET} removing {}: {e}", d.display());
            return ExitCode::FAILURE;
        }
        freed += size;
        removed.push((d, size));
    }
    if removed.is_empty() {
        println!("{C_BOLD}{C_GREEN}  Nothing to clean.{C_RESET}");
        return ExitCode::SUCCESS;
    }
    for (dir, size) in &removed {
        let rel = dir
            .strip_prefix(&root)
            .map_or_else(|_| dir.display().to_string(), krate_build::check::site_rel);
        println!(
            "  {C_GREEN}+{C_RESET} Removed {rel} {C_GRAY}({}){C_RESET}",
            format_bytes(*size)
        );
    }
    println!("{C_BOLD}{C_GREEN}  Freed {}{C_RESET}", format_bytes(freed));
    ExitCode::SUCCESS
}

/// The project's package manager: package.json's packageManager, else
/// the nearest lock file, else npm.
fn package_manager(root: &Path) -> String {
    if let Ok(t) = std::fs::read_to_string(root.join("package.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&t)
        && let Some(pm) = v.get("packageManager").and_then(|p| p.as_str())
    {
        let name = pm.split('@').next().unwrap_or("");
        if matches!(name, "npm" | "pnpm" | "yarn" | "bun") {
            return name.to_owned();
        }
    }
    let locks = [
        ("pnpm-lock.yaml", "pnpm"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
        ("npm-shrinkwrap.json", "npm"),
    ];
    let mut dir = Some(root);
    while let Some(d) = dir {
        for (f, pm) in locks {
            if d.join(f).exists() {
                return pm.to_owned();
            }
        }
        dir = d.parent();
    }
    "npm".into()
}

/// The @krate/* packages under root/node_modules, sorted by name.
fn krate_packages(root: &Path) -> Vec<(String, String)> {
    let Ok(rd) = std::fs::read_dir(root.join("node_modules/@krate")) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = rd
        .flatten()
        .filter_map(|e| {
            let t = std::fs::read_to_string(e.path().join("package.json")).ok()?;
            let v: serde_json::Value = serde_json::from_str(&t).ok()?;
            Some((
                v["name"].as_str()?.to_owned(),
                v["version"].as_str().unwrap_or("").to_owned(),
            ))
        })
        .collect();
    out.sort();
    out
}

fn tool_version(name: &str, arg: &str) -> String {
    std::process::Command::new(name)
        .arg(arg)
        .output()
        .or_else(|e| {
            if cfg!(windows) && e.kind() == std::io::ErrorKind::NotFound {
                std::process::Command::new("cmd")
                    .args(["/C", name, arg])
                    .output()
            } else {
                Err(e)
            }
        })
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_owned()
        })
        .unwrap_or_default()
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
    match p.strip_prefix(root) {
        Ok(r) => {
            let s = krate_build::check::site_rel(r);
            if s.is_empty() { ".".into() } else { s }
        }
        Err(_) => p.display().to_string(),
    }
}

/// `krate info [dir] [--json]`: a paste-ready environment report.
pub fn info(argv: &[String]) -> ExitCode {
    let root = match project_root(argv) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let pm = package_manager(&root);
    let mut rep = serde_json::Map::new();
    rep.insert("krate".into(), env!("CARGO_PKG_VERSION").into());
    rep.insert("implementation".into(), "rust".into());
    rep.insert("os".into(), std::env::consts::OS.into());
    rep.insert("arch".into(), go_arch().into());
    let node = tool_version("node", "--version")
        .trim_start_matches('v')
        .to_owned();
    if !node.is_empty() {
        rep.insert("node".into(), node.into());
    }
    rep.insert("packageManager".into(), pm.clone().into());
    let pmv = tool_version(&pm, "--version");
    if !pmv.is_empty() {
        rep.insert("packageManagerVersion".into(), pmv.into());
    }
    let pkgs = krate_packages(&root);
    if !pkgs.is_empty() {
        rep.insert(
            "packages".into(),
            pkgs.iter()
                .map(|(n, v)| serde_json::json!({"name": n, "version": v}))
                .collect(),
        );
    }
    rep.insert("project".into(), short_path(&root).into());
    let mut args: Vec<String> = argv.iter().filter(|a| *a != "--json").cloned().collect();
    if positional(&args).is_none() {
        args.push(root.display().to_string());
    }
    match load(&args) {
        Err(e) => {
            rep.insert("configError".into(), e.trim().into());
        }
        Ok(l) => {
            let cfg = &l.config;
            let b = krate_build::Builder::for_project(&root, cfg.clone());
            let mut c = serde_json::Map::new();
            c.insert(
                "file".into(),
                short_path(&root.join("krate.config.ts")).into(),
            );
            c.insert(
                "output".into(),
                if cfg.output.is_empty() {
                    "auto".into()
                } else {
                    cfg.output.clone().into()
                },
            );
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
            rep.insert("config".into(), serde_json::Value::Object(c));
        }
    }
    if has(argv, "--json") {
        println!(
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
    println!("### Krate environment\n");
    println!("- krate: v{} (rust)", val("krate"));
    println!("- OS: {}/{}", val("os"), val("arch"));
    println!("- Node: {}", val("node"));
    println!(
        "- Package manager: {} {}",
        val("packageManager"),
        val("packageManagerVersion")
    );
    if pkgs.is_empty() {
        println!("- @krate packages: none installed in node_modules");
    } else {
        println!("- @krate packages:");
        for (n, v) in &pkgs {
            println!("  - {n} {v}");
        }
    }
    println!("- Project: {}", val("project"));
    if let Some(e) = rep.get("configError").and_then(|v| v.as_str()) {
        println!("- Config: failed to load: {e}");
    } else if let Some(c) = rep.get("config") {
        println!("- Config: {}", c["file"].as_str().unwrap_or(""));
        println!("  - output: {}", c["output"].as_str().unwrap_or(""));
        println!(
            "  - pagesDir: {}, outDir: {}",
            c["pagesDir"].as_str().unwrap_or(""),
            c["outDir"].as_str().unwrap_or("")
        );
        if let Some(bp) = c.get("basePath").and_then(|v| v.as_str()) {
            println!("  - basePath: {bp}");
        }
        if let Some(p) = c.get("plugins").and_then(|v| v.as_array()) {
            let names: Vec<&str> = p.iter().filter_map(|x| x.as_str()).collect();
            println!("  - plugins: {}", names.join(", "));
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
pub fn doctor(argv: &[String]) -> ExitCode {
    let root = match project_root(argv) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{C_RED}Doctor error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let fix = has(argv, "--fix");
    println!("{C_BOLD}Krate doctor{C_RESET}\n");
    println!("  krate        v{} (rust)", env!("CARGO_PKG_VERSION"));
    println!("  os/arch      {}/{}", std::env::consts::OS, go_arch());
    println!("  project      {}", root.display());
    let mut problems = 0;
    let mut args: Vec<String> = argv.iter().filter(|a| *a != "--fix").cloned().collect();
    if positional(&args).is_none() {
        args.push(root.display().to_string());
    }
    let loaded = load(&args);
    let mut ignore = vec![".krate".to_owned()];
    match &loaded {
        Err(e) => {
            problems += 1;
            println!("  {C_RED}x config{C_RESET}     {}", e.trim());
        }
        Ok(l) => {
            for w in l.stderr.lines().filter(|w| !w.trim().is_empty()) {
                println!("  {C_YELLOW}! config{C_RESET}     {}", w.trim());
            }
            let b = krate_build::Builder::for_project(&root, l.config.clone());
            println!(
                "  {C_GREEN}+ config{C_RESET}     {}",
                root.join("krate.config.ts").display()
            );
            let out = if l.config.output.is_empty() {
                "auto (static pages; SSR/ISR/streaming where a page opts in)".to_owned()
            } else {
                l.config.output.clone()
            };
            println!("  output       {out}");
            println!("  pages        {}", rel_or_dash(&root, &b.pages_dir()));
            println!("  outDir       {}", rel_or_dash(&root, &b.out_dir()));
            let bp = l.config.base_url_path();
            if !bp.is_empty() {
                println!("  basePath     {bp}");
            }
            if let Ok(rel) = b.out_dir().strip_prefix(&root) {
                let r = krate_build::check::site_rel(rel);
                if !r.is_empty() && !r.starts_with("..") {
                    ignore.push(r);
                }
            }
        }
    }
    let node = tool_version("node", "--version");
    if node.is_empty() {
        println!(
            "  {C_GRAY}- node{C_RESET}       not found (API/SSR sidecar + generateStaticParams)"
        );
    } else {
        println!(
            "  {C_GREEN}+ node{C_RESET}       available (API/SSR sidecar + generateStaticParams)"
        );
    }
    // Go builds the Go API routes (src/api/*.go); Go components are not
    // part of krate-rs.
    let go = tool_version("go", "version");
    if go.is_empty() {
        println!("  {C_GRAY}- go{C_RESET}         not found (optional; only for src/api/*.go)");
    } else {
        println!("  {C_GREEN}+ go{C_RESET}         available (Go API routes)");
        println!("             {go}");
    }
    let api_go = count_go_files(&root.join("src/api"));
    if api_go > 0 {
        println!("  go api       {api_go} file(s) under src/api");
        if let Some(v) = module_go_version(&root) {
            println!("  go.mod       go {v}");
        }
        if root.join(".krate/goext/go.mod").is_file() {
            println!("  {C_GREEN}+ goext{C_RESET}      vendored (.krate/goext)");
        } else {
            println!(
                "  {C_GRAY}- goext{C_RESET}      not vendored yet (the next build writes .krate/goext)"
            );
        }
    }
    let api_rs = krate_build::rustapi::route_files(&root).len();
    let rust = krate_build::rustapi::cargo_version(&root);
    match &rust {
        Ok(v) => {
            println!("  {C_GREEN}+ cargo{C_RESET}      available (Rust API routes)");
            println!("             {v}");
        }
        Err(e) if api_rs > 0 => {
            problems += 1;
            println!(
                "  {C_RED}x cargo{C_RESET}      {e}; src/api/*.rs needs it (https://rustup.rs)"
            );
        }
        Err(_) => {
            println!("  {C_GRAY}- cargo{C_RESET}      not found (optional; only for src/api/*.rs)");
        }
    }
    let mut fixes: Vec<Fix> = Vec::new();
    if api_rs > 0 {
        println!("  rust api     {api_rs} file(s) under src/api");
        let has = |d: &Path| d.join("Cargo.toml").is_file();
        if has(&root) || has(&root.join("src/api")) {
            println!("  {C_GREEN}+ Cargo.toml{C_RESET}");
        } else {
            println!(
                "  {C_YELLOW}! Cargo.toml{C_RESET} none: the routes build, but rust-analyzer and `cargo add` need one"
            );
            fixes.push(Fix::CargoToml);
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
            println!("  {C_GREEN}+ node{C_RESET}       {node}");
        } else {
            println!("  {C_YELLOW}! node{C_RESET}       {node} (Krate sidecars need Node 20+)");
        }
    }
    match std::fs::read_to_string(root.join("node_modules/@krate/core/package.json")) {
        Ok(t) => {
            println!("  {C_GREEN}+ deps{C_RESET}       @krate/core present");
            let v = serde_json::from_str::<serde_json::Value>(&t)
                .ok()
                .and_then(|v| v["version"].as_str().map(str::to_owned))
                .unwrap_or_default();
            if !v.is_empty() && v != env!("CARGO_PKG_VERSION") {
                println!(
                    "  {C_YELLOW}! deps{C_RESET}       @krate/core is v{v} but this krate binary is v{}; reinstall, or run the binary from node_modules/.bin",
                    env!("CARGO_PKG_VERSION")
                );
            }
        }
        Err(_) => println!(
            "  {C_GRAY}- deps{C_RESET}       @krate/core not found (run your package manager install)"
        ),
    }
    let cache = root.join(".krate/cache");
    match std::fs::create_dir_all(&cache) {
        Err(e) => {
            problems += 1;
            println!(
                "  {C_RED}x cache{C_RESET}      cannot create {}: {e}",
                cache.display()
            );
        }
        Ok(()) => {
            let probe = cache.join(".doctor-write-test");
            match std::fs::write(&probe, "ok") {
                Ok(()) => {
                    let _ = std::fs::remove_file(&probe);
                    println!(
                        "  {C_GREEN}+ cache{C_RESET}      writable ({})",
                        cache.display()
                    );
                }
                Err(e) => {
                    problems += 1;
                    println!("  {C_RED}x cache{C_RESET}      not writable: {e}");
                }
            }
        }
    }
    for name in ["tsconfig.json", "krate.state.json"] {
        if root.join(name).exists() {
            println!("  {C_GREEN}+ {name}{C_RESET}");
        } else {
            println!("  {C_GRAY}- {name}{C_RESET} (none)");
        }
    }
    let missing = gitignore_missing(&root, &ignore);
    if !missing.is_empty() {
        println!(
            "  {C_YELLOW}! gitignore{C_RESET}  {} not listed in .gitignore",
            missing.join(", ")
        );
        fixes.push(Fix::Gitignore(missing));
    }
    if fixes.is_empty() {
        if fix {
            println!("\n  Nothing to fix.");
        }
    } else if fix {
        println!("\n  Fixing {} issue(s):", fixes.len());
        for f in &fixes {
            match f.apply(&root) {
                Ok(()) => println!("    {C_GREEN}+{C_RESET} {}", f.done()),
                Err(e) => {
                    problems += 1;
                    println!("    {C_RED}x{C_RESET} {}: {e}", f.name());
                }
            }
        }
    } else {
        println!(
            "\n  {} issue(s) can be fixed automatically; run `krate doctor --fix`:",
            fixes.len()
        );
        for f in &fixes {
            println!("    - {}", f.problem());
        }
    }
    if problems > 0 {
        eprintln!("\n{C_RED}Doctor found {problems} problem(s).{C_RESET}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// What `krate doctor --fix` repairs.
enum Fix {
    Gitignore(Vec<String>),
    /// The manifest rust-analyzer finds the API routes through.
    CargoToml,
}

impl Fix {
    fn name(&self) -> &'static str {
        match self {
            Fix::Gitignore(_) => "gitignore",
            Fix::CargoToml => "Cargo.toml",
        }
    }

    fn problem(&self) -> String {
        match self {
            Fix::Gitignore(m) => format!("gitignore: .gitignore does not list {}", m.join(", ")),
            Fix::CargoToml => "Cargo.toml: write one for the routes in src/api/*.rs".into(),
        }
    }

    fn done(&self) -> String {
        match self {
            Fix::Gitignore(m) => format!("gitignore: added {} to .gitignore", m.join(", ")),
            Fix::CargoToml => {
                "Cargo.toml: written; run `krate build`, then `cargo add` works and rust-analyzer finds the routes".into()
            }
        }
    }

    fn apply(&self, root: &Path) -> std::io::Result<()> {
        match self {
            Fix::Gitignore(m) => append_gitignore(root, m),
            // Never over a file that appeared meanwhile.
            Fix::CargoToml => std::fs::File::create_new(root.join("Cargo.toml"))
                .and_then(|mut f| f.write_all(krate_build::rustapi::STARTER.as_bytes())),
        }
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

/// Go's `--help` text of the project commands.
pub fn help(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "info" => {
            "Usage: krate info [dir] [--config <path>] [--json]\n\nPrint a paste-ready environment report (OS, Go, Node, package manager, @krate versions, config summary) for bug reports.\n"
        }
        "doctor" => {
            "Usage: krate doctor [dir] [--fix]\n\nPrint a diagnostic summary of the project and toolchain.\n  --fix   Repair what it can: an older @krate/core than this binary, a missing .gitignore entry, a stale .krate cache, a Cargo.toml for src/api/*.rs\n"
        }
        "inspect" => {
            "Usage: krate inspect [dir] [--json]\n\nBuild the site and print its model (routes, sources, modes, deps, outputs).\n"
        }
        "clean" => {
            "Usage: krate clean [dir] [--dist | --cache | --all]\n\nRemove build output (dist) and the compiler cache (.krate/cache), and print the space freed.\n  --dist    Remove only the build output directory\n  --cache   Remove only the compiler cache (.krate/cache)\n  --all     Remove the build output and the whole .krate directory (types, logs, cache)\n"
        }
        "explain" => {
            "Usage: krate explain <code> [--json]\n\nPrint the cause, the fix and a docs link for a diagnostic code, e.g. krate explain KR7110.\n"
        }
        _ => return None,
    })
}

/// `krate init`: provided by the @krate/core npm wrapper (create-krate-app).
pub fn init(cmd: &str) -> ExitCode {
    eprintln!("{C_YELLOW}`krate {cmd}` is provided by the @krate/core npm wrapper.{C_RESET}");
    eprintln!("Run `npx create-krate-app@latest <dir>` or install @krate/core.");
    print!(
        "Usage: krate init [dir] [--template react|krate] [--use-npm|--use-pnpm|--use-yarn|--use-bun] [--skip-install] [--no-git]\n\nScaffold a new Krate project (alias: create).\nProvided by the @krate/core npm wrapper, which delegates to create-krate-app.\n"
    );
    ExitCode::FAILURE
}

/// `krate inspect [dir] [--json]`: builds the site and prints its model:
/// each route with its source, mode, output files and HTML size.
pub fn inspect(argv: &[String]) -> ExitCode {
    let json_out = has(argv, "--json");
    let args: Vec<String> = argv.iter().filter(|a| *a != "--json").cloned().collect();
    let loaded = match load(&args) {
        Ok(l) => l,
        Err(msg) => {
            eprint!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    let root = PathBuf::from(&loaded.root);
    let builder = krate_build::Builder::for_project(&root, loaded.config.clone());
    let report = match builder.build(&krate_build::BuildOptions::default()) {
        Ok(r) => r,
        Err(f) => {
            eprint!("{}", krate_diag::format_diagnostics(&f.diagnostics));
            eprintln!("{C_RED}Build error:{C_RESET} the build failed");
            return ExitCode::FAILURE;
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
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    println!("{C_BOLD}{C_CYAN}  {}{C_RESET}", root.display());
    println!("  {} route(s)\n", routes.len());
    for r in &routes {
        let unbuilt = if r["built"] == false {
            " (unbuilt)"
        } else {
            ""
        };
        println!(
            "  {:<7} {:<44} {}{unbuilt}",
            r["mode"].as_str().unwrap_or(""),
            r["route"].as_str().unwrap_or(""),
            r["source"].as_str().unwrap_or("")
        );
    }
    if !api.is_empty() {
        println!("\n  {} API route(s)\n", api.len());
        for r in &api {
            println!(
                "  {:<7} {:<44} {} {}",
                r.language,
                r.route,
                r.source,
                r.methods.join(", ")
            );
        }
    }
    if !segs.is_empty() {
        println!("\n  {} segment page dir(s)\n", segs.len());
        for (dir, pages) in &segments {
            for (k, src) in pages {
                let label = match *k {
                    "notFound" => "not-found",
                    other => other,
                };
                println!("  {label} {dir:<36} {src}");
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
