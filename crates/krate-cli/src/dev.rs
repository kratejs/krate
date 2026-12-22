//! `krate dev [dir]`: the dev server. Pages build on their first request;
//! `--eager` builds every page before serving, `--warm` builds the others in
//! the background while idle. A config or env change restarts the server
//! with the new settings.

use std::io::BufRead as _;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use krate_dev::{ConfigSnapshot, DevOptions, Exit};

use crate::cli::{C_BOLD, C_CYAN, C_RED, C_RESET, C_YELLOW, Cli};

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

pub fn run(cli: &Cli) -> ExitCode {
    let flags = &cli.flags;
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            krate_diag::errln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    // Terminal shortcuts: r restarts, o opens the browser.
    let repl_restart = Arc::new(tokio::sync::Notify::new());
    let url_slot: Arc<std::sync::Mutex<String>> = Arc::default();
    if flags.repl {
        let restart = repl_restart.clone();
        let url = url_slot.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                match line.trim() {
                    "r" => restart.notify_one(),
                    "o" => open_browser(&url.lock().expect("url")),
                    "c" => krate_diag::out!("\x1b[2J\x1b[H"),
                    "h" => krate_diag::outln!("  r restart, o open the browser, c clear, h help"),
                    _ => {}
                }
            }
        });
    }
    let stopping = Arc::new(AtomicBool::new(false));
    let mut first = true;
    let mut logs = None;
    loop {
        let snapshot = ConfigSnapshot::capture(Path::new(cli.dir()));
        let project = match cli.load() {
            Ok(p) => p,
            Err(code) => return code,
        };
        // Mirror the console into .krate/dev.log for agents (MCP get_logs),
        // across restarts.
        if logs.is_none() {
            logs = Some((krate_dev::devlog::tee(&project.root), project.log("dev")));
        }
        let port = flags
            .port
            .unwrap_or_else(|| u16::try_from(project.config.dev_port()).unwrap_or(3000));
        // Go's devBindHost: devServer.host, then server.host, then loopback.
        let config = &project.config;
        let host = [&flags.host, &config.dev_server.host, &config.server.host]
            .into_iter()
            .map(|h| h.trim())
            .find(|h| !h.is_empty())
            .unwrap_or("127.0.0.1")
            .to_owned();
        if first {
            krate_diag::outln!("{C_BOLD}{C_CYAN}  Starting dev server...{C_RESET}");
        } else {
            krate_diag::outln!(
                "{C_BOLD}{C_CYAN}  Restarting dev server with the new settings...{C_RESET}"
            );
        }
        let mut opts = DevOptions::new(project.root.clone(), project.config.clone());
        opts.snapshot = snapshot;
        opts.port = port;
        opts.port_fixed = flags.port.is_some();
        opts.host = host.clone();
        opts.eager = flags.eager;
        opts.warm = flags.warm;
        opts.verbose = flags.verbose;
        opts.env_mode = Some(flags.mode.clone());
        if !flags.out_dir.is_empty() {
            opts.out_dir = Some(project.builder().out_dir());
        }
        let open_now = flags.open && first;
        let first_ready = first;
        let url = url_slot.clone();
        let bind_host = host.clone();
        let show_qr = flags.qr || project.config.dev_server.qr;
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
                    krate_diag::outln!("\n  Shutting down (press Ctrl+C again to force)...");
                    tokio::spawn(async {
                        krate_serve::shutdown_signal().await;
                        krate_diag::errln!("  Forced exit.");
                        crate::display::exit(130);
                    });
                }
                _ = restart.notified() => {}
            }
        };
        match rt.block_on(krate_dev::run(opts, shutdown)) {
            Ok(Exit::Stopped) if stopping.load(Ordering::SeqCst) => return ExitCode::SUCCESS,
            Ok(Exit::Stopped) => krate_diag::outln!("  {C_YELLOW}restarting (r){C_RESET}"),
            Ok(Exit::Restart(_)) => {}
            Err(e) => {
                krate_diag::errln!("{C_RED}Error:{C_RESET} {e}");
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
    const C_GREEN: &str = "\x1b[32m";
    const C_GRAY: &str = "\x1b[90m";
    let urls = network_urls(bind_host, port, &lan_addresses());
    let Some(first) = urls.first() else {
        if !matches!(
            bind_host.trim().trim_matches(['[', ']']),
            "" | "0.0.0.0" | "::"
        ) {
            krate_diag::outln!(
                "  {C_GRAY}network{C_RESET}    {C_GRAY}not exposed; set devServer.host to \"0.0.0.0\" (or run with --host 0.0.0.0) to test on a phone{C_RESET}"
            );
        }
        return;
    };
    for u in &urls {
        krate_diag::outln!("  {C_GREEN}network{C_RESET}    -> {C_CYAN}{u}{C_RESET}");
    }
    if !show_qr {
        krate_diag::outln!("  {C_GRAY}add --qr to show a QR code for your phone{C_RESET}");
        return;
    }
    let caps = krate_diag::term::caps().out;
    if !(caps.terminal && caps.color && caps.unicode) {
        return;
    }
    let Some(m) = krate_dev::qr::encode(first) else {
        return;
    };
    krate_diag::outln!();
    for line in krate_dev::qr::ansi_lines(&m) {
        krate_diag::outln!("    {line}");
    }
    krate_diag::outln!();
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
