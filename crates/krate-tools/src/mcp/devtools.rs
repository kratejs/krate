//! The dev server tools (Go's mcp/devserver.go): `dev_server_status`,
//! `get_errors`, `get_logs` and `dev_server`. A dev server started in a
//! terminal is found through `.krate/dev-server.json` and is never stopped
//! here; one started by `dev_server` is a child of this process.

use std::io::Read as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::project::{clamp_int, paginate};
use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_str, error, go_map, json_result};

/// Go's DevLogTimeFormat prefix length (`2006-01-02T15:04:05Z`).
const LOG_TIME_LEN: usize = 20;
/// Go's tailMax.
const TAIL_MAX: usize = 8 << 10;

/// The `krate dev` child started by `dev_server`.
pub(super) struct Managed {
    child: Child,
    started_at: std::time::SystemTime,
    tail: Arc<Mutex<Vec<u8>>>,
    exit: Option<String>,
}

impl Managed {
    fn running(&mut self) -> bool {
        if self.exit.is_some() {
            return false;
        }
        match self.child.try_wait() {
            Ok(None) => true,
            Ok(Some(st)) => {
                self.exit = Some(exit_text(st));
                false
            }
            Err(e) => {
                self.exit = Some(e.to_string());
                false
            }
        }
    }

    fn tail(&self) -> String {
        let t = self.tail.lock().expect("tail");
        strip_ansi(&String::from_utf8_lossy(&t))
    }

    /// Asks the child to stop (it removes its record and stops its
    /// sidecars), then kills its process group.
    fn stop(&mut self) {
        if !self.running() {
            return;
        }
        #[cfg(unix)]
        {
            if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
            }
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if !self.running() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
                let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
            }
        }
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &self.child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.kill();
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && self.running() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        // Never leave an orphaned dev server (Go's Service.Close).
        self.stop();
    }
}

fn exit_text(st: std::process::ExitStatus) -> String {
    match st.code() {
        Some(c) => format!("exit status {c}"),
        None => st.to_string(),
    }
}

/// `text` without terminal control sequences (Go's stripANSI).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// A dev log line with its time split off.
#[derive(Clone)]
pub(super) struct LogLine {
    /// Unix seconds, None when the line has no time prefix.
    time: Option<i64>,
    text: String,
}

/// Go's runtimeErrorMarkers.
const RUNTIME_ERROR_MARKERS: &[&str] = &[
    "middleware error",
    "middleware unavailable",
    "render error",
    "renderer unavailable",
    "page region error",
    "api proxy error",
    "exited unexpectedly",
    "not started",
    "revalidation failed",
    "component render failed",
    "panic",
    "unhandled",
    "uncaught",
    "internal server error",
    "plugin error",
];

/// Go's buildPhaseMarkers.
const BUILD_PHASE_MARKERS: &[&str] = &[
    "compilation error",
    "bundling page",
    "build failed",
    "build error",
    "warning",
    "hint:",
];

/// Days since 1970-01-01 of a civil date (Howard Hinnant's
/// days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses an RFC 3339 time to Unix seconds (Go's time.Parse with
/// time.RFC3339, fractions allowed).
pub(super) fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> {
        let t = s.get(a..z)?;
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        rest = &r[n..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            if rest.len() != 6 || rest.as_bytes()[3] != b':' {
                return None;
            }
            let oh: i64 = rest[1..3].parse().ok()?;
            let om: i64 = rest[4..6].parse().ok()?;
            sign * (oh * 3600 + om * 60)
        }
    };
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + sec - offset)
}

/// Unix seconds as Go's time.RFC3339 in UTC.
pub(super) fn rfc3339(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Go's time.ParseDuration for what `since` takes: a sequence of numbers
/// with h, m, s, ms, us or ns units.
pub(super) fn parse_duration(s: &str) -> Option<Duration> {
    let mut rest = s.trim();
    if rest.is_empty() {
        return None;
    }
    if rest == "0" {
        return Some(Duration::ZERO);
    }
    let mut total = 0f64;
    while !rest.is_empty() {
        let n = rest
            .bytes()
            .take_while(|c| c.is_ascii_digit() || *c == b'.')
            .count();
        if n == 0 {
            return None;
        }
        let v: f64 = rest[..n].parse().ok()?;
        rest = &rest[n..];
        let u = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let scale = match &rest[..u] {
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 1e-3,
            "us" | "\u{b5}s" => 1e-6,
            "ns" => 1e-9,
            _ => return None,
        };
        rest = &rest[u..];
        total += v * scale;
    }
    Some(Duration::from_secs_f64(total))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Go's logErrorLines: runtime error lines of the dev log (build errors
/// come from the dev server state), newest `max`, oldest first.
fn log_error_lines(lines: &[LogLine], since: i64, max: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for ln in lines.iter().rev() {
        if out.len() >= max {
            break;
        }
        if ln.time.is_some_and(|t| t < since) {
            break;
        }
        let low = ln.text.to_lowercase();
        if low.starts_with("[browser]") || BUILD_PHASE_MARKERS.iter().any(|m| low.contains(m)) {
            continue;
        }
        if RUNTIME_ERROR_MARKERS.iter().any(|m| low.contains(m)) {
            let mut it = vec![
                ("kind", json!("server-log")),
                ("severity", json!("error")),
                ("message", json!(ln.text.trim())),
            ];
            if let Some(t) = ln.time {
                it.push(("time", json!(rfc3339(t))));
            }
            out.push(error_item(it));
        }
    }
    out.reverse();
    out
}

/// Go's errorItem field order.
fn error_item(fields: Vec<(&str, Value)>) -> Value {
    const ORDER: &[&str] = &[
        "kind", "severity", "code", "message", "file", "line", "col", "hint", "source", "stack",
        "url", "time",
    ];
    let mut m = serde_json::Map::new();
    for k in ORDER {
        if let Some((_, v)) = fields.iter().find(|(f, _)| f == k) {
            let empty = match v {
                Value::String(s) => s.is_empty(),
                Value::Number(n) => n.as_i64() == Some(0),
                Value::Null => true,
                _ => false,
            };
            if !empty {
                m.insert((*k).to_owned(), v.clone());
            }
        }
    }
    Value::Object(m)
}

/// Go's trimStack.
fn trim_stack(stack: &str) -> String {
    let mut lines: Vec<String> = stack.trim().split('\n').map(str::to_owned).collect();
    if lines.len() > 12 {
        let more = lines.len() - 12;
        lines.truncate(12);
        lines.push(format!("... {more} more frames"));
    }
    lines.join("\n")
}

impl Service {
    fn dev_base(rec: &Value) -> Option<std::net::SocketAddr> {
        let port = rec["port"].as_u64().filter(|p| *p > 0)?;
        let host = match rec["host"].as_str().unwrap_or("") {
            "" | "localhost" | "0.0.0.0" | "::" => "127.0.0.1".to_string(),
            h => h.trim_matches(['[', ']']).to_string(),
        };
        Some(std::net::SocketAddr::new(host.parse().ok()?, port as u16))
    }

    /// Go's fetchDevState.
    fn fetch_dev_state(&self, rec: &Value) -> Result<Value, String> {
        let addr = Self::dev_base(rec).ok_or("the dev server record has no address")?;
        let (code, body) = super::projtools::http_get(addr, "/__krate/state")
            .ok_or("the dev server did not answer /__krate/state")?;
        if code != 200 {
            return Err(format!(
                "dev server answered {code} for /__krate/state; it may be an older krate version"
            ));
        }
        serde_json::from_str(&body).map_err(|e| e.to_string())
    }

    fn managed_status(&self) -> Option<Value> {
        let mut m = self.dev.borrow_mut();
        let m = m.as_mut()?;
        let started = m
            .started_at
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let mut out = vec![
            ("pid", json!(m.child.id())),
            ("startedAt", json!(rfc3339(started))),
        ];
        if m.running() {
            out.push(("running", json!(true)));
        } else {
            out.push(("running", json!(false)));
            if let Some(e) = &m.exit {
                out.push(("exit", json!(e)));
            }
            let t = m.tail();
            if !t.trim().is_empty() {
                out.push(("output", json!(t.trim())));
            }
        }
        Some(go_map(out))
    }

    pub(super) fn dev_server_status(&self, _a: &Value) -> ToolResult {
        let mut out = vec![("running", json!(false))];
        if let Some(rec) = self.find_dev_server() {
            out[0] = ("running", json!(true));
            out.push(("url", rec["url"].clone()));
            out.push(("pid", rec["pid"].clone()));
            if let Some(t) = rec["startedAt"].as_str().and_then(parse_rfc3339) {
                out.push(("startedAt", json!(rfc3339(t))));
            }
            match self.fetch_dev_state(&rec) {
                Ok(s) => {
                    out.push(("buildOk", json!(s["buildOk"].as_bool().unwrap_or(true))));
                    out.push(("built", json!(s["built"].as_bool().unwrap_or(false))));
                    let n = |k: &str| s[k].as_array().map_or(0, Vec::len);
                    out.push(("diagnosticCount", json!(n("diagnostics"))));
                    out.push(("browserErrorCount", json!(n("clientErrors"))));
                    out.push(("rebuilds", json!(s["rebuilds"].as_u64().unwrap_or(0))));
                    if let Some(t) = s["lastEventAt"].as_str().and_then(parse_rfc3339) {
                        out.push(("lastBuildAt", json!(rfc3339(t))));
                    }
                }
                Err(e) => out.push(("stateError", json!(e))),
            }
            out.push(("logFile", json!(".krate/dev.log")));
        } else {
            out.push((
                "hint",
                json!(
                    "no dev server found; start one with the dev_server tool (action start) or run `krate dev` in a terminal"
                ),
            ));
        }
        if let Some(m) = self.managed_status() {
            out.push(("managed", m));
        }
        json_result(go_map(out))
    }

    /// Go's diagItem.
    fn diag_item(&self, d: &Value) -> Value {
        let mut file = d["file"].as_str().unwrap_or("").to_owned();
        if std::path::Path::new(&file).is_absolute() {
            let rel = self.rel_to_root(std::path::Path::new(&file));
            file = if rel.is_empty() {
                std::path::Path::new(&file)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                rel
            };
        }
        let sev = if d["severity"] == "warning" {
            "warning"
        } else {
            "error"
        };
        error_item(vec![
            ("kind", json!("build")),
            ("severity", json!(sev)),
            ("code", d["code"].clone()),
            ("message", d["message"].clone()),
            ("file", json!(file.replace('\\', "/"))),
            ("line", d["line"].clone()),
            ("col", d["col"].clone()),
            ("hint", d["hint"].clone()),
            ("source", d["source"].clone()),
        ])
    }

    pub(super) fn get_errors(&self, a: &Value) -> ToolResult {
        let kind = arg_str(a, "kind");
        if !matches!(kind.as_str(), "" | "all" | "build" | "browser" | "server") {
            return error("kind must be one of: all, build, browser, server");
        }
        let want = |k: &str| kind.is_empty() || kind == "all" || kind == k;
        let mut items: Vec<Value> = Vec::new();
        let mut result: Vec<(&str, Value)> = Vec::new();
        if let Some(rec) = self.find_dev_server() {
            let snap = match self.fetch_dev_state(&rec) {
                Ok(s) => s,
                Err(e) => {
                    return error(format!(
                        "dev server found but its state is unavailable: {e}"
                    ));
                }
            };
            result.push(("source", json!("dev-server")));
            result.push(("url", rec["url"].clone()));
            result.push(("buildOk", json!(snap["buildOk"].as_bool().unwrap_or(true))));
            if want("build") {
                for d in snap["diagnostics"].as_array().into_iter().flatten() {
                    items.push(self.diag_item(d));
                }
            }
            if want("browser") {
                for ce in snap["clientErrors"].as_array().into_iter().flatten() {
                    let time = ce["time"]
                        .as_str()
                        .and_then(parse_rfc3339)
                        .map(rfc3339)
                        .unwrap_or_default();
                    items.push(error_item(vec![
                        ("kind", json!("browser")),
                        ("severity", json!("error")),
                        ("message", ce["message"].clone()),
                        (
                            "stack",
                            json!(trim_stack(ce["stack"].as_str().unwrap_or(""))),
                        ),
                        ("url", ce["url"].clone()),
                        ("line", ce["line"].clone()),
                        ("col", ce["col"].clone()),
                        ("time", json!(time)),
                    ]));
                }
            }
            if want("server") {
                let window = clamp_int(a, "sinceMinutes", 15, 24 * 60) * 60;
                if let Ok(lines) = self.tail_dev_log(2000) {
                    items.extend(log_error_lines(&lines, now_secs() - window, 30));
                }
            }
        } else {
            result.push(("source", json!("build")));
            result.push(("running", json!(false)));
            result.push((
                "note",
                json!(
                    "no dev server is running; browser and runtime errors need `krate dev` (see dev_server). Showing the result of a fresh build."
                ),
            ));
            if want("build") {
                match self.run_build() {
                    Ok(_) => result.push(("buildOk", json!(true))),
                    Err(f) => {
                        result.push(("buildOk", json!(false)));
                        for d in &f.diags {
                            items
                                .push(self.diag_item(&serde_json::to_value(d).unwrap_or_default()));
                        }
                        if f.diags.is_empty() {
                            items.push(error_item(vec![
                                ("kind", json!("build")),
                                ("severity", json!("error")),
                                ("message", json!(f.msg)),
                            ]));
                        }
                    }
                }
            }
        }
        for it in &mut items {
            if let Some(Value::String(m)) = it.get_mut("message") {
                *m = strip_ansi(m);
            }
        }
        result.push(("total", json!(items.len())));
        let mut counts = std::collections::BTreeMap::new();
        for it in &items {
            *counts
                .entry(it["kind"].as_str().unwrap_or("").to_owned())
                .or_insert(0usize) += 1;
        }
        result.push(("counts", json!(counts)));
        let (page, next) = match paginate(&items, a, 25, 200) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        result.push(("errors", json!(page)));
        result.push(("nextCursor", json!(next)));
        json_result(go_map(result))
    }

    /// Go's tailDevLog: the last `n` lines with their times split off.
    pub(super) fn tail_dev_log(&self, n: usize) -> std::io::Result<Vec<LogLine>> {
        let mut f = std::fs::File::open(self.root.join(".krate").join("dev.log"))?;
        let size = f.metadata()?.len();
        const WINDOW: u64 = 1 << 20;
        let cut = size > WINDOW;
        if cut {
            std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(size - WINDOW))?;
        }
        let mut data = Vec::new();
        f.read_to_end(&mut data)?;
        let text = String::from_utf8_lossy(&data);
        let mut lines: Vec<LogLine> = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            // The first line of a cut window is likely partial.
            if cut && i == 0 {
                continue;
            }
            let mut ln = LogLine {
                time: None,
                text: raw.to_owned(),
            };
            if raw.len() > LOG_TIME_LEN
                && raw.is_char_boundary(LOG_TIME_LEN)
                && let Some(t) = parse_rfc3339(&raw[..LOG_TIME_LEN])
            {
                ln.time = Some(t);
                ln.text = raw[LOG_TIME_LEN + 1..].to_owned();
            }
            lines.push(ln);
        }
        if lines.len() > n {
            lines.drain(..lines.len() - n);
        }
        Ok(lines)
    }

    pub(super) fn get_logs(&self, a: &Value) -> ToolResult {
        let n = clamp_int(a, "lines", 100, 1000) as usize;
        let grep = arg_str(a, "grep").to_lowercase();
        let level = arg_str(a, "level");
        if !matches!(level.as_str(), "" | "all" | "error" | "warn") {
            return error("level must be one of: all, error, warn");
        }
        let since_arg = arg_str(a, "since");
        let mut since = None;
        if !since_arg.is_empty() {
            if let Some(d) = parse_duration(&since_arg) {
                since = Some(now_secs() - d.as_secs() as i64);
            } else if let Some(t) = parse_rfc3339(&since_arg) {
                since = Some(t);
            } else {
                return error(
                    "since must be a duration such as 10m or 1h, or an RFC 3339 time such as 2026-11-07T10:00:00Z",
                );
            }
        }
        let lines = match self.tail_dev_log(2000) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return error(
                    "no dev log yet (.krate/dev.log); start the dev server with the dev_server tool or `krate dev`",
                );
            }
            Err(e) => return error(format!("reading dev log: {e}")),
        };
        let mut kept: Vec<String> = Vec::new();
        for l in &lines {
            if let (Some(s), Some(t)) = (since, l.time)
                && t < s
            {
                continue;
            }
            let low = l.text.to_lowercase();
            if !grep.is_empty() && !low.contains(&grep) {
                continue;
            }
            match level.as_str() {
                "error"
                    if !(low.contains("error")
                        || low.contains("panic")
                        || low.contains("[browser]")) =>
                {
                    continue;
                }
                "warn" if !low.contains("warn") => continue,
                _ => {}
            }
            kept.push(match l.time {
                Some(t) => format!("{} {}", rfc3339(t), l.text),
                None => l.text.clone(),
            });
        }
        let mut truncated = false;
        if kept.len() > n {
            kept.drain(..kept.len() - n);
            truncated = true;
        }
        let joined = kept.join("\n");
        let (text, cut) = super::pagetools::truncate_text(&joined, 128 << 10);
        let out: Vec<&str> = if text.is_empty() {
            Vec::new()
        } else {
            text.split('\n').collect()
        };
        json_result(go_map(vec![
            ("file", json!(".krate/dev.log")),
            ("returned", json!(kept.len())),
            ("truncated", json!(truncated || cut)),
            ("lines", json!(out)),
        ]))
    }

    /// The executable and arguments that start a dev server (Go's
    /// devCommand; tests replace it).
    fn dev_command(&self) -> Result<(PathBuf, Vec<String>), String> {
        if let Some(c) = self.dev_command_override.borrow().clone() {
            return Ok(c);
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok((
            exe,
            vec!["dev".into(), self.root.to_string_lossy().into_owned()],
        ))
    }

    pub(super) fn dev_server(&self, a: &Value) -> ToolResult {
        let action = arg_str(a, "action");
        if !matches!(action.as_str(), "start" | "stop" | "restart") {
            return error("action must be one of: start, stop, restart");
        }
        if self.policy.read_only_mode {
            return error("dev_server is disabled by readOnlyMode in .krate/mcp.json");
        }
        if !self.allowed_tasks().contains("dev") {
            return error(super::diag::gated_refusal(
                "dev_server",
                "dev",
                "runs project code (krate.config, API routes, middleware)",
            ));
        }
        let (exe, args) = match self.dev_command() {
            Ok(c) => c,
            Err(e) => return error(format!("locating the krate executable: {e}")),
        };
        if !arg_bool(a, "apply", false) {
            let display = "krate dev .";
            let would = match action.as_str() {
                "start" => {
                    format!("start `{display}` as a child of this MCP server and wait for its URL")
                }
                "stop" => "stop the dev server this tool started".to_owned(),
                _ => format!("stop the dev server this tool started, then start `{display}` again"),
            };
            return json_result(go_map(vec![
                ("dryRun", json!(true)),
                ("action", json!(action)),
                ("would", json!(would)),
                ("hint", json!("pass apply: true to run it")),
            ]));
        }
        let mut managed_running = self.dev.borrow_mut().as_mut().is_some_and(Managed::running);
        if action == "stop" || action == "restart" {
            if managed_running {
                if let Some(mut m) = self.dev.borrow_mut().take() {
                    m.stop();
                }
                managed_running = false;
            } else if self.find_dev_server().is_some() {
                return error(
                    "the running dev server was not started by this tool; stop it in its own terminal",
                );
            } else if action == "stop" {
                return json_result(go_map(vec![
                    ("stopped", json!(false)),
                    ("note", json!("no dev server is running")),
                ]));
            }
            if action == "stop" {
                return json_result(go_map(vec![("stopped", json!(true))]));
            }
        }
        if managed_running {
            let pid = self.dev.borrow().as_ref().map_or(0, |m| m.child.id());
            return json_result(go_map(vec![
                ("started", json!(false)),
                (
                    "note",
                    json!("the dev server started by this tool is already running"),
                ),
                ("pid", json!(pid)),
            ]));
        }
        if self.find_dev_server().is_some() {
            return error(
                "a dev server is already running (started outside this tool); use it, or stop it first",
            );
        }
        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return error(format!("starting dev server: {e}")),
        };
        let tail: Arc<Mutex<Vec<u8>>> = Arc::default();
        let pipes: Vec<Box<dyn std::io::Read + Send>> = [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        .collect();
        for mut p in pipes {
            let tail = tail.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = p.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock().expect("tail");
                    t.extend_from_slice(&buf[..n]);
                    if t.len() > TAIL_MAX {
                        let over = t.len() - TAIL_MAX;
                        t.drain(..over);
                    }
                }
            });
        }
        let pid = child.id();
        *self.dev.borrow_mut() = Some(Managed {
            child,
            started_at: std::time::SystemTime::now(),
            tail,
            exit: None,
        });
        self.log_message("info", "started dev server");
        // Wait for the discovery record so the caller gets the URL.
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(150));
            let exited = {
                let mut d = self.dev.borrow_mut();
                let m = d.as_mut().expect("managed");
                (!m.running()).then(|| m.tail())
            };
            if let Some(out) = exited {
                return error(format!("dev server exited during startup:\n{}", out.trim()));
            }
            let rec = std::fs::read(self.root.join(".krate").join("dev-server.json"))
                .ok()
                .and_then(|d| serde_json::from_slice::<Value>(&d).ok());
            if let Some(rec) = rec
                && rec["pid"].as_u64() == Some(u64::from(pid))
                && rec["port"].as_u64().is_some_and(|p| p > 0)
            {
                return json_result(go_map(vec![
                    ("started", json!(true)),
                    ("pid", json!(pid)),
                    ("url", rec["url"].clone()),
                    ("logFile", json!(".krate/dev.log")),
                ]));
            }
        }
        json_result(go_map(vec![
            ("started", json!(true)),
            ("pid", json!(pid)),
            ("ready", json!(false)),
            (
                "note",
                json!(
                    "the process is running but has not reported its URL yet (the first build can be slow); poll dev_server_status"
                ),
            ),
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_durations_parse_like_go() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339("2026-12-19T10:20:30.045Z"),
            Some(1_797_675_630)
        );
        assert_eq!(
            parse_rfc3339("2026-12-19T11:20:30+01:00"),
            Some(1_797_675_630)
        );
        assert_eq!(parse_rfc3339("2026-12-19 10:20:30"), None);
        assert_eq!(rfc3339(1_797_675_630), "2026-12-19T10:20:30Z");
        assert_eq!(parse_duration("10m"), Some(Duration::from_secs(600)));
        assert_eq!(parse_duration("1h30m"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("1.5s"), Some(Duration::from_millis(1500)));
        assert_eq!(parse_duration("10"), None);
        assert_eq!(parse_duration("2026-01-01T00:00:00Z"), None);
    }

    #[test]
    fn server_log_errors_skip_build_lines_and_old_ones() {
        let l = |t: i64, s: &str| LogLine {
            time: Some(t),
            text: s.into(),
        };
        let lines = vec![
            l(10, "api proxy error: old"),
            l(100, "  built / (ssg, 3ms)"),
            l(101, "[browser] Uncaught TypeError"),
            l(102, "build failed: panic in page"),
            l(103, "SSR renderer exited unexpectedly"),
            l(104, "unhandled rejection in /api/x"),
        ];
        let got = log_error_lines(&lines, 50, 30);
        let msgs: Vec<&str> = got.iter().map(|v| v["message"].as_str().unwrap()).collect();
        assert_eq!(
            msgs,
            [
                "SSR renderer exited unexpectedly",
                "unhandled rejection in /api/x"
            ]
        );
        assert_eq!(got[0]["kind"], "server-log");
        assert_eq!(got[0]["time"], "1970-01-01T00:01:43Z");
    }
}
