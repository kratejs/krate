//! `krate-rs deploy [dir] [--target netlify|vercel|cloudflare|gh-pages|docker|node]
//! [--static-only]`: builds the site, then writes the host's adapter files.

use std::process::ExitCode;

use krate_build::deploy;
use krate_build::{BuildOptions, Builder};
use krate_config::cli::{Invocation, load_command};

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_YELLOW: &str = "\x1b[33m";
const C_CYAN: &str = "\x1b[36m";
const C_GRAY: &str = "\x1b[90m";
const C_BOLD: &str = "\x1b[1m";
const C_RESET: &str = "\x1b[0m";

pub fn run(argv: &[String]) -> ExitCode {
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!(
            "Usage: krate deploy [dir] [--target netlify|vercel|cloudflare|gh-pages|docker|node] [--static-only]\n\nBuild the site and write host adapter files (_redirects/_headers, vercel.json, Dockerfile),\nand, for sites with server features, the portable server (server.mjs, or the platform's function).\n"
        );
        return ExitCode::SUCCESS;
    }
    let mut target_flag = None;
    let mut static_only = false;
    let mut args = Vec::new();
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if a == "--target" {
            target_flag = it.next().cloned();
        } else if let Some(v) = a.strip_prefix("--target=") {
            target_flag = Some(v.to_owned());
        } else if a == "--static-only" {
            static_only = true;
        } else {
            args.push(a.clone());
        }
    }
    let loaded = match load_command(&Invocation::from_process(args)) {
        Ok(l) => l,
        Err(msg) => {
            eprint!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    eprint!("{}", loaded.stderr);
    let mut cfg = loaded.config;
    let target = target_flag
        .filter(|t| !t.is_empty())
        .or_else(|| (!cfg.deploy.target.is_empty()).then(|| cfg.deploy.target.clone()))
        .unwrap_or_else(|| "netlify".into());
    if let Err(e) = deploy::check_target(&target) {
        eprintln!("{C_RED}Deploy error:{C_RESET} {e}");
        return ExitCode::FAILURE;
    }
    cfg.deploy.target.clone_from(&target);
    let root = std::path::PathBuf::from(&loaded.root);
    let builder = Builder::for_project(&root, cfg.clone());
    let out = builder.out_dir();
    println!(
        "{C_BOLD}{C_CYAN}  Building {} -> {}{C_RESET}",
        loaded.root,
        out.display()
    );
    match builder.build(&BuildOptions::default()) {
        Ok(r) if r.succeeded() => {
            if !r.diagnostics.is_empty() {
                eprint!("{}", krate_diag::format_diagnostics(&r.diagnostics));
            }
        }
        Ok(r) => {
            eprint!("{}", krate_diag::format_diagnostics(&r.diagnostics));
            eprintln!("{C_RED}Build error:{C_RESET} the build failed");
            return ExitCode::FAILURE;
        }
        Err(f) => {
            eprint!("{}", krate_diag::format_diagnostics(&f.diagnostics));
            eprintln!(
                "{C_RED}Build error:{C_RESET} the build failed; the previous output was kept"
            );
            return ExitCode::FAILURE;
        }
    }
    let features = deploy::server_features(&out);
    let res = deploy::emit(&target, &cfg, &root, &out, static_only);
    if target == "gh-pages" {
        for w in deploy::github_pages_warnings(&cfg, &out) {
            eprintln!("{C_YELLOW}! warning:{C_RESET} {w}");
        }
    }
    let files = match res {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{C_RED}Deploy error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if static_only && !features.is_empty() {
        eprintln!(
            "{C_YELLOW}! --static-only:{C_RESET} publishing static pages only; {} will not run on {target}",
            features.join(", ")
        );
    }
    println!(
        "{C_BOLD}{C_GREEN}  {target} adapter ready{C_RESET} ({} file(s))",
        files.len()
    );
    for f in &files {
        if let Ok(rel) = f.strip_prefix(&root) {
            println!("    {C_GRAY}{}{C_RESET}", krate_build::check::site_rel(rel));
        }
    }
    if target == "node" {
        println!(
            "    run it with {C_CYAN}node {}/.krate/server/server.mjs{C_RESET} (the portable Node server), or {C_CYAN}krate start{C_RESET} (the Rust server)",
            out.strip_prefix(&root).map_or_else(
                |_| out.display().to_string(),
                |r| krate_build::check::site_rel(r)
            )
        );
    }
    ExitCode::SUCCESS
}
