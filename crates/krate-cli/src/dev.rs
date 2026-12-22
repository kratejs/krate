//! `krate-rs dev [dir] [--config <path>] [--port <n>] [--host <addr>]
//! [--open] [--qr] [--repl] [--verbose] [--eager] [--warm] [--out-dir <path>]`:
//! the dev server. Pages build on their first request; `--eager` builds
//! every page before serving (as `krate dev` in Go), `--warm` builds the
//! others in the background while idle. A config or env change restarts
//! the server with the new settings.

use std::io::BufRead as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use krate_config::cli::{Invocation, load_command};
use krate_dev::{ConfigSnapshot, DevOptions, Exit};

const C_RED: &str = "\x1b[31m";
const C_BOLD: &str = "\x1b[1m";
const C_CYAN: &str = "\x1b[36m";
const C_YELLOW: &str = "\x1b[33m";
const C_RESET: &str = "\x1b[0m";

const USAGE: &str = "Usage: krate dev [dir] [--config <path>] [--port <n>] [--host <addr>] [--open] [--qr] [--repl] [--verbose] [--eager] [--warm]

Start the dev server with file watching and live reload. Pages build on
their first request.
  --open        Open the browser once the server is up
  --host 0.0.0.0  Listen on the network; the LAN URL is printed for phone testing
  --qr          Print a QR code for the network URL (with --host)
  --repl        Terminal shortcuts: r + enter restarts, o opens the browser, c clears, h helps
  --port <n>    Listen port. Without it a busy port moves to the next free one; with it a busy port is an error
  --eager       Build every page before serving (as Go's krate dev does)
  --warm        Build the pages nobody asked for yet in the background while idle
";

const DEV_FLAGS: &[&str] = &["--eager", "--warm", "--qr", "--repl", "--open", "--verbose"];

fn flag_value(argv: &[String], name: &str) -> Option<String> {
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix(&format!("{name}=")) {
            return Some(v.to_owned());
        }
    }
    None
}

/// The project directory argument (before the config is read).
fn project_arg(argv: &[String]) -> PathBuf {
    let mut skip = false;
    for a in argv.iter().skip(1) {
        if skip {
            skip = false;
            continue;
        }
        if ["--config", "--port", "--host", "--out-dir", "--mode"].contains(&a.as_str()) {
            skip = true;
            continue;
        }
        if !a.starts_with('-') {
            return PathBuf::from(a);
        }
    }
    PathBuf::from(".")
}

fn open_browser(url: &str) {
    let prog = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    if let Ok(mut c) = std::process::Command::new(prog)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
}

pub fn run(argv: &[String]) -> ExitCode {
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let has = |f: &str| argv.iter().any(|a| a == f);
    let (eager, warm, qr, repl, open, verbose) = (
        has("--eager"),
        has("--warm"),
        has("--qr"),
        has("--repl"),
        has("--open"),
        has("--verbose"),
    );
    let port_flag = flag_value(argv, "--port");
    let host_flag = flag_value(argv, "--host");
    let out_flag = flag_value(argv, "--out-dir");
    let args: Vec<String> = argv
        .iter()
        .filter(|a| !DEV_FLAGS.contains(&a.as_str()))
        .cloned()
        .collect();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    // Terminal shortcuts: r restarts, o opens the browser.
    let repl_restart = Arc::new(tokio::sync::Notify::new());
    let url_slot: Arc<std::sync::Mutex<String>> = Arc::default();
    if repl {
        let restart = repl_restart.clone();
        let url = url_slot.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                match line.trim() {
                    "r" => restart.notify_one(),
                    "o" => open_browser(&url.lock().expect("url")),
                    "c" => print!("\x1b[2J\x1b[H"),
                    "h" => println!("  r restart, o open the browser, c clear, h help"),
                    _ => {}
                }
            }
        });
    }
    let stopping = Arc::new(AtomicBool::new(false));
    let mut first = true;
    let mut log_tee: Option<krate_dev::devlog::Tee> = None;
    loop {
        let snapshot = ConfigSnapshot::capture(&project_arg(argv));
        let loaded = match load_command(&Invocation::from_process(args.clone())) {
            Ok(l) => l,
            Err(msg) => {
                eprint!("{msg}");
                return ExitCode::FAILURE;
            }
        };
        // Mirror the console into .krate/dev.log for agents (MCP get_logs),
        // across restarts.
        if log_tee.is_none() {
            log_tee = krate_dev::devlog::tee(std::path::Path::new(&loaded.root));
        }
        eprint!("{}", loaded.stderr);
        let port = match &port_flag {
            Some(v) => match v.trim().parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => {
                    eprintln!(
                        "{C_RED}Error:{C_RESET} invalid --port {v:?}: expected an integer between 1 and 65535"
                    );
                    return ExitCode::FAILURE;
                }
            },
            None => u16::try_from(loaded.config.dev_port()).unwrap_or(3000),
        };
        // Go's devBindHost: devServer.host, then server.host, then loopback.
        let host = host_flag.clone().unwrap_or_else(|| {
            [&loaded.config.dev_server.host, &loaded.config.server.host]
                .into_iter()
                .map(|h| h.trim())
                .find(|h| !h.is_empty())
                .unwrap_or("127.0.0.1")
                .to_owned()
        });
        if first {
            println!("{C_BOLD}{C_CYAN}  Starting dev server...{C_RESET}");
        } else {
            println!("{C_BOLD}{C_CYAN}  Restarting dev server with the new settings...{C_RESET}");
        }
        let mut opts = DevOptions::new(PathBuf::from(&loaded.root), loaded.config.clone());
        opts.snapshot = snapshot;
        opts.port = port;
        opts.port_fixed = port_flag.is_some();
        opts.host = host.clone();
        opts.eager = eager;
        opts.warm = warm;
        opts.verbose = verbose;
        opts.env_mode = Some(loaded.flags.mode.clone());
        if out_flag.is_some() {
            opts.out_dir = Some(
                krate_build::Builder::for_project(&loaded.root, loaded.config.clone()).out_dir(),
            );
        }
        let open_now = open && first;
        let first_ready = first;
        let url = url_slot.clone();
        let bind_host = host.clone();
        let show_qr = qr || loaded.config.dev_server.qr;
        opts.on_ready = Some(Box::new(move |addr, _site| {
            let u = format!("http://localhost:{}/", addr.port());
            *url.lock().expect("url") = u.clone();
            if first_ready {
                print_network(&bind_host, addr.port(), show_qr);
            }
            if open_now {
                open_browser(&u);
            }
        }));
        let restart = repl_restart.clone();
        let stopping2 = stopping.clone();
        let shutdown = async move {
            tokio::select! {
                _ = krate_serve::shutdown_signal() => {
                    stopping2.store(true, Ordering::SeqCst);
                    println!("\n  Shutting down (press Ctrl+C again to force)...");
                    tokio::spawn(async {
                        krate_serve::shutdown_signal().await;
                        eprintln!("  Forced exit.");
                        std::process::exit(130);
                    });
                }
                _ = restart.notified() => {}
            }
        };
        match rt.block_on(krate_dev::run(opts, shutdown)) {
            Ok(Exit::Stopped) if stopping.load(Ordering::SeqCst) => return ExitCode::SUCCESS,
            Ok(Exit::Stopped) => println!("  {C_YELLOW}restarting (r){C_RESET}"),
            Ok(Exit::Restart(_)) => {}
            Err(e) => {
                eprintln!("{C_RED}Error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        }
        first = false;
    }
}

/// Whether an IPv4 address is private (Go's `net.IP.IsPrivate`).
fn is_private(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..32).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// The machine's IPv4 addresses other devices may reach, private ones
/// first (Go's `lanAddresses`; loopback and link-local left out).
fn lan_addresses() -> Vec<String> {
    let mut ips = local_ipv4s();
    ips.retain(|ip| !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified());
    ips.sort();
    ips.dedup();
    ips.sort_by_key(|ip| !is_private(*ip));
    ips.into_iter().map(|ip| ip.to_string()).collect()
}

/// Every local IPv4 address. Linux lists them in `/proc/net/fib_trie`
/// (its `/32 host LOCAL` entries); elsewhere the address of the default
/// route is used (no packet is sent).
fn local_ipv4s() -> Vec<std::net::Ipv4Addr> {
    if let Ok(t) = std::fs::read_to_string("/proc/net/fib_trie") {
        return fib_trie_locals(&t);
    }
    let route = || -> Option<std::net::Ipv4Addr> {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        s.connect("192.0.2.1:9").ok()?;
        match s.local_addr().ok()?.ip() {
            std::net::IpAddr::V4(ip) => Some(ip),
            std::net::IpAddr::V6(_) => None,
        }
    };
    route().into_iter().collect()
}

/// The local addresses of a `/proc/net/fib_trie` dump.
fn fib_trie_locals(text: &str) -> Vec<std::net::Ipv4Addr> {
    let mut out = Vec::new();
    let mut last: Option<std::net::Ipv4Addr> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(a) = t.strip_prefix("|-- ") {
            last = a.parse().ok();
        } else if t.starts_with("/32 host LOCAL")
            && let Some(ip) = last
            && !out.contains(&ip)
        {
            out.push(ip);
        }
    }
    out
}

/// The URLs other devices reach the dev server at (Go's
/// `devNetworkURLs`): one per LAN address when it listens on every
/// interface, the bound address when it is one non-loopback address,
/// none for loopback.
fn network_urls(bind_host: &str, port: u16, lan: &[String]) -> Vec<String> {
    let host = bind_host.trim().trim_matches(['[', ']']);
    let join = |h: &str| {
        if h.contains(':') {
            format!("http://[{h}]:{port}")
        } else {
            format!("http://{h}:{port}")
        }
    };
    let lower = host.to_ascii_lowercase();
    match host {
        "" | "0.0.0.0" | "::" => lan.iter().map(|ip| join(ip)).collect(),
        _ if lower == "localhost"
            || lower.ends_with(".localhost")
            || lower == "::1"
            || lower.starts_with("127.") =>
        {
            Vec::new()
        }
        h => vec![join(h)],
    }
}

/// The network URL, with a QR code for a phone (`--qr`) on a terminal, or
/// a hint when the server is not reachable from the network (Go's
/// `printDevNetwork`).
fn print_network(bind_host: &str, port: u16, show_qr: bool) {
    use std::io::IsTerminal as _;
    const C_GREEN: &str = "\x1b[32m";
    const C_GRAY: &str = "\x1b[90m";
    let urls = network_urls(bind_host, port, &lan_addresses());
    let Some(first) = urls.first() else {
        if !matches!(
            bind_host.trim().trim_matches(['[', ']']),
            "" | "0.0.0.0" | "::"
        ) {
            println!(
                "  {C_GRAY}network{C_RESET}    {C_GRAY}not exposed; set devServer.host to \"0.0.0.0\" (or run with --host 0.0.0.0) to test on a phone{C_RESET}"
            );
        }
        return;
    };
    for u in &urls {
        println!("  {C_GREEN}network{C_RESET}    -> {C_CYAN}{u}{C_RESET}");
    }
    if !show_qr {
        println!("  {C_GRAY}add --qr to show a QR code for your phone{C_RESET}");
        return;
    }
    if !std::io::stdout().is_terminal() {
        return;
    }
    let Some(m) = krate_dev::qr::encode(first) else {
        return;
    };
    println!();
    for line in krate_dev::qr::ansi_lines(&m) {
        println!("    {line}");
    }
    println!();
}

#[cfg(test)]
mod network_tests {
    use super::network_urls;

    #[test]
    fn network_urls_follow_the_bound_host() {
        let lan = ["192.168.1.20".to_owned(), "10.0.0.7".to_owned()];
        assert_eq!(
            network_urls("0.0.0.0", 3000, &lan),
            ["http://192.168.1.20:3000", "http://10.0.0.7:3000"]
        );
        assert_eq!(network_urls("[::]", 3000, &lan).len(), 2);
        assert!(network_urls("0.0.0.0", 3000, &[]).is_empty());
        assert!(network_urls("127.0.0.1", 3000, &lan).is_empty());
        assert!(network_urls("127.0.1.1", 3000, &lan).is_empty());
        assert!(network_urls("localhost", 3000, &lan).is_empty());
        assert!(network_urls("app.localhost", 3000, &lan).is_empty());
        assert_eq!(network_urls("10.0.0.5", 80, &lan), ["http://10.0.0.5:80"]);
        assert_eq!(network_urls("fd00::1", 80, &lan), ["http://[fd00::1]:80"]);
    }

    #[test]
    fn every_local_address_is_listed_private_first() {
        let trie = "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 0.0.0.0\n        /0 universe UNICAST\n     |-- 203.0.113.9\n        /32 host LOCAL\n     |-- 172.17.0.1\n        /32 host LOCAL\n     |-- 172.17.255.255\n        /32 link BROADCAST\n     |-- 127.0.0.1\n        /32 host LOCAL\nLocal:\n     |-- 192.168.1.4\n        /32 host LOCAL\n     |-- 203.0.113.9\n        /32 host LOCAL\n";
        let ips = super::fib_trie_locals(trie);
        assert_eq!(ips.len(), 4);
        let mut v = ips.clone();
        v.retain(|ip| !ip.is_loopback());
        v.sort();
        v.sort_by_key(|ip| !super::is_private(*ip));
        let s: Vec<String> = v.iter().map(ToString::to_string).collect();
        assert_eq!(s, ["172.17.0.1", "192.168.1.4", "203.0.113.9"]);
    }
}
