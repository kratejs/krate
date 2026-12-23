//! `krate native profile --memory`: what the processes of an app cost, next to
//! a floor: a page of one line in the same shell and size of window. The floor
//! is the webview of the system, so the difference is what an app can change.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use krate_build::Builder;
use krate_diag::Diagnostic;
use krate_native_proto::manifest::MANIFEST_FILE;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::app::shell::Parts;
use crate::app::{self, Build};
use crate::dev::shell::{Launch, Shell, Told};
use crate::release::report::FILE;

/// The samples, by the names they have in the report.
const LOADED: &str = "afterLoad";
const IDLE: &str = "afterIdle";
const STORM: &str = "afterStorm";
const HIDDEN: &str = "hidden";

const START: Duration = Duration::from_secs(60);
const MIB: f64 = 1_048_576.0;

/// Bytes: the share of a process in what it maps, and what only it has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    pub pss: i64,
    pub private_dirty: i64,
}

impl std::ops::Sub for Usage {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self {
            pss: self.pss - other.pss,
            private_dirty: self.private_dirty - other.private_dirty,
        }
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.pss += other.pss;
        self.private_dirty += other.private_dirty;
    }
}

/// The processes at one moment, by what they do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Point {
    pub roles: BTreeMap<String, Usage>,
    pub total: Usage,
}

impl Point {
    /// What this has more than another; a role that one does not have is 0.
    pub fn minus(&self, other: &Self) -> Self {
        let of = |p: &Self, role: &str| p.roles.get(role).copied().unwrap_or_default();
        let roles = self.roles.keys().chain(other.roles.keys());
        Self {
            roles: roles
                .map(|r| (r.clone(), of(self, r) - of(other, r)))
                .collect(),
            total: self.total - other.total,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub name: &'static str,
    pub app: Point,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_minus_floor: Option<Point>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Size {
    pub width: i64,
    pub height: i64,
}

/// The part `memory` of report.json.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub os: &'static str,
    /// What the numbers are on this system.
    pub source: String,
    pub window: Size,
    pub samples: Vec<Sample>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

pub struct Options<'o> {
    /// The directory with report.json.
    pub out: PathBuf,
    /// Finds the shell with some parts.
    pub shell: &'o dyn Fn(Parts) -> Result<PathBuf, String>,
    /// How long the app rests before the second sample; zero skips it.
    pub idle: Duration,
    pub verbose: bool,
    /// Takes a line for each step.
    pub log: &'o dyn Fn(&str),
}

/// What the `memory` command of the shell answers.
#[derive(Deserialize)]
struct Answer {
    source: String,
    procs: Vec<Process>,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct Process {
    role: String,
    #[serde(flatten)]
    usage: Usage,
}

fn point(answer: &Answer) -> Point {
    let mut point = Point::default();
    for p in &answer.procs {
        *point.roles.entry(p.role.clone()).or_default() += p.usage;
        point.total += p.usage;
    }
    point
}

/// The prerendered pages of an app, as `/` and `/tasks/`. Those with parameters
/// have no address of their own.
pub fn routes(assets: &Path) -> Vec<String> {
    fn walk(dir: &Path, at: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{at}{name}");
            if entry.path().is_dir() {
                walk(&entry.path(), &format!("{path}/"), out);
            } else if let Some(page) = path.strip_suffix(".html")
                && !path.contains(['[', ']'])
                && path != "404.html"
            {
                let page = page.strip_suffix("index").filter(|p| at == *p);
                out.push(format!("/{}", page.unwrap_or(&path[..path.len() - 5])));
            }
        }
    }
    let mut out = Vec::new();
    walk(assets, "", &mut out);
    out.sort();
    out
}

/// Writes the app of the floor.
fn floor(dir: &Path, window: Size) -> std::io::Result<()> {
    let manifest = json!({
        "appId": "dev.krate.memfloor", "productName": "Krate memory floor", "version": "0.0.0",
        "window": {"title": "floor", "width": window.width, "height": window.height, "resizable": true, "path": "/"},
        "assets": "dist",
    });
    std::fs::create_dir_all(dir.join("dist"))?;
    let page = "<!doctype html><title>floor</title><p>floor</p>\n";
    std::fs::write(dir.join("dist/index.html"), page)?;
    std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string())
}

/// One run of an app.
struct Run<'r> {
    shell: Shell,
    options: &'r Options<'r>,
    source: String,
    points: Vec<(&'static str, Point)>,
    notes: Vec<String>,
}

impl Run<'_> {
    fn ask<T: serde::de::DeserializeOwned>(&self, js: &str) -> Result<T, String> {
        let said = self
            .shell
            .send(&format!("query {js}"), Duration::from_secs(60))?;
        serde_json::from_str(&said).map_err(|e| format!("the page answered {said:?}: {e}"))
    }

    /// Asks a question until the page says yes.
    fn until(&self, js: &str, within: Duration, what: &str) -> Result<(), String> {
        let since = Instant::now();
        loop {
            let last = match self.ask::<bool>(js) {
                Ok(true) => return Ok(()),
                Ok(false) => String::new(),
                Err(e) => format!(" ({e})"),
            };
            if since.elapsed() > within {
                return Err(format!("{what} within {}s{last}", within.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn sample(&mut self, name: &'static str) -> Result<(), String> {
        let said = self.shell.send("memory", Duration::from_secs(30));
        let answer: Answer = said
            .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
            .map_err(|e| format!("sampling {name}: {e}"))?;
        self.points.push((name, point(&answer)));
        for note in answer.notes {
            if !self.notes.contains(&note) {
                self.notes.push(note);
            }
        }
        self.source = answer.source;
        (self.options.log)(&format!("  sampled {name}"));
        Ok(())
    }

    fn visit(&self, route: &str) -> Result<(), String> {
        let to = Value::from(route);
        self.shell.send(
            &format!("eval location.assign({to})"),
            Duration::from_secs(10),
        )?;
        // A question to the page that is about to go may get no answer.
        std::thread::sleep(Duration::from_millis(500));
        let there = format!(
            r#"(() => {{ const n = performance.getEntriesByType("navigation")[0]; return document.readyState === "complete" && !!n && n.loadEventEnd > 0 && new URL({to}, location.href).pathname === location.pathname; }})()"#
        );
        let what = format!("{route} did not finish loading");
        self.until(&there, Duration::from_secs(30), &what)
    }

    /// Hides the window as the SDK does.
    fn hide(&self) -> Result<(), String> {
        let js = r#"(async () => { const j = new TextEncoder().encode(JSON.stringify({calls: [{id: 1, fn: "krate/window.hide", args: ["main"]}]})); const out = new Uint8Array(4 + j.length + 2); new DataView(out.buffer).setUint32(0, j.length); out.set(j, 4); const r = await fetch("/__krate/call", {method: "POST", body: out}); const b = new Uint8Array(await r.arrayBuffer()); const n = new DataView(b.buffer).getUint32(0); const res = JSON.parse(new TextDecoder().decode(b.slice(4, 4 + n))); return res.err ? JSON.stringify(res.err) : "ok"; })()"#;
        match self.ask::<String>(js)?.as_str() {
            "ok" => Ok(()),
            why => Err(why.to_owned()),
        }
    }

    fn all(&mut self, routes: &[String]) -> Result<(), String> {
        const ROUNDS: usize = 3;
        const PAUSE: Duration = Duration::from_secs(3);
        let loaded = r#"(() => { const n = performance.getEntriesByType("navigation")[0]; return !!n && n.loadEventEnd > 0; })()"#;
        self.until(loaded, START, "the page did not load")?;
        std::thread::sleep(Duration::from_secs(5));
        self.sample(LOADED)?;
        if !self.options.idle.is_zero() {
            std::thread::sleep(self.options.idle);
            self.sample(IDLE)?;
        }
        if let Some(first) = routes.first() {
            for route in std::iter::repeat_n(routes, ROUNDS).flatten() {
                self.visit(route)?;
            }
            self.visit(first)?;
            std::thread::sleep(PAUSE);
            self.sample(STORM)?;
        } else {
            let why = "no prerendered pages: the walk through the pages was skipped";
            self.notes.push(why.into());
        }
        match self.hide() {
            Ok(()) => {
                std::thread::sleep(PAUSE);
                self.sample(HIDDEN)?;
            }
            Err(why) => self.notes.push(format!(
                "the sample of the hidden window was skipped: window.hide failed: {why}"
            )),
        }
        Ok(())
    }
}

/// Runs an app and takes the samples.
fn measure<'o>(
    options: &'o Options<'o>,
    program: &Path,
    app: &Path,
    routes: &[String],
) -> Result<Run<'o>, String> {
    let (told, says) = channel();
    let log = |line: &str| krate_diag::errln!("  {line}");
    let shell = Shell::start(program, app, &Launch::default(), told, log)
        .map_err(|e| format!("starting {}: {e}", program.display()))?;
    let since = Instant::now();
    loop {
        match says.recv_timeout(START.saturating_sub(since.elapsed())) {
            Ok(Told::Ready) => break,
            Ok(Told::Url(_)) => {}
            Ok(Told::Gone) | Err(RecvTimeoutError::Disconnected) => {
                return Err("the app ended before its window was there".into());
            }
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!("no window within {}s", START.as_secs()));
            }
        }
    }
    let mut run = Run {
        shell,
        options,
        source: String::new(),
        points: Vec::new(),
        notes: Vec::new(),
    };
    run.all(routes)?;
    run.shell.quit();
    Ok(run)
}

fn failed(why: String) -> Vec<Diagnostic> {
    vec![Diagnostic::error(why)]
}

/// Builds the app, measures it and writes the result into the report.
pub fn profile(builder: Builder, options: &Options<'_>) -> Result<Report, Vec<Diagnostic>> {
    let work = crate::Code::dir_of(&builder.root).join("memory");
    let build = Build {
        out: work.clone(),
        verbose: options.verbose,
        ..Build::default()
    };
    let app = app::build(builder, &build)?;
    let program = (options.shell)(crate::release::parts(&app, &app.manifest)).map_err(failed)?;
    let window = Size {
        width: app.manifest.window.width.into(),
        height: app.manifest.window.height.into(),
    };
    let routes = routes(&app.dir.join("dist"));
    (options.log)("  measuring the app");
    let own = measure(options, &program, &app.dir, &routes)
        .map_err(|e| failed(format!("measuring the app: {e}")))?;
    let mut notes = own.notes;

    (options.log)("  measuring the floor (a blank page in the same shell)");
    let blank = work.join("floor");
    // It loads its page as often as the app loads one.
    let same = vec!["/".to_owned(); routes.len()];
    let under = floor(&blank, window)
        .map_err(|e| e.to_string())
        .and_then(|()| measure(options, &program, &blank, &same));
    let under = match under {
        Ok(run) => {
            notes.extend(run.notes.iter().map(|n| format!("floor: {n}")));
            run.points
        }
        Err(why) => {
            notes.push(format!("the run of the floor failed: {why}"));
            Vec::new()
        }
    };
    let samples = own.points.into_iter().map(|(name, app)| {
        let floor = under.iter().find(|(n, _)| *n == name);
        let floor = floor.map(|(_, p)| p.clone());
        Sample {
            name,
            app_minus_floor: floor.as_ref().map(|f| app.minus(f)),
            floor,
            app,
        }
    });
    let report = Report {
        os: system(),
        source: own.source,
        window,
        samples: samples.collect(),
        notes,
    };
    report.write(&options.out).map_err(failed)?;
    Ok(report)
}

fn system() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    }
}

impl Report {
    /// Puts this into report.json and keeps everything else in it.
    pub fn write(&self, out: &Path) -> Result<(), String> {
        let path = out.join(FILE);
        let shown = path.display();
        let mut report: Map<String, Value> = match std::fs::read(&path) {
            Ok(text) => {
                serde_json::from_slice(&text).map_err(|e| format!("{shown} is not JSON: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
            Err(e) => return Err(format!("{shown}: {e}")),
        };
        let own = serde_json::to_value(self).map_err(|e| e.to_string())?;
        report.insert("memory".into(), own);
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(out)
            .and_then(|()| std::fs::write(&path, text + "\n"))
            .map_err(|e| format!("{shown}: {e}"))
    }

    /// The report for people, in MB.
    pub fn text(&self) -> String {
        let (os, source) = (self.os, &self.source);
        let mut out = format!("memory ({os}, {source}; MB; pss / private dirty)\n");
        let pair = |u: &Usage| {
            let (a, b) = (u.pss as f64 / MIB, u.private_dirty as f64 / MIB);
            format!("{a:.1} / {b:.1}")
        };
        let more = |u: &Usage| {
            let (a, b) = (u.pss as f64 / MIB, u.private_dirty as f64 / MIB);
            format!("{a:+.1} / {b:+.1}")
        };
        for s in &self.samples {
            let _ = writeln!(out, "\n  {}", s.name);
            let mut row = |cells: [&str; 4]| {
                let [name, app, floor, diff] = cells;
                let line = format!("    {name:<18} {app:>16} {floor:>16} {diff:>16}");
                let _ = writeln!(out, "{}", line.trim_end());
            };
            let compared = s.floor.as_ref().zip(s.app_minus_floor.as_ref());
            let Some((floor, diff)) = compared else {
                row(["role", "app", "", ""]);
                for (name, usage) in &s.app.roles {
                    row([name, &pair(usage), "", ""]);
                }
                row(["total", &pair(&s.app.total), "", ""]);
                continue;
            };
            row(["role", "app", "floor", "app - floor"]);
            let of = |p: &Point, role: &str| p.roles.get(role).copied().unwrap_or_default();
            for (name, more_of) in &diff.roles {
                let (app, floor) = (pair(&of(&s.app, name)), pair(&of(floor, name)));
                row([name, &app, &floor, &more(more_of)]);
            }
            let (app, floor) = (pair(&s.app.total), pair(&floor.total));
            row(["total", &app, &floor, &more(&diff.total)]);
        }
        for note in &self.notes {
            let _ = write!(out, "\n  note: {note}");
        }
        if !self.notes.is_empty() {
            out.push('\n');
        }
        out
    }
}
