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
  --qr          Print the network URL for phone testing (with --host)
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
    loop {
        let snapshot = ConfigSnapshot::capture(&project_arg(argv));
        let loaded = match load_command(&Invocation::from_process(args.clone())) {
            Ok(l) => l,
            Err(msg) => {
                eprint!("{msg}");
                return ExitCode::FAILURE;
            }
        };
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
        let host = host_flag
            .clone()
            .unwrap_or_else(|| loaded.config.dev_server.host.trim().to_owned());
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
        if out_flag.is_some() {
            opts.out_dir = Some(
                krate_build::Builder::for_project(&loaded.root, loaded.config.clone()).out_dir(),
            );
        }
        let open_now = open && first;
        let url = url_slot.clone();
        let lan = qr && (host == "0.0.0.0" || host == "::");
        opts.on_ready = Some(Box::new(move |addr, _site| {
            let u = format!("http://localhost:{}/", addr.port());
            *url.lock().expect("url") = u.clone();
            if lan {
                println!(
                    "  Network: http://{}:{}/ (QR codes are not drawn by krate-rs yet)",
                    local_ip(),
                    addr.port()
                );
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

/// The machine's address on the local network (best effort).
fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "localhost".into())
}
