//! krate-headless: a page of a `dist` directory with its scripts, without a
//! window. Reads the control line protocol from standard input, one reply
//! line per command.
//!
//!   krate-headless --root <dist> --page <path.html> [--viewport WxH]
//!       [--fonts map.txt] [--scheme light|dark] [--no-scripts]
//!       [--virtual-time EPOCH_MS] [--virtual-now MS] [--init script.js] [--storage dir]
//!       [--timing]

use krate_doc::{FontConfig, Scheme};
use krate_script::{Options, Page, Session};
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::rc::Rc;

const USAGE: &str = "usage: krate-headless --root <dist dir> --page <path.html> [--viewport WxH]
       [--fonts map.txt] [--scheme light|dark] [--no-scripts] [--virtual-time EPOCH_MS]
       [--init script.js] [--storage dir] [--timing]";

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut flags = std::collections::HashMap::new();
    let mut it = args.iter();
    let mut scripts = true;
    let mut timing = false;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--no-scripts" => scripts = false,
            "--timing" => timing = true,
            other => {
                let name = other.strip_prefix("--").ok_or(USAGE)?;
                let value = it.next().ok_or(format!("--{name} needs a value"))?;
                flags.insert(name.to_string(), value.clone());
            }
        }
    }
    let need = |name: &str| flags.get(name).ok_or(format!("missing --{name}\n{USAGE}"));
    let mut doc_options = krate_doc::Options::new(need("root")?, need("page")?.as_str());
    if let Some(v) = flags.get("viewport") {
        doc_options.viewport = v
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .ok_or(format!("bad --viewport {v}, want WIDTHxHEIGHT"))?;
    }
    if flags.get("scheme").map(String::as_str) == Some("dark") {
        doc_options.scheme = Scheme::Dark;
    }
    if let Some(path) = flags.get("fonts") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        doc_options.fonts = FontConfig::parse_map(&text).map_err(|e| format!("{path}: {e}"))?;
    }
    let mut options = Options::default();
    if let Some(v) = flags.get("virtual-time") {
        options.virtual_time = Some(v.parse().map_err(|_| format!("bad --virtual-time {v}"))?);
    }
    if let Some(v) = flags.get("virtual-now") {
        options.virtual_now = v.parse().map_err(|_| format!("bad --virtual-now {v}"))?;
    }
    if let Some(path) = flags.get("init") {
        options.init_script =
            Some(std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?);
    }
    let session = Rc::new(Session::new(flags.get("storage").map(Into::into)));
    let t = std::time::Instant::now();
    let mut page =
        Page::open(doc_options, options, session, scripts, None).map_err(|e| e.to_string())?;
    if timing {
        let d = page.doc.timing();
        eprintln!(
            "load: total {:.1} ms, parse {:.1}, style {:.1}, layout {:.1}, platform layer {:.1}, scripts {:.1}, peak RSS {} kB",
            t.elapsed().as_secs_f64() * 1000.0,
            d.parse_ms,
            d.style_ms,
            d.layout_ms,
            page.prelude_ms,
            page.scripts_ms,
            peak_rss_kb(),
        );
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        if line.trim() == "quit" {
            break;
        }
        let reply = if line.trim() == "rss" {
            format!("ok {}", peak_rss_kb())
        } else {
            page.exec(&line).line()
        };
        writeln!(stdout, "{reply}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}
