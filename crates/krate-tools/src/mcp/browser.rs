//! page_check and browser_eval (Go's tools_browser.go): drive the project's
//! own Playwright install from a Node script. Krate adds no browser
//! dependency; traffic stays on the loopback origin of the app under test.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use super::project::clamp_int;
use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_str, error, json_result};

const BROWSER_SCRIPT: &str = concat!(
    include_str!("assets/playwright.js"),
    "\n",
    include_str!("assets/browser.js"),
    "\n"
);

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "wasm" => "application/wasm",
        "xml" => "text/xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// One request of the static server: GET of a file under root.
fn serve_one(root: &Path, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut line = String::new();
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut h = String::new();
    while reader.read_line(&mut h).is_ok_and(|n| n > 2) {
        h.clear();
    }
    let target = line.split_whitespace().nth(1).unwrap_or("/");
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let rel = krate_config::paths::clean(percent_decode(path).trim_start_matches('/'));
    let mut file = if rel == "." {
        root.to_path_buf()
    } else {
        root.join(&rel)
    };
    let escapes = rel == ".." || rel.starts_with("../");
    if file.is_dir() {
        file = file.join("index.html");
    }
    let bytes = krate_diag::paths::canonicalize(&file)
        .ok()
        .filter(|p| {
            !escapes
                && p.is_file()
                && p.strip_prefix(root)
                    .is_ok_and(|rel| !rel.iter().any(|part| part == ".krate" || part == ".git"))
        })
        .and_then(|p| std::fs::read(p).ok());
    let (status, body, ctype) = match bytes {
        Some(b) => ("200 OK", b, content_type(&file)),
        None => (
            "404 Not Found",
            b"404 page not found\n".to_vec(),
            "text/plain; charset=utf-8",
        ),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&body);
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A loopback file server over dir, stopped when dropped.
pub(super) struct StaticServer {
    pub(super) base: String,
    stop: Arc<AtomicBool>,
    addr: std::net::SocketAddr,
}

impl StaticServer {
    pub(super) fn start(dir: PathBuf) -> std::io::Result<StaticServer> {
        let dir = krate_diag::paths::canonicalize(dir)?;
        let ln = TcpListener::bind("127.0.0.1:0")?;
        let addr = ln.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(c) = conn {
                    let root = dir.clone();
                    std::thread::spawn(move || serve_one(&root, c));
                }
            }
        });
        Ok(StaticServer {
            base: format!("http://{addr}"),
            stop,
            addr,
        })
    }
}

impl Drop for StaticServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect(self.addr);
    }
}

impl Service {
    pub(super) fn browser_tool(&self, a: &Value, need_expression: bool) -> ToolResult {
        if self.policy.read_only_mode {
            return error("browser tools is disabled by readOnlyMode in .krate/mcp.json");
        }
        if !self.allowed_tasks().contains("browser") {
            return error(super::diag::gated_refusal(
                "The browser tools (page_check, browser_eval)",
                "browser",
                "loads your app in a real browser and runs its page scripts",
            ));
        }
        let expression = arg_str(a, "expression");
        if need_expression && expression.is_empty() {
            return super::tools::rpc_invalid("missing required argument \"expression\"");
        }
        let timeout = clamp_int(a, "timeoutMs", 20000, 90000);
        self.report_progress(0.0, 1.0, "driving the browser");
        if which("node").is_none() {
            return error(
                "node is not installed; the browser tools need Node.js and a Playwright install in the project (npm i -D playwright && npx playwright install chromium)",
            );
        }
        let mut _server = None;
        let (base, source) = if let Some(rec) = self.find_dev_server() {
            let host = match rec["host"].as_str().unwrap_or("") {
                "" | "localhost" | "0.0.0.0" | "::" => "127.0.0.1".to_string(),
                h => h.to_string(),
            };
            (
                format!("http://{host}:{}", rec["port"]),
                format!("dev server {}", rec["url"].as_str().unwrap_or("")),
            )
        } else if self.out_dir_abs().exists() {
            match StaticServer::start(self.out_dir_abs()) {
                Ok(s) => {
                    let b = s.base.clone();
                    _server = Some(s);
                    (b, "static server over the build output (no dev server running; request-time pages are not served)".to_string())
                }
                Err(e) => return error(e.to_string()),
            }
        } else {
            return error(
                "nothing to open: no dev server is running and there is no build output; use dev_server (start) or build",
            );
        };
        let mut route = arg_str(a, "route");
        if route.is_empty() {
            route = "/".into();
        }
        if !route.starts_with('/') {
            return error(format!(
                "route must be a path starting with /, got {}",
                super::policy::quote(&route)
            ));
        }
        let opts = json!({
            "url": format!("{base}{route}"),
            "expression": expression,
            "waitFor": arg_str(a, "waitFor"),
            "screenshot": arg_bool(a, "screenshot", false),
            "fullPage": arg_bool(a, "fullPage", false),
            "aria": arg_bool(a, "aria", false),
            "width": clamp_int(a, "width", 1280, 3840),
            "height": clamp_int(a, "height", 800, 3840),
            "timeout": timeout,
        });
        let out = super::history::output_with_timeout_combined(
            std::process::Command::new("node")
                .args(["-e", BROWSER_SCRIPT])
                .current_dir(&self.root)
                .env("KRATE_BROWSER_OPTS", opts.to_string()),
            std::time::Duration::from_millis(timeout as u64 + 30000),
        );
        let (text, ok, err) = match out {
            Ok(t) => (t, true, String::new()),
            Err((why, t)) => (t, false, why),
        };
        let Some(idx) = text.rfind("KRATE_RESULT ") else {
            let msg = super::pagetools::truncate_text(text.trim(), 2000)
                .0
                .to_string();
            if !ok {
                return error(format!("browser script failed: {err}\n{msg}"));
            }
            return error(format!("browser script printed no result:\n{msg}"));
        };
        let mut res: serde_json::Map<String, Value> =
            match serde_json::from_str(text[idx + "KRATE_RESULT ".len()..].trim()) {
                Ok(v) => v,
                Err(e) => return error(format!("reading browser result: {e}")),
            };
        self.report_progress(1.0, 1.0, "browser done");
        if res.get("missing").and_then(Value::as_str) == Some("playwright") {
            return error(
                "Playwright is not installed in this project. Install it once with `npm i -D playwright && npx playwright install chromium`, then retry. The browser tools use the project's own install; Krate bundles no browser.",
            );
        }
        if let Some(le) = res.get("launchError").and_then(Value::as_str) {
            return error(format!(
                "Playwright is installed but Chromium could not start: {le}\nRun `npx playwright install chromium` (and `npx playwright install-deps` on Linux)."
            ));
        }
        let image = res
            .remove("screenshot")
            .and_then(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string));
        res.insert("source".into(), json!(source));
        let blocked = res.remove("blocked").unwrap_or(Value::Null);
        res.insert("blockedExternalRequests".into(), blocked);
        let mut sorted: Vec<(String, Value)> = res.into_iter().collect();
        sorted.sort_by(|x, y| x.0.cmp(&y.0));
        let v = Value::Object(sorted.into_iter().collect());
        let is_err = v["error"].as_str().is_some_and(|e| !e.is_empty());
        let mut r = json_result(v);
        if let Some(b64) = image {
            r.content
                .push(json!({"type": "image", "data": b64, "mimeType": "image/png"}));
        }
        r.is_error = is_err;
        r
    }
}

fn which(cmd: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(cmd))
            .find(|f| f.is_file())
    })
}
