//! `krate-rs serve|preview [dir] [--config <path>] [--port <n>] [--host <addr>] [--no-build]`
//! builds, then serves the output; `krate-rs start` serves an existing
//! build. Port precedence: --port, KRATE_SERVE_PORT, PORT, then
//! `server.port`; host: --host, KRATE_SERVE_HOST, then `server.host`.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use krate_config::cli::{Invocation, load_command};
use krate_serve::{BuiltSite, ServeOptions, Server};

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_CYAN: &str = "\x1b[36m";
const C_BOLD: &str = "\x1b[1m";
const C_RESET: &str = "\x1b[0m";

fn usage(cmd: &str) -> String {
    let no_build = if cmd == "start" { "" } else { " [--no-build]" };
    let what = if cmd == "start" {
        "Serve the existing build output without rebuilding (production start).\nRun `krate build` first. `krate serve` builds and then serves.\n"
    } else {
        "Build, then serve the output (preview production locally).\n`preview` is an alias for `serve`; use `krate start` to serve an existing build.\n"
    };
    format!(
        "Usage: krate {cmd} [dir] [--config <path>] [--port <n>] [--host <addr>]{no_build}\n\n{what}Port precedence: --port, KRATE_SERVE_PORT, PORT, then server.port / devServer.port.\n"
    )
}

fn parse_port(source: &str, v: &str) -> Result<u16, String> {
    match v.trim().parse::<u32>() {
        Ok(n) if (1..=65535).contains(&n) => Ok(n as u16),
        _ => Err(format!(
            "invalid {source} {v:?}: expected an integer between 1 and 65535"
        )),
    }
}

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

/// Whether the output directory holds a finished build.
fn has_build_output(out: &Path) -> bool {
    if out.join(".krate/manifest.json").is_file() || out.join("index.html").is_file() {
        return true;
    }
    fn any_html(d: &Path, depth: u32) -> bool {
        let Ok(rd) = std::fs::read_dir(d) else {
            return false;
        };
        rd.flatten().any(|e| {
            let p = e.path();
            if p.is_dir() {
                depth < 8 && any_html(&p, depth + 1)
            } else {
                p.extension().is_some_and(|x| x == "html")
            }
        })
    }
    any_html(out, 0)
}

pub fn run(argv: &[String]) -> ExitCode {
    let cmd = argv[0].as_str();
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!("{}", usage(cmd));
        return ExitCode::SUCCESS;
    }
    let no_build = cmd == "start" || argv.iter().any(|a| a == "--no-build");
    let verbose = argv.iter().any(|a| a == "--verbose");
    let port_flag = flag_value(argv, "--port");
    let host_flag = flag_value(argv, "--host");
    let args: Vec<String> = argv
        .iter()
        .filter(|a| *a != "--no-build" && *a != "--verbose")
        .cloned()
        .collect();
    let loaded = match load_command(&Invocation::from_process(args)) {
        Ok(l) => l,
        Err(msg) => {
            eprint!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    eprint!("{}", loaded.stderr);
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let port = match (&port_flag, env("KRATE_SERVE_PORT"), env("PORT")) {
        (Some(v), _, _) => parse_port("--port", v),
        (None, Some(v), _) => parse_port("KRATE_SERVE_PORT", &v),
        (None, None, Some(v)) => parse_port("PORT", &v),
        (None, None, None) => {
            let p = loaded.config.server_port();
            u16::try_from(p).map_err(|_| format!("invalid server.port {p}"))
        }
    };
    let port = match port {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let host = host_flag
        .or_else(|| env("KRATE_SERVE_HOST"))
        .unwrap_or_else(|| loaded.config.server.host.trim().to_owned());

    let start = Instant::now();
    let env_mode = Some(loaded.flags.mode.clone());
    let mut builder = krate_build::Builder::for_project(&loaded.root, loaded.config.clone());
    builder.env_mode = env_mode.clone();
    let out = builder.out_dir();
    if no_build {
        if !has_build_output(&out) {
            eprintln!(
                "{C_RED}Error:{C_RESET} no build output found in {}",
                out.display()
            );
            eprintln!(
                "  Run `krate build` first, or use `krate serve` to build and serve in one step."
            );
            return ExitCode::FAILURE;
        }
        println!(
            "{C_BOLD}{C_CYAN}  Serving existing build in {}...{C_RESET}",
            out.display()
        );
    } else {
        println!("{C_BOLD}{C_CYAN}  Building for preview...{C_RESET}");
        match builder.build(&krate_build::BuildOptions::default()) {
            Ok(report) if report.succeeded() => {
                if !report.diagnostics.is_empty() {
                    eprint!("{}", krate_diag::format_diagnostics(&report.diagnostics));
                }
                println!("{C_BOLD}{C_GREEN}  Build complete. Starting server...{C_RESET}");
            }
            Ok(report) => {
                eprint!("{}", krate_diag::format_diagnostics(&report.diagnostics));
                eprintln!("{C_RED}Build error:{C_RESET} the build failed");
                return ExitCode::FAILURE;
            }
            Err(failure) => {
                eprintln!("{}", krate_diag::format_diagnostics(&failure.diagnostics));
                eprintln!(
                    "{C_RED}Build error:{C_RESET} the build failed; the previous output was kept"
                );
                return ExitCode::FAILURE;
            }
        }
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("{C_RED}Serve error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let root = std::path::PathBuf::from(&loaded.root);
    let config = loaded.config;
    let result: Result<(), String> = rt.block_on(async move {
        let site = Arc::new(BuiltSite::open(&out)?);
        let hooks = krate_dev::plugin_serve_hooks(&root, &config)?;
        let image_renderer: krate_serve::server::ImageRenderer = Arc::new(|body| {
            let s = std::str::from_utf8(body).map_err(|e| e.to_string())?;
            let spec = krate_build::ogimage::parse_spec(s)?;
            krate_build::ogimage::render(&spec).map_err(|e| e.to_string())
        });
        let server = Server::bind(
            ServeOptions {
                root,
                config,
                host,
                port,
                log_requests: verbose,
                dev: false,
                hooks,
                image_renderer: Some(image_renderer),
                env_mode,
            },
            site,
        )
        .await?;
        let addr = server.local_addr();
        let shown = if addr.ip().is_unspecified() {
            format!("http://localhost:{}", addr.port())
        } else {
            format!("http://{addr}")
        };
        println!(
            "{C_BOLD}{C_GREEN}  Krate server ready{C_RESET} at {shown} ({:.0?})",
            start.elapsed()
        );
        server.run(shutdown()).await
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{C_RED}Serve error:{C_RESET} {e}");
            ExitCode::FAILURE
        }
    }
}

/// The first SIGINT/SIGTERM starts a graceful shutdown; a second one exits
/// at once.
async fn shutdown() {
    krate_serve::shutdown_signal().await;
    println!("\n  Shutting down (press Ctrl+C again to force)...");
    tokio::spawn(async {
        krate_serve::shutdown_signal().await;
        eprintln!("  Forced exit.");
        std::process::exit(130);
    });
}
