//! Go API routes (Go's internal/gohost, API part): `.go` files under the
//! API directory become routes served by a compiled Go host.
//!
//! - Scan: every `.go` file not starting with `_`. A `Handler` function
//!   handles every method; else the `GET`, `POST`, ... functions it defines
//!   are its methods; a file with none is a helper, copied but not routed.
//!   `users/[id].go` is `/api/users/{id}` (a Go ServeMux pattern).
//! - Scaffold: `.krate/goapi` (a module with one package per route and a
//!   `cmd/server` main) and `.krate/goext` (the vendored runtime helpers).
//! - Compile: `go build -buildvcs=false -o .krate/goapi-server ./cmd/server`
//!   (no VCS stamp: it fails inside unrelated repositories), skipped when
//!   nothing changed; compiler errors point at the user's files.
//! - Manifest: `.krate/goapi-routes.json` (`{"routes":[{method, path}]}`),
//!   which the server reads to route requests to the host.
//!
//! Go components (`.go` page components) are not supported (KR8010).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use krate_config::Config;
use krate_diag::Diagnostic;
use serde::{Deserialize, Serialize};

const GOEXT_MODULE: &str = "github.com/kratejs/krate/packages/compiler";
const GOEXT_RUNTIME: &str = "github.com/kratejs/krate/packages/compiler/goext/runtime";
const DEFAULT_MODULE: &str = "krate-goapi";
const METHODS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "OPTIONS", "HEAD"];

const KRATE_SRC: &str = include_str!("../../../packages/compiler/goext/krate/krate.go");
const KRATE_REQUEST_SRC: &str = include_str!("../../../packages/compiler/goext/krate/request.go");
const KRATE_REVALIDATE_SRC: &str =
    include_str!("../../../packages/compiler/goext/krate/revalidate.go");
const RUNTIME_SRC: &str = include_str!("../../../packages/compiler/goext/runtime/runtime.go");

/// One manifest entry: `method` is empty for a `Handler` route.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RouteEntry {
    pub method: String,
    pub path: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub routes: Vec<RouteEntry>,
}

/// `<root>/.krate/goapi-routes.json`.
pub fn manifest_path(root: &Path) -> PathBuf {
    root.join(".krate").join("goapi-routes.json")
}

/// `<root>/.krate/goapi-server` (`.exe` on Windows).
pub fn binary_path(root: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "goapi-server.exe"
    } else {
        "goapi-server"
    };
    root.join(".krate").join(name)
}

fn module_dir(root: &Path) -> PathBuf {
    root.join(".krate").join("goapi")
}

fn goext_dir(root: &Path) -> PathBuf {
    root.join(".krate").join("goext")
}

/// Reads the manifest (None when absent or unreadable).
pub fn load_manifest(root: &Path) -> Option<Vec<RouteEntry>> {
    let data = std::fs::read(manifest_path(root)).ok()?;
    serde_json::from_slice::<Manifest>(&data)
        .ok()
        .map(|m| m.routes)
}

/// The API directory Go routes are read from (`go.apiDirs[0]`, else
/// `src/api`), or None when Go or its API routes are off.
pub fn api_dir(root: &Path, cfg: &Config) -> Option<PathBuf> {
    let g = &cfg.go;
    if g.enabled == Some(false) || g.api_enabled == Some(false) {
        return None;
    }
    Some(match g.api_dirs.first() {
        Some(d) if Path::new(d).is_absolute() => PathBuf::from(d),
        Some(d) => root.join(d),
        None => root.join("src/api"),
    })
}

/// Every `.go` file under `dir` whose name does not start with `_`, sorted.
pub fn scan_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "go")
                && !e.file_name().to_string_lossy().starts_with('_')
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

/// Whether the project has Go API route sources.
pub fn has_sources(root: &Path, cfg: &Config) -> bool {
    api_dir(root, cfg).is_some_and(|d| !scan_files(&d).is_empty())
}

/// The name of a Go source's package clause.
fn package_name(src: &str) -> Option<String> {
    let mut rest = src;
    loop {
        let t = rest.trim_start();
        if let Some(r) = t.strip_prefix("//") {
            rest = r.split_once('\n').map_or("", |x| x.1);
        } else if let Some(r) = t.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |x| x.1);
        } else if let Some(r) = t.strip_prefix("package") {
            let r = r.trim_start_matches([' ', '\t']);
            let name: String = r
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            return (!name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()))
                .then_some(name);
        } else {
            return None;
        }
    }
}

/// `src` with comments and string literals blanked (offsets kept), so a
/// scan for top-level declarations is not fooled by them.
fn code_only(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = b[i..]
                    .iter()
                    .position(|c| *c == b'\n')
                    .map_or(b.len(), |n| i + n);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                blank(&mut out, i, end);
                i = end;
            }
            b'`' => {
                let end = b[i + 1..]
                    .iter()
                    .position(|c| *c == b'`')
                    .map_or(b.len(), |n| i + 1 + n + 1);
                blank(&mut out, i, end);
                i = end;
            }
            q @ (b'"' | b'\'') => {
                let mut j = i + 1;
                while j < b.len() && b[j] != q && b[j] != b'\n' {
                    if b[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let end = (j + 1).min(b.len());
                blank(&mut out, i, end);
                i = end;
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// The handler names a route file defines (Go's RouteMethods):
/// `["Handler"]`, else the HTTP method functions in registration order.
/// Only top-level functions without a receiver count.
pub fn route_methods(src: &str) -> Vec<String> {
    let code = code_only(src);
    let mut defined = std::collections::BTreeSet::new();
    for line in code.lines() {
        // Top-level declarations start their line (gofmt).
        let Some(rest) = line.strip_prefix("func") else {
            continue;
        };
        if !rest.starts_with([' ', '\t']) {
            continue;
        }
        let rest = rest.trim_start_matches([' ', '\t']);
        if rest.starts_with('(') {
            continue;
        }
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() {
            defined.insert(name);
        }
    }
    if defined.contains("Handler") {
        return vec!["Handler".into()];
    }
    METHODS
        .iter()
        .filter(|m| defined.contains(**m))
        .map(|m| (*m).to_owned())
        .collect()
}

/// The route pattern of a file relative to the API dir (Go's ParseRoute):
/// `/api/<segments>`, `index` dropped, `[x]` as `{x}`.
pub fn route_path(rel: &Path) -> String {
    let rel = rel.with_extension("");
    let mut segs: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if segs.last().is_some_and(|s| s == "index") {
        segs.pop();
    }
    let mut out = String::from("/api");
    for s in segs.iter().filter(|s| !s.is_empty()) {
        out.push('/');
        match s.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            Some(p) => {
                out.push('{');
                out.push_str(p);
                out.push('}');
            }
            None => out.push_str(s),
        }
    }
    out
}

fn sanitize(s: &str) -> String {
    if s.is_empty() {
        return "_".into();
    }
    let mut out = String::new();
    let mut run = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            run = false;
        } else if !run {
            out.push('_');
            run = true;
        }
    }
    out
}

/// One scaffolded route.
struct Route {
    path: String,
    methods: Vec<String>,
    import: String,
    register: String,
}

/// What a build produced.
#[derive(Debug)]
pub struct Built {
    pub routes: usize,
    pub binary: PathBuf,
    pub compiled: bool,
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The go.mod of the generated module and its module path (Go's
/// WriteModule).
fn write_module(
    mod_dir: &Path,
    api_dir: &Path,
    root: &Path,
    cfg: &Config,
) -> std::io::Result<String> {
    let g = &cfg.go;
    let mut module = if g.module.is_empty() {
        DEFAULT_MODULE.to_owned()
    } else {
        g.module.clone()
    };
    for dir in [api_dir.to_path_buf(), root.join("src/components")] {
        let Ok(data) = std::fs::read_to_string(dir.join("go.mod")) else {
            continue;
        };
        let mut text = data.clone();
        if !text.contains(GOEXT_MODULE) {
            text.push_str(&format!(
                "\nrequire {GOEXT_MODULE} v0.0.0\nreplace {GOEXT_MODULE} => ../goext\n"
            ));
        }
        std::fs::write(mod_dir.join("go.mod"), text)?;
        if let Ok(sum) = std::fs::read(dir.join("go.sum")) {
            let _ = std::fs::write(mod_dir.join("go.sum"), sum);
        }
        if let Some(m) = data.lines().find_map(|l| {
            l.trim()
                .strip_prefix("module ")
                .map(|m| m.trim().to_owned())
        }) {
            module = m;
        }
        return Ok(module);
    }
    let mut sb = format!("module {module}\n\n");
    let mut version = "1.25".to_owned();
    if let Ok(data) = std::fs::read_to_string(root.join("go.mod")) {
        let mut kept = Vec::new();
        for line in data.lines() {
            let t = line.trim();
            if t.starts_with("module ") {
                continue;
            }
            if let Some(v) = t.strip_prefix("go ") {
                version = v.trim().to_owned();
                continue;
            }
            // Relative replace targets are two levels further down.
            kept.push(match line.split_once("=>") {
                Some((lhs, rhs)) => {
                    let rhs = rhs.trim_start();
                    if rhs.starts_with("./") || rhs.starts_with("../") {
                        format!("{lhs}=> ../../{}", rhs.trim_start_matches("./"))
                    } else {
                        line.to_owned()
                    }
                }
                None => line.to_owned(),
            });
        }
        sb.push_str(&format!("go {version}\n\n"));
        let directives = kept.join("\n");
        let directives = directives.trim();
        if !directives.is_empty() {
            sb.push_str(directives);
            sb.push_str("\n\n");
        }
        if let Ok(sum) = std::fs::read(root.join("go.sum")) {
            let _ = std::fs::write(mod_dir.join("go.sum"), sum);
        }
    } else {
        sb.push_str(&format!("go {version}\n\n"));
    }
    for d in g.deps.iter().filter(|d| !d.path.is_empty()) {
        sb.push_str(&format!("require {} {}\n", d.path, d.version));
    }
    for e in g.exclude.iter().filter(|e| !e.path.is_empty()) {
        sb.push_str(&format!("exclude {} {}\n", e.path, e.version));
    }
    for r in g.replaces.iter().filter(|r| !r.from.is_empty()) {
        sb.push_str(&format!("replace {} => {}\n", r.from, r.to));
    }
    if !sb.contains(GOEXT_MODULE) {
        sb.push_str(&format!(
            "\nrequire {GOEXT_MODULE} v0.0.0\nreplace {GOEXT_MODULE} => ../goext\n"
        ));
    }
    std::fs::write(mod_dir.join("go.mod"), sb)?;
    Ok(module)
}

fn write_goext(root: &Path) -> std::io::Result<()> {
    let dir = goext_dir(root);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("goext/krate"))?;
    std::fs::create_dir_all(dir.join("goext/runtime"))?;
    std::fs::write(
        dir.join("go.mod"),
        format!("module {GOEXT_MODULE}\n\ngo 1.21\n"),
    )?;
    std::fs::write(dir.join("goext/krate/krate.go"), KRATE_SRC)?;
    std::fs::write(dir.join("goext/krate/request.go"), KRATE_REQUEST_SRC)?;
    std::fs::write(dir.join("goext/krate/revalidate.go"), KRATE_REVALIDATE_SRC)?;
    std::fs::write(dir.join("goext/runtime/runtime.go"), RUNTIME_SRC)
}

/// A root `go.work` for editors (never over a user's own).
fn write_go_work(root: &Path) {
    let path = root.join("go.work");
    if let Ok(d) = std::fs::read_to_string(&path)
        && !d.starts_with("// Code generated by krate")
    {
        return;
    }
    let (has_root, refs_goext, version) = match std::fs::read_to_string(root.join("go.mod")) {
        Ok(d) => (
            true,
            d.contains(GOEXT_MODULE),
            d.lines()
                .find_map(|l| l.trim().strip_prefix("go ").map(|v| v.trim().to_owned()))
                .unwrap_or_else(|| "1.25".into()),
        ),
        Err(_) => (false, false, "1.25".into()),
    };
    let mut b = format!("// Code generated by krate. DO NOT EDIT.\ngo {version}\n\nuse (\n");
    if has_root {
        b.push_str("\t.\n");
    }
    b.push_str("\t.krate/goapi\n");
    if !refs_goext {
        b.push_str("\t.krate/goext\n");
    }
    b.push_str(")\n");
    let _ = std::fs::write(path, b);
}

/// Writes the generated module; the routes and a map from generated files
/// to the user's (for error messages).
fn scaffold(
    root: &Path,
    api_dir: &Path,
    files: &[PathBuf],
    cfg: &Config,
) -> Result<(Vec<Route>, BTreeMap<PathBuf, PathBuf>), String> {
    let mod_dir = module_dir(root);
    let _ = std::fs::remove_dir_all(&mod_dir);
    let io = |e: std::io::Error| format!("writing the Go host module: {e}");
    std::fs::create_dir_all(mod_dir.join("cmd/server")).map_err(io)?;
    let module = write_module(&mod_dir, api_dir, root, cfg).map_err(io)?;
    write_goext(root).map_err(io)?;
    write_go_work(root);
    let mut routes: Vec<Route> = Vec::new();
    let mut src_map = BTreeMap::new();
    for file in files {
        let rel = file.strip_prefix(api_dir).unwrap_or(file);
        let src = std::fs::read_to_string(file)
            .map_err(|e| format!("reading Go API file {}: {e}", file.display()))?;
        if package_name(&src).is_none() {
            return Err(format!(
                "Go API file {} has no package clause",
                file.display()
            ));
        }
        let rel_dir: Vec<String> = rel
            .parent()
            .into_iter()
            .flat_map(|p| p.components())
            .map(|c| sanitize(&c.as_os_str().to_string_lossy()))
            .collect();
        let base = sanitize(
            &rel.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let mut dir = mod_dir.join("routes");
        for d in &rel_dir {
            dir.push(d);
        }
        let methods = route_methods(&src);
        if methods.is_empty() {
            // A helper file: copied, not routed.
            std::fs::create_dir_all(&dir).map_err(io)?;
            let dst = dir.join(format!("{base}.go"));
            std::fs::write(&dst, &src).map_err(io)?;
            src_map.insert(dst, file.clone());
            continue;
        }
        let route_dir = dir.join(&base);
        std::fs::create_dir_all(&route_dir).map_err(io)?;
        let renamed = rename_package(&src);
        let dst = route_dir.join("route.go");
        std::fs::write(&dst, renamed).map_err(io)?;
        src_map.insert(dst, file.clone());
        let n = routes.len();
        let mut import = vec![module.clone(), "routes".into()];
        import.extend(rel_dir.iter().cloned());
        import.push(base.clone());
        let r = Route {
            path: route_path(rel),
            methods,
            import: import.join("/"),
            register: format!("RegisterR{n}"),
        };
        let mut reg = String::from(
            "// Code generated by krate. DO NOT EDIT.\npackage route\n\nimport \"net/http\"\n\n",
        );
        reg.push_str(&format!("func {}(mux *http.ServeMux) {{\n", r.register));
        for m in &r.methods {
            if m == "Handler" {
                reg.push_str(&format!("\tmux.HandleFunc({}, Handler)\n", quote(&r.path)));
            } else {
                reg.push_str(&format!(
                    "\tmux.HandleFunc({}, {m})\n",
                    quote(&format!("{m} {}", r.path))
                ));
            }
        }
        reg.push_str("}\n");
        std::fs::write(route_dir.join("register.go"), reg).map_err(io)?;
        routes.push(r);
    }
    let mut main = format!(
        "// Code generated by krate. DO NOT EDIT.\npackage main\n\nimport (\n\t\"net/http\"\n\n\t{}\n",
        quote(GOEXT_RUNTIME)
    );
    for (i, r) in routes.iter().enumerate() {
        main.push_str(&format!("\troute{i} {}\n", quote(&r.import)));
    }
    main.push_str(")\n\nfunc main() {\n\tmux := http.NewServeMux()\n");
    for (i, r) in routes.iter().enumerate() {
        main.push_str(&format!("\troute{i}.{}(mux)\n", r.register));
    }
    main.push_str("\truntime.Serve(mux)\n}\n");
    std::fs::write(mod_dir.join("cmd/server/main.go"), main).map_err(io)?;
    Ok((routes, src_map))
}

/// The first package clause renamed to `package route`.
fn rename_package(src: &str) -> String {
    let code = code_only(src);
    let mut at = 0;
    for line in code.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("package") && package_name(t).is_some() {
            let start = at + (line.len() - t.len());
            let rest = &t["package".len()..];
            let ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            let ident: usize = rest[ws..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .map(char::len_utf8)
                .sum();
            let end = start + "package".len() + ws + ident;
            return format!("{}package route{}", &src[..start], &src[end..]);
        }
        at += line.len();
    }
    src.to_owned()
}

/// Hashes every file under `dir` (relative paths and contents).
fn dir_hash(dir: &Path, h: &mut blake3::Hasher) {
    let mut files = Vec::new();
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
    }
    walk(dir, &mut files);
    files.sort();
    for f in files {
        h.update(
            f.strip_prefix(dir)
                .unwrap_or(&f)
                .to_string_lossy()
                .as_bytes(),
        );
        h.update(&[0]);
        h.update(&std::fs::read(&f).unwrap_or_default());
        h.update(&[0]);
    }
}

/// Go's `execx.Timeout`: a duration env var (`0`/`off`/`none` disables).
pub fn timeout(var: &str, def: Duration) -> Option<Duration> {
    let v = std::env::var(var).unwrap_or_default();
    let v = v.trim();
    if v.is_empty() {
        return Some(def);
    }
    if matches!(v.to_ascii_lowercase().as_str(), "0" | "off" | "none") {
        return None;
    }
    let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
    let n: f64 = num.parse().ok().unwrap_or(-1.0);
    let secs = match unit {
        "h" => n * 3600.0,
        "m" => n * 60.0,
        "s" => n,
        "ms" => n / 1000.0,
        _ => -1.0,
    };
    Some(if secs >= 0.0 {
        Duration::from_secs_f64(secs)
    } else {
        def
    })
}

/// Runs a command in `dir`, killing it after `limit`: (success, output).
fn run(dir: &Path, args: &[&str], limit: Option<Duration>) -> Result<(bool, String), String> {
    let mut child = Command::new("go")
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("running go {}: {e}", args.join(" ")))?;
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = out.as_mut() {
            let _ = std::io::Read::read_to_string(o, &mut s);
        }
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = std::io::Read::read_to_string(e, &mut s);
        }
        s
    });
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if limit.is_some_and(|l| start.elapsed() > l) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "go {} did not finish within {:?}",
                args.join(" "),
                limit.unwrap_or_default()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = t_out.join().unwrap_or_default() + &t_err.join().unwrap_or_default();
    Ok((status.success(), text))
}

/// Go compiler error lines (`file.go:line[:col]: message`) as
/// diagnostics, with generated paths mapped back to the user's files.
fn diagnostics(output: &str, src_map: &BTreeMap<PathBuf, PathBuf>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(go_at) = line.find(".go:") else {
            continue;
        };
        let file = &line[..go_at + 3];
        let mut rest = line[go_at + 4..].splitn(3, ':');
        let Some(ln) = rest.next().and_then(|n| n.parse::<i64>().ok()) else {
            continue;
        };
        let (col, msg) = match (rest.next(), rest.next()) {
            (Some(c), Some(m)) if c.parse::<i64>().is_ok() => (c.parse().unwrap_or(0), m),
            (Some(m), Some(m2)) => (0, &line[line.len() - m.len() - m2.len() - 1..]),
            (Some(m), None) => (0, m),
            _ => continue,
        };
        let mut file = file.to_owned();
        for (generated, orig) in src_map {
            let g = generated.to_string_lossy();
            if file == g || g.ends_with(&format!("/{file}")) || file.ends_with(g.as_ref()) {
                file = orig.to_string_lossy().into_owned();
                break;
            }
        }
        out.push(
            Diagnostic::error(msg.trim().to_owned())
                .with_span(file, ln, col)
                .with_hint("Go host build"),
        );
    }
    out
}

/// Scaffolds, compiles (unless unchanged) and writes the manifest. Ok(None)
/// when there are no Go API sources (a stale manifest is removed).
pub fn build(root: &Path, cfg: &Config) -> Result<Option<Built>, Vec<Diagnostic>> {
    let Some(api_dir) = api_dir(root, cfg) else {
        return Ok(None);
    };
    let files = scan_files(&api_dir);
    if files.is_empty() {
        let _ = std::fs::remove_file(manifest_path(root));
        return Ok(None);
    }
    let fail = |m: String| vec![Diagnostic::error(m)];
    let (routes, src_map) = scaffold(root, &api_dir, &files, cfg).map_err(fail)?;
    let mut entries = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for r in &routes {
        for m in &r.methods {
            if !seen.insert(format!("{m} {}", r.path)) {
                return Err(fail(format!(
                    "duplicate Go API route {:?} (files map to the same path)",
                    r.path
                )));
            }
            entries.push(RouteEntry {
                method: if m == "Handler" {
                    String::new()
                } else {
                    m.clone()
                },
                path: r.path.clone(),
            });
        }
    }
    entries.sort_by(|a, b| (&a.path, &a.method).cmp(&(&b.path, &b.method)));
    let bin = binary_path(root);
    let mod_dir = module_dir(root);
    let mut h = blake3::Hasher::new();
    dir_hash(&mod_dir, &mut h);
    dir_hash(&goext_dir(root), &mut h);
    h.update(
        krate_config::json::marshal(&krate_config::gotype::GoType::encode(&cfg.go)).as_bytes(),
    );
    h.update(env!("CARGO_PKG_VERSION").as_bytes());
    if let Ok(exe) = std::env::current_exe()
        && let Ok(m) = std::fs::metadata(exe)
    {
        h.update(&m.len().to_le_bytes());
    }
    let key = h.finalize().to_hex().to_string();
    let key_path = root.join(".krate/cache/goapi/key");
    let fresh = bin.is_file() && std::fs::read_to_string(&key_path).is_ok_and(|k| k.trim() == key);
    if !fresh {
        if Command::new("go").arg("version").output().is_err() {
            return Err(fail(
                "Go routes require the Go toolchain: go was not found on PATH".into(),
            ));
        }
        let _doing = krate_diag::progress::phase("Go API routes", None);
        if cfg.go.tidy == Some(true) {
            let (ok, out) = run(
                &mod_dir,
                &["mod", "tidy"],
                timeout("KRATE_GOAPI_TIDY_TIMEOUT", Duration::from_secs(600)),
            )
            .map_err(fail)?;
            if !ok {
                return Err(fail(format!("go mod tidy failed:\n{out}")));
            }
        }
        let bin_s = bin.to_string_lossy().into_owned();
        let (ok, out) = run(
            &mod_dir,
            &["build", "-buildvcs=false", "-o", &bin_s, "./cmd/server"],
            timeout("KRATE_GOAPI_TIMEOUT", Duration::from_secs(900)),
        )
        .map_err(fail)?;
        if !ok {
            let mut text = out.clone();
            for (generated, orig) in &src_map {
                text = text.replace(
                    generated.to_string_lossy().as_ref(),
                    orig.to_string_lossy().as_ref(),
                );
            }
            let mut d = diagnostics(&out, &src_map);
            if d.is_empty() {
                d.push(Diagnostic::error(format!(
                    "compiling Go host failed (add go.deps/go.replaces or go.tidy for third-party modules):\n{}",
                    text.trim_end()
                )));
            }
            return Err(d);
        }
        if let Some(dir) = key_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&key_path, &key);
    }
    let manifest = serde_json::to_string_pretty(&Manifest {
        routes: entries.clone(),
    })
    .unwrap_or_default();
    if let Some(dir) = manifest_path(root).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(manifest_path(root), manifest)
        .map_err(|e| fail(format!("writing the Go API manifest: {e}")))?;
    Ok(Some(Built {
        routes: entries.len(),
        binary: bin,
        compiled: !fresh,
    }))
}

/// Sets the project up for editors that resolve the helper imports of Go
/// API routes (`krate go:init`): the helper module under `.krate/goext`, a
/// `go.mod` when there is none, `go.work` and the generated types in the
/// tsconfig. Returns a note for each step.
pub fn init_workspace(root: &Path) -> std::io::Result<Vec<String>> {
    let mut notes = Vec::new();
    write_goext(root)?;
    let go_mod = root.join("go.mod");
    if go_mod.exists() {
        notes.push("kept existing go.mod".to_owned());
    } else {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let module = module_name(&name);
        std::fs::write(
            &go_mod,
            format!(
                "module {module}\n\ngo {}\n\nrequire {GOEXT_MODULE} v0.0.0\n\nreplace {GOEXT_MODULE} => ./.krate/goext\n",
                installed_go().unwrap_or_else(|| "1.25".into())
            ),
        )?;
        notes.push(format!("wrote go.mod (module {module})"));
    }
    // go refuses a workspace that names a directory without a module, and
    // the host module is written by the first build.
    let host = module_dir(root).join("go.mod");
    if !host.exists() {
        std::fs::create_dir_all(module_dir(root))?;
        std::fs::write(&host, format!("module {DEFAULT_MODULE}\n\ngo 1.21\n"))?;
    }
    let work = std::fs::read_to_string(root.join("go.work")).unwrap_or_default();
    if work.is_empty() || work.starts_with("// Code generated by krate") {
        write_go_work(root);
        notes.push("wrote go.work".into());
    } else {
        notes.push("kept your go.work".into());
    }
    let tsconfig = root.join("tsconfig.json");
    if let Ok(text) = std::fs::read_to_string(&tsconfig) {
        notes.push(match include_types(&text) {
            Ok(None) => "tsconfig already includes .krate/types".into(),
            Ok(Some(text)) => {
                std::fs::write(&tsconfig, text)?;
                "added .krate/types to tsconfig include".into()
            }
            Err(()) => "tsconfig: not plain JSON; add \".krate/types\" to include manually".into(),
        });
    }
    Ok(notes)
}

/// A module path made of a lower-case directory name.
fn module_name(dir: &str) -> String {
    let mut out = String::new();
    for c in dir.chars() {
        if matches!(c, 'a'..='z' | '0'..='9' | '.' | '_' | '-') {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    match out.trim_matches(['-', '.']) {
        "" => "krate-app".into(),
        m => m.into(),
    }
}

/// The version of the Go toolchain on PATH ("1.26.1").
fn installed_go() -> Option<String> {
    let out = Command::new("go")
        .args(["env", "GOVERSION"])
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout);
    let v = v.trim().strip_prefix("go")?;
    v.bytes()
        .all(|b| b.is_ascii_digit() || b == b'.')
        .then(|| v.to_owned())
        .filter(|v| !v.is_empty())
}

/// A tsconfig with `.krate/types` in `include`, or None when it is there.
/// Without `include` TypeScript takes every file, so that is written out
/// too. Err for a file with comments, which would be lost.
fn include_types(text: &str) -> Result<Option<String>, ()> {
    const TYPES: &str = ".krate/types";
    let mut doc: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| ())?;
    let include = match doc.get_mut("include") {
        Some(serde_json::Value::Array(a)) => a,
        Some(_) => return Err(()),
        None => doc
            .entry("include")
            .or_insert_with(|| serde_json::json!(["**/*"]))
            .as_array_mut()
            .ok_or(())?,
    };
    if include.iter().any(|v| v == TYPES) {
        return Ok(None);
    }
    include.push(TYPES.into());
    serde_json::to_string_pretty(&doc)
        .map(|s| Some(s + "\n"))
        .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_init_writes_a_workspace_once() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("My Site \u{e9}");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("tsconfig.json"), r#"{"include":["src"]}"#).unwrap();
        let notes = init_workspace(&root).unwrap();
        assert_eq!(
            notes,
            [
                "wrote go.mod (module my-site)",
                "wrote go.work",
                "added .krate/types to tsconfig include"
            ]
        );
        let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap();
        assert!(read("go.mod").contains(&format!("replace {GOEXT_MODULE} => ./.krate/goext")));
        assert!(read(".krate/goext/goext/krate/krate.go").contains("package krate"));
        assert!(read("go.work").contains("\t.krate/goapi\n"));
        assert!(root.join(".krate/goapi/go.mod").exists());
        assert!(read("tsconfig.json").contains("\".krate/types\""));
        let before = (read("go.mod"), read("tsconfig.json"));
        std::fs::write(root.join("go.work"), "go 1.25\n").unwrap();
        let notes = init_workspace(&root).unwrap();
        assert_eq!(
            notes,
            [
                "kept existing go.mod",
                "kept your go.work",
                "tsconfig already includes .krate/types"
            ]
        );
        assert_eq!((read("go.mod"), read("tsconfig.json")), before);
        assert_eq!(read("go.work"), "go 1.25\n");
    }

    #[test]
    fn a_tsconfig_keeps_what_it_includes() {
        assert_eq!(include_types("{ // c\n }"), Err(()));
        let all = include_types("{}").unwrap().unwrap();
        assert!(all.contains("\"**/*\""), "{all}");
        assert_eq!(module_name("\u{e9}"), "krate-app");
    }

    #[test]
    fn routes_and_methods_follow_go() {
        assert_eq!(route_path(Path::new("test.go")), "/api/test");
        assert_eq!(route_path(Path::new("users/[id].go")), "/api/users/{id}");
        assert_eq!(route_path(Path::new("index.go")), "/api");
        assert_eq!(route_path(Path::new("v1/index.go")), "/api/v1");
        let src = "package api\n\n// func GET() in a comment\nvar s = \"func POST(\"\nfunc (x T) PUT() {}\nfunc GET(w http.ResponseWriter, r *http.Request) {}\nfunc DELETE(w, r) {}\nfunc helper() {}\n";
        assert_eq!(route_methods(src), ["GET", "DELETE"]);
        assert_eq!(
            route_methods("package api\nfunc GET() {}\nfunc Handler() {}\n"),
            ["Handler"]
        );
        assert!(route_methods("package api\nfunc helper() {}\n").is_empty());
        assert_eq!(
            package_name("// c\n/* x */\npackage api\n").as_deref(),
            Some("api")
        );
        assert_eq!(package_name("func main() {}"), None);
        assert_eq!(
            rename_package("// doc\npackage api // trailing\n\nfunc GET() {}\n"),
            "// doc\npackage route // trailing\n\nfunc GET() {}\n"
        );
        assert_eq!(sanitize("a-b.c"), "a_b_c");
        assert_eq!(sanitize("[id]"), "_id_");
    }

    #[test]
    fn compiler_errors_point_at_the_user_file() {
        let mut m = BTreeMap::new();
        m.insert(
            PathBuf::from("/p/.krate/goapi/routes/test/route.go"),
            PathBuf::from("/p/src/api/test.go"),
        );
        let d = diagnostics(
            "# krate-goapi/routes/test\nroutes/test/route.go:7:2: undefined: nope\n",
            &m,
        );
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].file, "/p/src/api/test.go");
        assert_eq!((d[0].line, d[0].col), (7, 2));
        assert_eq!(d[0].message, "undefined: nope");
    }
}
