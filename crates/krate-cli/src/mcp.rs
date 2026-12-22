//! `krate mcp [dir]`: the MCP server over stdio.

use std::process::ExitCode;

use crate::cli::{C_GRAY, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, fail};

pub fn run(cli: &Cli) -> ExitCode {
    if cli.dir() == "install" {
        return install(cli);
    }
    let flags = &cli.flags;
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let mut environ = krate_config::environ::Environ::from_process();
    let files = environ
        .load(&project.root.to_string_lossy(), "production")
        .unwrap_or_default();
    let env = environ.merge(&files);
    let extra_roots = flags
        .roots
        .iter()
        .map(|spec| match spec.split_once('=') {
            Some((n, p)) => (n.to_string(), std::path::PathBuf::from(p)),
            None => (String::new(), std::path::PathBuf::from(spec)),
        })
        .collect();
    let reload_inv = cli.invocation();
    let opts = krate_tools::mcp::Options {
        root: project.root,
        extra_roots,
        config: Some(project.config),
        env,
        verbose: flags.verbose,
        allow_tasks: flags.allow_tasks.clone(),
        tools: flags.tools.clone(),
        reload: Some(std::sync::Arc::new(move || {
            krate_config::cli::load_command(&reload_inv).map(|l| l.config)
        })),
    };
    if flags.http {
        let port = flags.port.unwrap_or(7331);
        let or = |v: &String, other: String| if v.is_empty() { other } else { v.clone() };
        let token = or(
            &flags.token,
            std::env::var("KRATE_MCP_TOKEN").unwrap_or_default(),
        );
        let host = or(&flags.host, "127.0.0.1".into());
        let addr = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        krate_diag::errln!("  MCP HTTP server -> http://{addr}/mcp (POST; GET for SSE)");
        if let Err(e) = krate_tools::mcp::http::serve(opts, &addr, &token) {
            krate_diag::errln!("{C_RED}MCP HTTP error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    let mut server = krate_tools::mcp::Server::with_options(opts);
    match server.serve_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            krate_diag::errln!("{C_RED}MCP error:{C_RESET} {e}");
            ExitCode::FAILURE
        }
    }
}

const INSTALL_USAGE: &str = "Usage: krate mcp install [dir] [--client C[,C...]|all] [--allow-tasks L] [--dry-run] [--force]\n\nWrite MCP client config files for `krate mcp`.\nMerges into existing files, preserving other servers and keys. A TOML or JSON file that\ncannot be merged safely is left alone and the snippet to add is printed.\n\nClients (project files, written by default unless noted):\n  claude    .mcp.json (Claude Code)\n  cursor    .cursor/mcp.json (Cursor)\n  vscode    .vscode/mcp.json (VS Code)\n  gemini    .gemini/settings.json (Gemini CLI), only with --client\n  opencode  opencode.json (opencode), only with --client\n  codex     .codex/config.toml (OpenAI Codex CLI, trusted projects only), only with --client\n  windsurf  ~/.codeium/windsurf/mcp_config.json (Windsurf, user-level), only by naming it\n  all       Every project client above (not windsurf)\n\nFlags:\n  --client C  Clients to configure: a name or comma list, or all (default: claude,cursor,vscode)\n  --allow-tasks L  Start the server with gated tools enabled: dev, browser, typecheck, format, test (comma list)\n  --dry-run   Print planned changes without writing files\n  --force     Replace an existing differing \"krate\" entry (JSON and Codex TOML files)\n";

/// `krate mcp install`: writes the MCP client configs.
fn install(cli: &Cli) -> ExitCode {
    use krate_tools::mcp::install::{self, Options, Status};
    let rest = &cli.args[2..];
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        krate_diag::out!("{INSTALL_USAGE}");
        return ExitCode::SUCCESS;
    }
    if rest.len() > 1 {
        krate_diag::errln!(
            "{C_RED}Error:{C_RESET} unexpected arguments: {}",
            rest[1..].join(" ")
        );
        krate_diag::err!("{INSTALL_USAGE}");
        return ExitCode::FAILURE;
    }
    let root = match crate::cli::project_dir(rest.first().map_or(".", String::as_str)) {
        Ok(p) => p,
        Err(e) => return fail("Error", e),
    };
    let mut opts = Options {
        dry_run: cli.flags.dry_run,
        force: cli.flags.force,
        client: cli.flags.client.clone(),
        allow_tasks: cli.flags.allow_tasks.clone(),
        ..Default::default()
    };
    let (command, args) = install::launcher(&root);
    opts.command = command;
    opts.args = args;
    let results = match install::install(&root, &opts) {
        Ok(r) => r,
        Err(errs) => {
            for e in errs {
                if e.file.is_empty() {
                    krate_diag::errln!("{C_RED}Error:{C_RESET} {}", e.message);
                    if !e.hint.is_empty() {
                        krate_diag::errln!("  hint: {}", e.hint);
                    }
                } else {
                    krate_diag::errln!("{}:{}:{}: {}", e.file, e.line, e.col, e.message);
                    if !e.source.is_empty() {
                        krate_diag::errln!("  {}", e.source);
                    }
                    if !e.hint.is_empty() {
                        krate_diag::errln!("  hint: {}", e.hint);
                    }
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let dry = opts.dry_run;
    if dry {
        krate_diag::outln!("MCP install (dry run, no files written):");
    }
    let mut would = 0;
    for r in &results {
        let (d, c) = (&r.display, r.client);
        match r.status {
            Status::Created => {
                would += 1;
                krate_diag::outln!(
                    "  {C_GREEN}+{C_RESET} {d} ({c}): {}",
                    if dry { "would create" } else { "created" }
                );
            }
            Status::Updated => {
                would += 1;
                krate_diag::outln!(
                    "  {C_GREEN}+{C_RESET} {d} ({c}): {}",
                    if dry { "would update" } else { "updated" }
                );
            }
            Status::Overwritten => {
                would += 1;
                krate_diag::outln!(
                    "  {C_GREEN}+{C_RESET} {d} ({c}): {}",
                    if dry {
                        "would update (replace existing \"krate\" entry)"
                    } else {
                        "updated (replaced existing \"krate\" entry)"
                    }
                );
            }
            Status::Unchanged => {
                krate_diag::outln!("  {C_GRAY}-{C_RESET} {d} ({c}): unchanged (already configured)")
            }
            Status::Conflict => krate_diag::outln!(
                "  {C_YELLOW}!{C_RESET} {d} ({c}): skipped (existing \"krate\" entry differs; re-run with --force to replace)"
            ),
            Status::Snippet => {
                krate_diag::outln!(
                    "  {C_YELLOW}!{C_RESET} {d} ({c}): not changed (cannot merge safely); add this by hand:"
                );
                for l in r.snippet.trim_end_matches('\n').split('\n') {
                    krate_diag::outln!("      {l}");
                }
            }
        }
    }
    if dry && would > 0 {
        krate_diag::outln!("Re-run without --dry-run to write these files.");
    }
    ExitCode::SUCCESS
}
