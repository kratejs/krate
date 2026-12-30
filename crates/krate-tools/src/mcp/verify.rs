//! Shared request planner and evidence store for the CLI and MCP.
use super::browser::StaticServer;
use super::service::Service;
use super::tools::{ToolResult, error, json_result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const DRIVER: &str = concat!(
    include_str!("assets/playwright.js"),
    "\n",
    include_str!("assets/verify.js")
);
const DEFAULTS: &[(u32, u32)] = &[
    (320, 740),
    (360, 800),
    (390, 844),
    (430, 932),
    (768, 1024),
    (1024, 768),
    (1440, 900),
    (844, 390),
];
const MAX_ROUTES: usize = 256;

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub routes: Vec<String>,
    pub route: String,
    pub width: u32,
    pub height: u32,
    pub widths: Vec<u32>,
    pub viewports: Vec<(u32, u32)>,
    pub profile: String,
    pub engine: String,
    pub state: String,
    pub from: String,
    pub ci: bool,
    pub strict: bool,
    pub visual: bool,
    pub view: String,
    pub selector: String,
    pub padding: Option<u32>,
    pub overlay: bool,
    pub text_only: bool,
    pub locale: String,
    pub sample: Option<usize>,
    pub sequential: bool,
    pub run_id: String,
    pub finding_id: String,
    pub finding_ids: Vec<String>,
    pub case_id: String,
    pub compare: bool,
    pub tile: u32,
    #[serde(skip)]
    pub changed_base: Option<String>,
    #[serde(skip)]
    pub port: Option<u16>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Case {
    pub route: String,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_targets: Vec<String>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub version: u8,
    pub run_id: String,
    pub revision: String,
    pub source: String,
    pub coverage: Value,
    pub findings: Vec<Value>,
    pub cases: Vec<Value>,
    pub incomplete: Vec<Value>,
    pub metrics: Value,
    pub vision: Value,
    pub comparison: Value,
    pub omitted: Vec<String>,
    pub suppressed: Vec<Value>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub image: Option<String>,
}
impl Report {
    pub fn code(&self) -> u8 {
        if !self.incomplete.is_empty() {
            2
        } else if self.findings.is_empty() {
            0
        } else {
            1
        }
    }
}
fn valid_route(route: &str) -> bool {
    route.starts_with('/')
        && !route.starts_with("//")
        && route.len() <= 1024
        && !route.contains(['?', '#', '\\', '%', '[', ']'])
        && !route.chars().any(|c| c.is_control() || c.is_whitespace())
        && !route
            .split('/')
            .any(|p| matches!(p, "." | ".." | ".krate" | ".git"))
}
fn viewports(req: &Request) -> Result<Vec<(u32, u32)>, String> {
    let mut sizes = req.viewports.clone();
    let height = |w| {
        if req.height != 0 {
            req.height
        } else {
            DEFAULTS.iter().find(|p| p.0 == w).map_or(800, |p| p.1)
        }
    };
    if req.width > 0 {
        sizes.push((req.width, height(req.width)))
    }
    for &w in &req.widths {
        sizes.push((w, height(w)))
    }
    if sizes.is_empty() {
        if req.view == "sheet" {
            sizes = vec![(360, 800), (768, 1024), (1440, 900)]
        } else if req.visual || req.height > 0 {
            sizes.push((1280, height(1280)))
        } else {
            sizes.extend_from_slice(DEFAULTS)
        }
    }
    let mut seen = BTreeSet::new();
    sizes.retain(|p| seen.insert(*p));
    if sizes.len() > 32
        || sizes.iter().any(|&(w, h)| {
            !(100..=3840).contains(&w) || !(100..=3840).contains(&h) || w * h > 6_000_000
        })
    {
        return Err(
            "Use up to 32 viewports, 100-3840 CSS pixels per side and at most 6 megapixels each."
                .into(),
        );
    }
    Ok(sizes)
}

fn local(root: &Path, path: &Path) -> Result<PathBuf, String> {
    krate_diag::paths::canonicalize(path)
        .ok()
        .filter(|p| p.starts_with(root) && p != root)
        .ok_or_else(|| "Expected an existing project-local path.".into())
}
fn read_json(root: &Path, path: &Path) -> Result<Value, String> {
    let p = local(root, path)?;
    if !p.is_file() || p.metadata().map_or(true, |m| m.len() > 8 << 20) {
        return Err("Verification input is not a regular file under 8 MiB.".into());
    }
    serde_json::from_slice(&std::fs::read(p).map_err(|_| "Cannot read verification input.")?)
        .map_err(|e| format!("Invalid JSON at line {} column {}", e.line(), e.column()))
}
fn scan(dir: &Path, latest: &mut SystemTime, depth: usize) -> Result<(), String> {
    if depth > 64 {
        return Err("Source tree too deep".into());
    }
    for entry in std::fs::read_dir(dir).map_err(|_| "Cannot list project sources")? {
        let e = entry.map_err(|_| "Cannot read directory entry")?;
        let m = e.metadata().map_err(|_| "Cannot inspect source")?;
        *latest = (*latest).max(m.modified().map_err(|_| "Cannot read modification time")?);
        if m.is_dir() && e.file_name() != "node_modules" {
            scan(&e.path(), latest, depth + 1)?
        }
    }
    Ok(())
}
pub fn stamp(root: &Path, out: &Path) -> Result<SystemTime, String> {
    let mut t = build_stamp(root, out)?;
    if let Ok(m) = root
        .join("krate.verify.json")
        .metadata()
        .and_then(|m| m.modified())
    {
        t = t.max(m)
    }
    Ok(t)
}
fn build_stamp(root: &Path, out: &Path) -> Result<SystemTime, String> {
    let mut latest = SystemTime::UNIX_EPOCH;
    for name in [
        "src",
        "public",
        "krate.config.ts",
        "krate.config.js",
        "krate.config.json",
        "krate.config.mjs",
        "krate.config.mts",
        "package.json",
    ] {
        let p = root.join(name);
        if !p.exists() || p.is_symlink() {
            continue;
        }
        if p.is_dir() {
            scan(&p, &mut latest, 0)?
        } else if let Ok(t) = p.metadata().and_then(|m| m.modified()) {
            latest = latest.max(t)
        }
    }
    if let Ok(t) = out
        .join(".krate/manifest.json")
        .metadata()
        .and_then(|m| m.modified())
    {
        latest = latest.max(t)
    }
    Ok(latest)
}

fn changed(root: &Path, base: &str, pages: &[Value]) -> Result<Option<BTreeSet<String>>, String> {
    if base.is_empty() || base.starts_with('-') {
        return Err("Invalid Git base".into());
    }
    let mut selected = BTreeSet::new();
    for args in [
        vec!["diff", "--relative", "--name-only", "-z", base, "--", "."],
        vec![
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--",
            ".",
        ],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|_| "Git unavailable")?;
        if !out.status.success() {
            return Err("Cannot compare against Git base".into());
        }
        for name in String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
        {
            let mut found = false;
            for p in pages.iter().filter(|p| p["source"] == name) {
                if let Some(route) = p["route"].as_str() {
                    selected.insert(route.to_string());
                    found = true
                }
            }
            if !found || !name.starts_with("src/pages/") || name.contains("/_") {
                return Ok(None);
            }
        }
    }
    Ok(Some(selected))
}

/// Persist only public CLI images, with exclusive creation under the project.
pub fn save_image(root: &Path, report: &Report) -> Result<PathBuf, String> {
    use base64::Engine;
    if report.vision["frames"][0]["private"] == true {
        return Err(
            "Private captures cannot be saved. Use an authorised MCP image response.".into(),
        );
    }
    let root = krate_diag::paths::canonicalize(root).map_err(|_| "Invalid project root")?;
    let dir = root.join(".krate");
    if !dir.exists() {
        std::fs::create_dir(&dir).map_err(|_| "Cannot create .krate")?
    }
    let dir = local(&root, &dir)?;
    let path = dir.join(format!("verify-{}.png", report.run_id));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(report.image.as_ref().ok_or("No image available")?)
        .map_err(|_| "Invalid PNG")?;
    std::fs::File::create_new(&path)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|_| "Cannot save image")?;
    Ok(path)
}

fn id() -> String {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).expect("system random");
    b.iter().map(|n| format!("{n:02x}")).collect()
}

fn run_worker(
    root: &Path,
    opts: &Value,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Value, String> {
    let input = serde_json::to_vec(opts).map_err(|e| e.to_string())?;
    if input.len() > 8 << 20 {
        return Err("Case plan exceeds 8 MiB. Select fewer routes.".into());
    }
    // Stream the fixed driver over stdin to stay below Windows command limits.
    // The data crosses the script boundary only as base64.
    use base64::Engine;
    let payload = base64::engine::general_purpose::STANDARD.encode(input);
    let mut cmd = Command::new("node");
    cmd.current_dir(root)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| {
        format!("Cannot start Node.js ({e}). Install Node.js and project Playwright.")
    })?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        stdout.take(32 << 20).read_to_end(&mut b).map(|_| b)
    });
    std::thread::spawn(move || {
        let _ = writeln!(
            stdin,
            "const input = JSON.parse(Buffer.from('{payload}', 'base64').toString('utf8'));"
        )
        .and_then(|_| stdin.write_all(DRIVER.as_bytes()));
    });
    let start = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        let stopped = cancel.load(std::sync::atomic::Ordering::Relaxed);
        if stopped || start.elapsed() > Duration::from_secs(300) {
            #[cfg(unix)]
            if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
                let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(if stopped {
                "Verification cancelled"
            } else {
                "Verification timed out. Select fewer routes."
            }
            .into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let bytes = reader
        .join()
        .map_err(|_| "Worker stopped")?
        .map_err(|_| "Cannot read worker output")?;
    let s = String::from_utf8_lossy(&bytes);
    let v: Value = s.lines().rev().find_map(|line| line.strip_prefix("KRATE_RESULT "))
      .and_then(|s| serde_json::from_str(s.trim()).ok())
      .ok_or("Browser worker stopped without a complete report. Check Node.js and project Playwright.")?;
    if v["missing"].is_string() {
        return Err("Install project Playwright with npm i -D playwright && npx playwright install chromium".into());
    }
    if let Some(e) = v["error"].as_str() {
        return Err(e.to_string());
    }
    Ok(v)
}

/// Drop results from edits that race an active browser sweep.
pub fn watch_once(
    root: &Path,
    out: &Path,
    request: &Request,
    revision: SystemTime,
) -> Result<Option<Report>, String> {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| execute(root, out, request, None, None, None, &cancel));
        while !worker.is_finished() {
            std::thread::sleep(Duration::from_millis(300));
            if stamp(root, out).ok() != Some(revision) {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                return Ok(None);
            }
        }
        worker
            .join()
            .map_err(|_| "Verification worker failed")?
            .map(Some)
    })
}

pub fn run(root: &Path, out: &Path, request: &Request) -> Result<Report, String> {
    execute(root, out, request, None, None, None, &Default::default())
}
fn execute(
    root: &Path,
    out: &Path,
    request: &Request,
    replay: Option<Vec<Case>>,
    before: Option<&str>,
    policy: Option<&super::policy::Policy>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Report, String> {
    let root = &krate_diag::paths::canonicalize(root).map_err(|_| "Missing project root")?;
    let mut r = request.clone();
    if !matches!(r.engine.as_str(), "" | "chromium" | "firefox" | "webkit")
        || !matches!(
            r.profile.as_str(),
            "" | "responsive"
                | "dark"
                | "rtl"
                | "touch"
                | "reduced-motion"
                | "large-text"
                | "long-text"
        )
        || !matches!(r.from.as_str(), "" | "build" | "dev")
        || !matches!(
            r.view.as_str(),
            "" | "sheet" | "crop" | "viewport" | "full" | "compare"
        )
    {
        return Err("Unknown browser, profile, source or view".into());
    }
    if r.state.len() > 80
        || r.locale.len() > 64
        || !r
            .state
            .chars()
            .chain(r.locale.chars())
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(
            "Use a named state or locale with letters, digits, hyphens or underscores".into(),
        );
    }
    if r.profile.is_empty() {
        r.profile = "responsive".into()
    }
    if r.engine.is_empty() {
        r.engine = "chromium".into()
    }
    if r.locale.is_empty() {
        r.locale = "en-US".into()
    }
    if r.view == "compare" && replay.is_none() {
        return Err("Comparison needs a previous MCP viewport runId".into());
    }
    if r.ci && (r.sample.is_some() || r.from == "dev") {
        return Err("CI requires an unsampled build or explicit request-time port".into());
    }
    let dev = if r.ci || r.from == "build" || r.port.is_some() {
        None
    } else {
        super::projtools::dev_record(root)
    };
    if r.from == "dev" && dev.is_none() {
        return Err("No active local Krate dev server.".into());
    }
    let mut server = None;
    let (origin, source) = if let Some(port) = r.port.filter(|p| *p > 0) {
        (format!("http://127.0.0.1:{port}"), "server")
    } else if let Some(rec) = dev {
        let host = if rec["host"] == "::1" || rec["host"] == "[::1]" {
            "[::1]"
        } else {
            "127.0.0.1"
        };
        (format!("http://{host}:{}", rec["port"]), "dev")
    } else {
        let dir = local(root, out)
            .map_err(|_| "No local output. Run krate build or start krate dev first.")?;
        let s = StaticServer::start(dir).map_err(|e| e.to_string())?;
        let url = s.base.clone();
        server = Some(s);
        (url, "build")
    };
    let dev_revision = || -> Result<String, String> {
        let addr = origin
            .trim_start_matches("http://")
            .parse()
            .map_err(|_| "Invalid dev origin")?;
        let (_, body) =
            super::projtools::http_get(addr, "/__krate/status").ok_or("Dev session unavailable")?;
        let v: Value = serde_json::from_str(&body).map_err(|_| "Invalid dev status")?;
        if v["buildOk"] != true || v["busy"].as_u64().unwrap_or_default() > 0 {
            return Err("Dev build pending or failed. Retry after a successful build.".into());
        }
        Ok(v["revision"].to_string())
    };
    let file = root.join("krate.verify.json");
    let config = if file.exists() {
        read_json(root, &file)?
    } else {
        json!({})
    };
    if !config.is_object()
        || config.as_object().unwrap().keys().any(|k| {
            !matches!(
                k.as_str(),
                "contracts" | "states" | "masks" | "suppress" | "fixtures"
            )
        })
    {
        return Err(
            "Expected contracts, states, masks, fixtures or suppress in krate.verify.json".into(),
        );
    }
    for key in ["contracts", "masks", "suppress", "fixtures"] {
        if config.get(key).is_some_and(|v| !v.is_array()) {
            return Err(format!("Expected an array for {key}"));
        }
    }
    for c in config["contracts"].as_array().into_iter().flatten() {
        if !c["route"].as_str().is_some_and(valid_route)
            || c["assert"].as_array().is_none_or(|a| a.is_empty())
        {
            return Err(
                "Invalid contract. Supply a concrete route and nonempty assert list.".into(),
            );
        }
    }
    if config.get("states").is_some_and(|v| !v.is_object()) {
        return Err("Expected an object for states".into());
    }
    if config["masks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|s| s.as_str().is_none_or(str::is_empty))
    {
        return Err("Invalid required privacy masks".into());
    }
    let mut fixture = json!({});
    if r.state.is_empty() {
        r.state = "default".into()
    }
    if r.state != "default" || config["states"].get("default").is_some() {
        fixture = config["states"]
            .get(&r.state)
            .filter(|s| s.is_object())
            .cloned()
            .ok_or("Missing named state in krate.verify.json")?;
    }
    if ["private", "allowCapture"]
        .iter()
        .any(|key| fixture.get(key).is_some_and(|v| !v.is_boolean()))
    {
        return Err("Fixture privacy settings must be boolean".into());
    }
    if fixture.get("masks").is_some_and(|a| {
        a.as_array()
            .is_none_or(|v| v.iter().any(|s| s.as_str().is_none_or(str::is_empty)))
    }) {
        return Err("Invalid fixture masks".into());
    }
    if (fixture["private"] == true || !fixture["storageState"].is_null())
        && r.visual
        && fixture["allowCapture"] != true
    {
        return Err("Private captures require allowCapture in the project state".into());
    }
    if before.is_some() && (fixture["private"] == true || !fixture["storageState"].is_null()) {
        return Err("Private comparisons cannot retain captures".into());
    }
    if let Some(path) = fixture["storageState"].as_str() {
        let file = local(root, &root.join(path))?;
        let relative = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if policy.is_some_and(|p| p.denied(path) || p.denied(&relative)) {
            return Err("Project policy denies the named storage fixture".into());
        }
        fixture["storageState"] = read_json(root, &file)?;
    } else if !fixture["storageState"].is_null() {
        return Err("storageState must name a project-local file".into());
    }
    let manifest = out.join(".krate/manifest.json");
    let data = if manifest.exists() {
        read_json(root, &manifest)?
    } else {
        Value::Null
    };
    // Current manifests have concrete paths plus separate fallback templates.
    // Older builds use route and numeric render modes.
    let mut entries: Vec<Value> = ["pages", "templates"]
        .iter()
        .flat_map(|key| data[*key].as_array().into_iter().flatten().cloned())
        .collect();
    for page in &mut entries {
        if page["path"].is_string() {
            page["route"] = page["path"].clone()
        }
    }
    let pages = entries.as_slice();
    let start = stamp(root, out)?;
    let mut incomplete = vec![];
    let mut warnings = vec![];
    let mut omitted = vec![];
    let mut revision = if let Ok(t) = manifest.metadata().and_then(|m| m.modified()) {
        if (source == "build" || r.ci) && build_stamp(root, out)? > t {
            incomplete.push(json!({"reason":"Sources or configuration newer than build. Rebuild before verification."}))
        }
        format!("{:x}", Sha256::digest(format!("{t:?}{data}")))[..16].to_string()
    } else {
        if r.ci
            || source == "build"
            || r.routes.is_empty() && r.route.is_empty() && replay.is_none()
        {
            return Err(
                "Missing .krate/manifest.json. Run krate build or supply a concrete dev route."
                    .into(),
            );
        }
        format!("{start:?}")
    };
    if source == "dev" {
        revision = dev_revision()?
    }
    if source == "build" && pages.is_empty() {
        return Err("Build manifest has no pages".into());
    }
    if !r.route.is_empty() {
        r.routes.push(r.route.clone())
    }
    let mut routes = BTreeSet::new();
    if r.routes.is_empty() && replay.is_none() {
        let selected = if let Some(base) = &r.changed_base {
            changed(root, base, pages)?
        } else {
            None
        };
        if r.changed_base.is_some() && selected.is_none() {
            warnings.push("Shared or unknown changes. Checking all routes.".into())
        }
        for page in pages {
            let Some(route) = page["route"].as_str() else {
                return Err("Invalid page manifest".into());
            };
            if route.trim_end_matches('/') == "/404" || route.starts_with("/api/") {
                continue;
            }
            if selected.as_ref().is_some_and(|s| !s.contains(route)) {
                omitted.push(route.into());
                continue;
            }
            if route.contains('[') {
                let mut found = false;
                for f in config["fixtures"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|f| f["pattern"] == route)
                {
                    if let Some(path) = f["route"].as_str().filter(|r| valid_route(r)) {
                        routes.insert(path.into());
                        found = true
                    }
                }
                if found {
                    continue;
                }
            }
            if !valid_route(route) {
                incomplete.push(json!({"reason":"Dynamic or invalid route needs a concrete fixture","source":page["source"]}));
                continue;
            }
            routes.insert(route.to_string());
        }
        if pages.is_empty() {
            return Err("Build manifest has no pages".into());
        }
    } else {
        routes.extend(r.routes.iter().cloned())
    }
    if let Some(n) = r.sample {
        if n == 0 {
            return Err("Sample must be positive".into());
        }
        let mut groups = BTreeMap::new();
        for route in &routes {
            let source = pages
                .iter()
                .find(|p| p["route"] == *route)
                .and_then(|p| p["source"].as_str())
                .unwrap_or(route);
            groups
                .entry(source.to_string())
                .or_insert_with(Vec::new)
                .push(route.clone());
        }
        let mut sample = BTreeSet::new();
        for group in groups.values_mut() {
            group.sort_by_key(|s| s.len());
            if sample.len() < n {
                sample.insert(group.pop().unwrap());
            }
        }
        for route in &routes {
            if sample.len() < n {
                sample.insert(route.clone());
            }
        }
        omitted.extend(routes.difference(&sample).cloned());
        routes = sample;
        warnings.push("Sampled routes only".into());
    }
    let sizes = viewports(&r)?;
    if routes.len() > MAX_ROUTES {
        return Err("Over 256 routes. Split the sweep or use --sample.".into());
    }
    let adaptive = replay.is_none()
        && !r.visual
        && r.widths.is_empty()
        && r.viewports.is_empty()
        && r.width == 0
        && r.height == 0;
    let mut cases = replay.unwrap_or_else(|| {
        routes
            .iter()
            .flat_map(|route| {
                sizes.iter().map(move |&(width, height)| Case {
                    route: route.clone(),
                    width,
                    height,
                    prior_targets: vec![],
                })
            })
            .collect()
    });
    if cases.len() > 4096 || cases.iter().any(|c| !valid_route(&c.route)) {
        return Err(
            "Use local concrete routes without query, fragment or traversal (maximum 4096 cases)."
                .into(),
        );
    }
    if r.visual
        && cases
            .iter()
            .map(|c| u64::from(c.width) * u64::from(c.height))
            .sum::<u64>()
            > 10_000_000
    {
        return Err("The capture exceeds the 10 megapixel input budget".into());
    }
    if r.visual && (cases.is_empty() || cases.len() > 4 || cases.len() > 1 && r.view != "sheet") {
        return Err("Capture one case, or up to four with view sheet.".into());
    }
    let selected_count = cases.len();
    cases.retain(|c| {
        let page = pages.iter().find(|p| {
            p["route"]
                .as_str()
                .is_some_and(|v| v.trim_end_matches('/') == c.route.trim_end_matches('/'))
        });
        let reason = if source == "build"
            && page.is_some_and(|p| !p["mode"].is_null() && p["mode"] != "ssg" && p["mode"] != 0)
        {
            Some("Request-time page requires dev or --port")
        } else if !pages.is_empty() && page.is_none() && source == "build" {
            Some("Route absent from build manifest")
        } else {
            None
        };
        if let Some(reason) = reason {
            incomplete
                .push(json!({"route":c.route,"width":c.width,"height":c.height,"reason":reason}));
            false
        } else {
            true
        }
    });
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Verification cancelled".into());
    }
    let mut result = if cases.is_empty() {
        json!({"cases":[],"metrics":{}})
    } else {
        run_worker(
            root,
            &json!({
                "origin": origin, "request": r, "cases": cases, "adaptive": adaptive,
                "contracts": config["contracts"], "fixture": fixture,
                "masks": config["masks"], "before": before
            }),
            cancel,
        )?
    };
    drop(server);
    if stamp(root, out)? != start || source == "dev" && dev_revision().as_ref() != Ok(&revision) {
        incomplete.push(json!({"reason":"Project changed during verification. Replay on the current revision."}))
    }
    if !incomplete.is_empty() {
        result["image"] = Value::Null;
    }
    let run_id = id();
    let Value::Array(mut rows) = result["cases"].take() else {
        return Err("Missing browser cases".into());
    };
    if rows.len() < cases.len() {
        return Err("Browser returned incomplete coverage".into());
    }

    // Keep anonymous or structural locators route-local. Matching an nth-child
    // path across different pages does not prove a shared component.
    let mut groups = BTreeMap::<String, Value>::new();
    let mut suppressed = vec![];
    let mut used = BTreeSet::new();
    let suppressions = config["suppress"].as_array().cloned().unwrap_or_default();
    for (i, row) in rows.iter_mut().enumerate() {
        let case_id = format!("{run_id}-c{i}");
        row["caseId"] = json!(case_id);
        if let Some(page) = pages.iter().find(|p| {
            p["route"].as_str().is_some_and(|s| {
                s.trim_end_matches('/') == row["route"].as_str().unwrap_or("").trim_end_matches('/')
            })
        }) {
            if let Some(s) = page["source"]
                .as_str()
                .filter(|s| !Path::new(s).is_absolute() && !s.contains(".."))
            {
                row["pageSource"] = json!(s)
            }
        }
        row["replay"] = json!({
            "route": row["route"], "width": row["width"], "height": row["height"],
            "profile": r.profile, "engine": r.engine, "state": r.state,
            "locale": r.locale, "strict": r.strict
        });
        if source != "server" {
            row["replay"]["from"] = json!(source)
        } else {
            row["replay"]["port"] = json!(r.port)
        }
        if let Some(reason) = row["reason"].as_str() {
            incomplete.push(json!({"caseId":case_id,"route":row["route"],"width":row["width"],"height":row["height"],"reason":reason}))
        }
        for issue in row["issues"].as_array().into_iter().flatten() {
            let mut key = identity(issue);
            if issue["target"].as_str().is_none_or(|s| !s.starts_with('#')) {
                key.push_str(row["route"].as_str().unwrap_or(""))
            }
            let instance = json!({"caseId":case_id,"pageSource":row["pageSource"],"route":row["route"],"width":row["width"],"height":row["height"],"evidence":issue});
            if let Some((index, s)) = suppressions.iter().enumerate().find(|(_, s)| {
                s["route"] == row["route"]
                    && s["check"] == issue["check"]
                    && s["target"] == issue["target"]
                    && s["owner"].as_str().is_some_and(|v| !v.is_empty())
                    && s["reason"].as_str().is_some_and(|v| !v.is_empty())
                    && (s["expires"].is_null()
                        || s["expires"].as_u64().is_some_and(|v| {
                            v > SystemTime::now()
                                .duration_since(SystemTime::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs()
                        }))
            }) {
                used.insert(index);
                suppressed.push(json!({"instance":instance,"suppression":s}));
                continue;
            }
            let n = groups.len();
            let g = groups.entry(key).or_insert_with(|| {
                json!({
                    "findingId": format!("{run_id}-f{n}"),
                    "check": issue["check"], "target": issue["target"], "instances": []
                })
            });
            g["instances"].as_array_mut().unwrap().push(instance);
        }
    }
    for i in 0..suppressions.len() {
        if !used.contains(&i) {
            warnings.push(format!("Suppression {i} unused, invalid or expired"))
        }
    }
    let mut findings: Vec<_> = groups.into_values().collect();
    for f in &mut findings {
        f["instances"]
            .as_array_mut()
            .unwrap()
            .sort_by_key(|x| x["width"].as_u64());
    }
    let coverage = json!({
        "requested": selected_count,
        "routes": rows.iter().map(|x|x["route"].as_str()).collect::<BTreeSet<_>>().len(),
        "selected": selected_count + rows.len().saturating_sub(cases.len()),
        "executed": rows.len(),
        "reused": 0,
        "incomplete": incomplete.len(),
        "omitted": omitted.len(),
        "unprobed": result["omittedProbes"].as_u64().unwrap_or_default(),
        "sampled": r.sample.is_some(),
        "state": r.state,
        "profile": r.profile,
        "engine": r.engine,
        "browserVersion": result["browserVersion"],
        "locale": r.locale
    });
    Ok(Report {
        version: 1,
        run_id,
        revision,
        source: source.into(),
        coverage,
        findings,
        cases: rows,
        incomplete,
        metrics: result["metrics"].take(),
        vision: result["vision"].take(),
        comparison: Value::Null,
        omitted,
        suppressed,
        warnings,
        image: result["image"].as_str().map(str::to_string),
    })
}
fn identity(issue: &Value) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        issue["check"], issue["target"], issue["relativeTo"], issue["axis"], issue["direction"]
    )
}

#[derive(Default)]
pub(super) struct Runs(VecDeque<(Instant, Request, Report)>);

fn compare(old: &Report, new: &Report) -> Value {
    let mut status = json!({"resolved":[],"persistent":[],"new":[],"inconclusive":[]});
    for skipped in new.incomplete.iter().filter(|i| i["caseId"].is_null()) {
        if let Some(case) = old.cases.iter().find(|c| {
            ["route", "width", "height"]
                .iter()
                .all(|k| c[*k] == skipped[*k])
        }) {
            status["inconclusive"]
                .as_array_mut()
                .unwrap()
                .push(case["caseId"].clone());
        }
    }
    for row in &new.cases {
        let prev = old.cases.iter().find(|r| {
            ["route", "width", "height"]
                .iter()
                .all(|k| r[*k] == row[*k])
        });
        let issues = |v: &Value| {
            v["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .map(identity)
                .collect::<BTreeSet<_>>()
        };
        let now = issues(row);
        let then = prev.map(issues).unwrap_or_default();
        let mut push = |key: &str| {
            status[key]
                .as_array_mut()
                .unwrap()
                .push(row["caseId"].clone())
        };
        if row["reason"].is_string()
            || row["missingPriorTarget"] == true
            || prev.is_none_or(|r| r["reason"].is_string())
            || !new.incomplete.is_empty() && new.incomplete.iter().any(|i| i["route"].is_null())
        {
            push("inconclusive");
            continue;
        }
        let missing = prev.is_some_and(|p| {
            p["assertions"].as_array().into_iter().flatten().any(|a| {
                !row["assertions"].as_array().into_iter().flatten().any(|b| {
                    ["target", "relativeTo", "axis", "box"]
                        .iter()
                        .all(|k| a[*k] == b[*k])
                })
            })
        });
        if missing {
            push("inconclusive");
            continue;
        }
        if !then.is_subset(&now) {
            push("resolved")
        }
        if !now.is_disjoint(&then) {
            push("persistent")
        }
        if !now.is_subset(&then) {
            push("new")
        }
    }
    status
}
impl Service {
    pub(super) fn verify_tool(&mut self, name: &str, a: &Value) -> ToolResult {
        if self.policy.read_only_mode || !self.allowed_tasks().contains("browser") {
            return error(
                "Enable the browser task and disable readOnlyMode for layout verification.",
            );
        }
        match self.run_verify(name, a) {
            Ok(v) => v,
            Err(e) => error(e),
        }
    }
    fn run_verify(&mut self, name: &str, a: &Value) -> Result<ToolResult, String> {
        if self.policy.is_invalid()
            || self.policy.denied("krate.verify.json")
                && self.root.join("krate.verify.json").exists()
        {
            return Err("Project policy denies verification configuration".into());
        }
        let mut req: Request = serde_json::from_value(a.clone())
            .map_err(|_| "Invalid verification arguments. Use the published input schema.")?;
        if a.get("port").is_some() || a.get("storageState").is_some() {
            return Err("Only project-owned verification targets and fixtures are allowed".into());
        }
        let vision = name == "page_vision";
        let recheck = name == "verify_recheck";
        self.verify_runs
            .0
            .retain(|(t, _, _)| t.elapsed() < Duration::from_secs(600));
        let handle = [&req.run_id, &req.finding_id, &req.case_id]
            .into_iter()
            .chain(req.finding_ids.iter())
            .find(|s| !s.is_empty())
            .cloned();
        let mut old = None;
        let mut replay = None;
        if let Some(handle) = handle {
            let (_, prior, report) = self.verify_runs.0.iter()
                .find(|(_, _, r)| handle.split('-').next() == Some(&r.run_id))
                .ok_or("Unknown or expired handle. Supply an explicit route and viewport in this session.")?;
            let mut ids = req.finding_ids.clone();
            if !req.finding_id.is_empty() {
                ids.push(req.finding_id.clone())
            }
            let mut selected = BTreeSet::new();
            for id in ids {
                let f = report
                    .findings
                    .iter()
                    .find(|f| f["findingId"] == id)
                    .ok_or("Unknown finding ID")?;
                for i in f["instances"].as_array().unwrap() {
                    selected.insert(i["caseId"].as_str().unwrap());
                }
                if vision && req.selector.is_empty() {
                    req.selector = f["target"].as_str().unwrap_or("").into()
                }
            }
            if !req.case_id.is_empty() {
                selected.insert(&req.case_id);
            }
            let mut cases = Vec::new();
            for row in &report.cases {
                if selected.is_empty() || selected.contains(row["caseId"].as_str().unwrap()) {
                    let c: Case =
                        serde_json::from_value(row.clone()).map_err(|_| "Invalid case")?;
                    cases.push(c);
                }
            }
            if cases.is_empty() {
                return Err("Unknown case. Supply an explicit route and viewport.".into());
            }
            if vision && req.view == "compare" && prior.view != "viewport" && !prior.view.is_empty()
            {
                return Err("Use a retained unmarked viewport capture for comparison.".into());
            }
            if vision {
                cases.sort_by_key(|c| c.width);
                cases.truncate(1)
            }
            if recheck {
                let routes = cases
                    .iter()
                    .map(|c| c.route.clone())
                    .collect::<BTreeSet<_>>();
                cases = report
                    .cases
                    .iter()
                    .filter(|v| routes.contains(v["route"].as_str().unwrap_or("")))
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect();
            }
            if recheck {
                for c in &mut cases {
                    if let Some(row) = report.cases.iter().find(|row| {
                        row["route"] == c.route
                            && row["width"] == c.width
                            && row["height"] == c.height
                    }) {
                        c.prior_targets = row["issues"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|issue| issue["target"].as_str().map(String::from))
                            .collect();
                    }
                }
            }
            replay = Some(cases);
            req.profile = prior.profile.clone();
            req.engine = prior.engine.clone();
            req.locale = prior.locale.clone();
            req.state = prior.state.clone();
            req.strict = prior.strict;
            req.from = report.source.clone();
            old = Some(report);
        } else if recheck {
            return Err("Supply a runId, caseId or findingId to recheck".into());
        }
        if recheck && req.compare && old.is_some_and(|r| r.image.is_some()) {
            req.visual = true;
            req.view = "compare".into();
        }
        if vision && replay.is_none() && req.routes.is_empty() && req.route.is_empty() {
            req.route = "/".into()
        }
        req.visual = vision || req.visual;
        let before = if req.view == "compare" {
            old.and_then(|r| r.image.as_deref())
        } else {
            None
        };
        let mut report = execute(
            &self.root,
            &self.out_dir_abs(),
            &req,
            replay,
            before,
            Some(&self.policy),
            &self.verify_cancel,
        )?;
        if let Some(old) = old {
            report.comparison = compare(old, &report);
            report.comparison["previousRevision"] = json!(old.revision);
        }
        if req.compare || req.view == "compare" {
            report.comparison["baselineAvailable"] = json!(before.is_some());
        }
        if !report.incomplete.is_empty() {
            report.image = None
        }
        if let Some(prior) = old {
            if req.view == "compare"
                && report.cases.first().is_some_and(|row| {
                    ["scroll", "fonts", "width", "height", "dpr"]
                        .iter()
                        .any(|k| row[*k] != prior.cases[0][*k])
                })
            {
                report.warnings.push(
                    "Scroll position, fonts or viewport changed. Images may not be comparable."
                        .into(),
                );
            }
        }
        let mut groups: Vec<_> = report.findings.iter().take(20).cloned().collect();
        for f in &mut groups {
            let n = f["instances"].as_array().unwrap().len();
            f["count"] = json!(n);
            f["instances"].as_array_mut().unwrap().truncate(1)
        }
        let handles: Vec<_> = report
            .cases
            .iter()
            .take(24)
            .map(|c| {
                json!({
                    "caseId": c["caseId"], "route": c["route"],
                    "width": c["width"], "height": c["height"]
                })
            })
            .collect();
        let summary = json!({
            "version": report.version,
            "runId": report.run_id,
            "revision": report.revision,
            "source": report.source,
            "coverage": report.coverage,
            "findingCount": report.findings.len(),
            "findings": groups,
            "incomplete": &report.incomplete[..report.incomplete.len().min(10)],
            "vision": report.vision,
            "comparison": report.comparison,
            "warnings": report.warnings,
            "cases": handles
        });
        let mut response = json_result(summary);
        if let Some(image) = &report.image {
            response
                .content
                .push(json!({"type":"image","mimeType":"image/png","data":image}))
        }
        if !report.incomplete.is_empty()
            || report.vision["frames"][0]["private"] == true
            || req.overlay
            || report.vision["scale"].as_f64() != Some(1.0)
            || !matches!(req.view.as_str(), "" | "viewport")
        {
            report.image = None
        }
        while self.verify_runs.0.len() >= 6 {
            self.verify_runs.0.pop_front();
        }
        self.verify_runs.0.push_back((Instant::now(), req, report));
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planner_deduplicates_and_limits_viewports() {
        let mut r = Request::default();
        assert_eq!(viewports(&r).unwrap(), DEFAULTS);
        r.widths = vec![360, 360, 1440];
        assert_eq!(viewports(&r).unwrap(), [(360, 800), (1440, 900)]);
        r.viewports.push((3840, 3840));
        assert!(viewports(&r).is_err());
        for bad in [
            "//remote",
            "/../file",
            "/a?token=test",
            "/a#test",
            "/\\evil",
            "/%2e%2e",
            "/a/[user]",
            "/.krate/secret",
        ] {
            assert!(!valid_route(bad), "{bad}")
        }
    }

    #[test]
    fn mcp_cannot_supply_credentials_code_or_arbitrary_ports() {
        for value in [
            json!({"storageState":"secret"}),
            json!({"expression":"1"}),
            json!({"port":9000}),
            json!({"url":"https://example.com"}),
        ] {
            assert!(serde_json::from_value::<Request>(value).is_err())
        }
    }

    #[test]
    fn templates_and_server_pages_cannot_pass_static_ci() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("dist");
        std::fs::create_dir_all(out.join(".krate")).unwrap();
        let manifest = json!({"pages":[{"path":"/account/","mode":"ssr"}],"templates":[{"path":"/posts/[id]/","mode":"ssr"}]});
        std::fs::write(out.join(".krate/manifest.json"), manifest.to_string()).unwrap();
        let r = Request {
            ci: true,
            width: 360,
            ..Default::default()
        };
        let report = run(dir.path(), &out, &r).unwrap();
        assert_eq!(report.code(), 2);
        assert_eq!(report.incomplete.len(), 2);
        assert!(report.cases.is_empty());
        assert!(
            run(
                dir.path(),
                &out,
                &Request {
                    sample: Some(1),
                    ..r
                }
            )
            .is_err()
        );
    }

    #[test]
    fn private_capture_permission_is_checked_before_browser_launch() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("dist");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(
            dir.path().join("krate.verify.json"),
            r#"{"states":{"account":{"storageState":"user.json"}}}"#,
        )
        .unwrap();
        let r = Request {
            state: "account".into(),
            visual: true,
            ..Default::default()
        };
        assert!(
            run(dir.path(), &out, &r)
                .err()
                .unwrap()
                .contains("allowCapture")
        );
    }
}
