//! `krate serve|preview [dir]` builds, then serves the output; `krate start`
//! serves an existing build. Port precedence: --port, KRATE_SERVE_PORT, PORT, then
//! `server.port`; host: --host, KRATE_SERVE_HOST, then `server.host`.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use krate_config::cli::parse_port;
use krate_serve::{BuiltSite, ServeOptions, Server};

use crate::cli::{C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, Cli};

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

pub fn run(cli: &Cli) -> ExitCode {
    let cmd = cli.command();
    let no_build = cmd == "start" || cli.flags.no_build;
    let verbose = cli.flags.verbose;
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let _log = project.log(cmd);
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let port = match (cli.flags.port, env("KRATE_SERVE_PORT"), env("PORT")) {
        (Some(p), _, _) => Ok(p),
        (None, Some(v), _) => parse_port("KRATE_SERVE_PORT", &v),
        (None, None, Some(v)) => parse_port("PORT", &v),
        (None, None, None) => {
            let p = project.config.server_port();
            u16::try_from(p).map_err(|_| format!("invalid server.port {p}"))
        }
    };
    let port = match port {
        Ok(p) => p,
        Err(e) => {
            krate_diag::errln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let host = Some(cli.flags.host.clone())
        .filter(|h| !h.is_empty())
        .or_else(|| env("KRATE_SERVE_HOST"))
        .unwrap_or_else(|| project.config.server.host.trim().to_owned());

    let start = Instant::now();
    let env_mode = Some(project.env_mode.clone());
    let builder = project.builder();
    let out = builder.out_dir();
    if no_build {
        if !has_build_output(&out) {
            krate_diag::errln!(
                "{C_RED}Error:{C_RESET} no build output found in {}",
                out.display()
            );
            krate_diag::errln!(
                "  Run `krate build` first, or use `krate serve` to build and serve in one step."
            );
            return ExitCode::FAILURE;
        }
        krate_diag::outln!(
            "{C_BOLD}{C_CYAN}  Serving existing build in {}...{C_RESET}",
            out.display()
        );
    } else {
        krate_diag::outln!("{C_BOLD}{C_CYAN}  Building for preview...{C_RESET}");
        match project.build(&builder, &krate_build::BuildOptions::default()) {
            Ok(report) if report.succeeded() => {
                if !report.diagnostics.is_empty() {
                    krate_diag::err!("{}", krate_diag::format_diagnostics(&report.diagnostics));
                }
                krate_diag::outln!(
                    "{C_BOLD}{C_GREEN}  Build complete. Starting server...{C_RESET}"
                );
            }
            Ok(report) => {
                krate_diag::err!("{}", krate_diag::format_diagnostics(&report.diagnostics));
                krate_diag::errln!("{C_RED}Build error:{C_RESET} the build failed");
                return ExitCode::FAILURE;
            }
            Err(failure) => {
                krate_diag::errln!("{}", krate_diag::format_diagnostics(&failure.diagnostics));
                krate_diag::errln!(
                    "{C_RED}Build error:{C_RESET} the build failed; the previous output was kept"
                );
                return ExitCode::FAILURE;
            }
        }
    }

    crate::display::leave_signals();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            krate_diag::errln!("{C_RED}Serve error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let (root, config) = (project.root, project.config);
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
        krate_diag::outln!(
            "{C_BOLD}{C_GREEN}  Krate server ready{C_RESET} at {shown} ({:.0?})",
            start.elapsed()
        );
        server.run(shutdown()).await
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            krate_diag::errln!("{C_RED}Serve error:{C_RESET} {e}");
            ExitCode::FAILURE
        }
    }
}

/// The first SIGINT/SIGTERM starts a graceful shutdown; a second one exits
/// at once.
async fn shutdown() {
    krate_serve::shutdown_signal().await;
    krate_diag::outln!("\n  Shutting down (press Ctrl+C again to force)...");
    tokio::spawn(async {
        krate_serve::shutdown_signal().await;
        krate_diag::errln!("  Forced exit.");
        crate::display::exit(130);
    });
}
