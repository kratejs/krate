//! `krate-rs deploy [dir] [--target netlify|vercel|cloudflare|gh-pages|docker|node]
//! [--static-only]`: builds the site, then writes the host's adapter files.

use std::process::ExitCode;

use krate_build::{BuildOptions, deploy};

use crate::cli::{C_BOLD, C_CYAN, C_GRAY, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli};

pub fn run(cli: &Cli) -> ExitCode {
    let static_only = cli.flags.static_only;
    let mut project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let _log = project.log("deploy");
    let target = [&cli.flags.target, &project.config.deploy.target]
        .into_iter()
        .find(|t| !t.is_empty())
        .cloned()
        .unwrap_or_else(|| "netlify".into());
    if let Err(e) = deploy::check_target(&target) {
        krate_diag::errln!("{C_RED}Deploy error:{C_RESET} {e}");
        return ExitCode::FAILURE;
    }
    project.config.deploy.target.clone_from(&target);
    let (root, cfg) = (&project.root, &project.config);
    let mut builder = project.builder();
    builder.static_host = deploy::is_static_host(&target, cfg, static_only);
    let out = builder.out_dir();
    krate_diag::outln!(
        "{C_BOLD}{C_CYAN}  Building {} -> {}{C_RESET}",
        root.display(),
        out.display()
    );
    match project.build(&builder, &BuildOptions::default()) {
        Ok(r) if r.succeeded() => {
            if !r.diagnostics.is_empty() {
                crate::cli::report(&project.root, &r.diagnostics);
            }
        }
        Ok(r) => {
            crate::cli::report(&project.root, &r.diagnostics);
            krate_diag::errln!("{C_RED}Build error:{C_RESET} the build failed");
            return ExitCode::FAILURE;
        }
        Err(f) => {
            crate::cli::report(&project.root, &f.diagnostics);
            krate_diag::errln!(
                "{C_RED}Build error:{C_RESET} the build failed; the previous output was kept"
            );
            return ExitCode::FAILURE;
        }
    }
    let features = deploy::project_features(root, &out);
    let res = deploy::emit(&target, cfg, root, &out, static_only);
    if target == "gh-pages" {
        for w in deploy::github_pages_warnings(cfg, &out) {
            krate_diag::errln!("{C_YELLOW}! warning:{C_RESET} {w}");
        }
    }
    let files = match res {
        Ok(f) => f,
        Err(e) => {
            krate_diag::errln!("{C_RED}Deploy error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if static_only && !features.is_empty() {
        krate_diag::errln!(
            "{C_YELLOW}! --static-only:{C_RESET} publishing static pages only; {} will not run on {target}",
            features.join(", ")
        );
    }
    krate_diag::outln!(
        "{C_BOLD}{C_GREEN}  {target} adapter ready{C_RESET} ({} file(s))",
        files.len()
    );
    for f in &files {
        if let Ok(rel) = f.strip_prefix(root) {
            krate_diag::outln!("    {C_GRAY}{}{C_RESET}", krate_build::check::site_rel(rel));
        }
    }
    if target == "node" {
        krate_diag::outln!(
            "    run it with {C_CYAN}node {}/.krate/server/server.mjs{C_RESET} (the portable Node server), or {C_CYAN}krate start{C_RESET} (the Rust server)",
            out.strip_prefix(root)
                .map_or_else(|_| out.display().to_string(), krate_build::check::site_rel)
        );
    }
    ExitCode::SUCCESS
}
