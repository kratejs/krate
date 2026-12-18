//! `krate-rs mcp [dir]`: the MCP server over stdio.

use std::process::ExitCode;

pub fn run(argv: &[String]) -> ExitCode {
    if argv.get(1).map(String::as_str) == Some("install") {
        return install(&argv[1..]);
    }
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!(
            "Usage: krate mcp [dir]\n\nRun the MCP server (Model Context Protocol) over stdio.\n"
        );
        return ExitCode::SUCCESS;
    }
    let mut roots = Vec::new();
    let mut allow_tasks = Vec::new();
    let mut tools = String::new();
    let (mut http, mut port, mut host, mut token) = (false, 0u16, String::new(), String::new());
    let mut verbose = false;
    let mut rest = vec![argv[0].clone()];
    let mut it = argv.iter().skip(1);
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .unwrap_or_default()
        };
        match flag {
            "--root" => roots.push(value()),
            "--allow-tasks" => allow_tasks.extend(
                value()
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty()),
            ),
            "--tools" => tools = value(),
            "--http" => http = true,
            "--port" => port = value().parse().unwrap_or(0),
            "--host" => host = value(),
            "--token" => token = value(),
            "--verbose" | "-v" => verbose = true,
            _ => {
                rest.push(a.clone());
                if inline.is_none() && a == "--config" {
                    rest.extend(it.next().cloned());
                }
            }
        }
    }
    let inv = krate_config::cli::Invocation::from_process(rest.clone());
    let loaded = match krate_config::cli::load_command(&inv) {
        Ok(l) => l,
        Err(e) => {
            eprint!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let root = std::path::PathBuf::from(&loaded.root);
    let mut environ = krate_config::environ::Environ::from_process();
    let files = environ.load(&loaded.root, "production").unwrap_or_default();
    let env = environ.merge(&files);
    let extra_roots = roots
        .iter()
        .map(|spec| match spec.split_once('=') {
            Some((n, p)) => (n.to_string(), std::path::PathBuf::from(p)),
            None => (String::new(), std::path::PathBuf::from(spec)),
        })
        .collect();
    let reload_inv = inv.clone();
    let opts = krate_tools::mcp::Options {
        root,
        extra_roots,
        config: Some(loaded.config),
        env,
        verbose,
        allow_tasks,
        tools,
        reload: Some(std::sync::Arc::new(move || {
            krate_config::cli::load_command(&reload_inv).map(|l| l.config)
        })),
    };
    if http {
        if port == 0 {
            port = 7331;
        }
        if token.is_empty() {
            token = std::env::var("KRATE_MCP_TOKEN").unwrap_or_default();
        }
        if host.is_empty() {
            host = "127.0.0.1".into();
        }
        let addr = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        eprintln!("  MCP HTTP server -> http://{addr}/mcp (POST; GET for SSE)");
        if let Err(e) = krate_tools::mcp::http::serve(opts, &addr, &token) {
            eprintln!("{C_RED}MCP HTTP error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    let mut server = krate_tools::mcp::Server::with_options(opts);
    match server.serve_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{C_RED}MCP error:{C_RESET} {e}");
            ExitCode::FAILURE
        }
    }
}

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_YELLOW: &str = "\x1b[33m";
const C_GRAY: &str = "\x1b[90m";
const C_RESET: &str = "\x1b[0m";

const INSTALL_USAGE: &str = "Usage: krate mcp install [dir] [--client C[,C...]|all] [--allow-tasks L] [--dry-run] [--force]\n\nWrite MCP client config files for `krate mcp`.\nMerges into existing files, preserving other servers and keys. A TOML or JSON file that\ncannot be merged safely is left alone and the snippet to add is printed.\n\nClients (project files, written by default unless noted):\n  claude    .mcp.json (Claude Code)\n  cursor    .cursor/mcp.json (Cursor)\n  vscode    .vscode/mcp.json (VS Code)\n  gemini    .gemini/settings.json (Gemini CLI), only with --client\n  opencode  opencode.json (opencode), only with --client\n  codex     .codex/config.toml (OpenAI Codex CLI, trusted projects only), only with --client\n  windsurf  ~/.codeium/windsurf/mcp_config.json (Windsurf, user-level), only by naming it\n  all       Every project client above (not windsurf)\n\nFlags:\n  --client C  Clients to configure: a name or comma list, or all (default: claude,cursor,vscode)\n  --allow-tasks L  Start the server with gated tools enabled: dev, browser, typecheck, format, test (comma list)\n  --dry-run   Print planned changes without writing files\n  --force     Replace an existing differing \"krate\" entry (JSON and Codex TOML files)\n";

/// `krate mcp install`: writes the MCP client configs.
fn install(argv: &[String]) -> ExitCode {
    use krate_tools::mcp::install::{self, Options, Status};
    let mut opts = Options::default();
    let mut rest = Vec::new();
    let mut it = argv.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                print!("{INSTALL_USAGE}");
                return ExitCode::SUCCESS;
            }
            "--dry-run" => opts.dry_run = true,
            "--force" => opts.force = true,
            "--client" => opts.client = it.next().cloned().unwrap_or_default(),
            "--allow-tasks" => {
                opts.allow_tasks = it
                    .next()
                    .map(|v| v.split(',').map(str::to_owned).collect())
                    .unwrap_or_default();
            }
            s if s.starts_with("--client=") => opts.client = s["--client=".len()..].to_owned(),
            s if s.starts_with("--allow-tasks=") => {
                opts.allow_tasks = s["--allow-tasks=".len()..]
                    .split(',')
                    .map(str::to_owned)
                    .collect();
            }
            _ => rest.push(a.clone()),
        }
    }
    if rest.len() > 1 {
        eprintln!(
            "{C_RED}Error:{C_RESET} unexpected arguments: {}",
            rest[1..].join(" ")
        );
        eprint!("{INSTALL_USAGE}");
        return ExitCode::FAILURE;
    }
    let root = match std::path::absolute(rest.first().map_or(".", String::as_str)) {
        Ok(p) if p.is_dir() => p,
        Ok(p) => {
            eprintln!(
                "{C_RED}Error:{C_RESET} project directory {} does not exist (check the path; `krate init` creates a new project)",
                p.display()
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let (command, args) = install::launcher(&root);
    opts.command = command;
    opts.args = args;
    let results = match install::install(&root, &opts) {
        Ok(r) => r,
        Err(errs) => {
            for e in errs {
                if e.file.is_empty() {
                    eprintln!("{C_RED}Error:{C_RESET} {}", e.message);
                    if !e.hint.is_empty() {
                        eprintln!("  hint: {}", e.hint);
                    }
                } else {
                    eprintln!("{}:{}:{}: {}", e.file, e.line, e.col, e.message);
                    if !e.source.is_empty() {
                        eprintln!("  {}", e.source);
                    }
                    if !e.hint.is_empty() {
                        eprintln!("  hint: {}", e.hint);
                    }
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let dry = opts.dry_run;
    if dry {
        println!("MCP install (dry run, no files written):");
    }
    let mut would = 0;
    for r in &results {
        let (d, c) = (&r.display, r.client);
        match r.status {
            Status::Created => {
                would += 1;
                println!(
                    "  {C_GREEN}+{C_RESET} {d} ({c}): {}",
                    if dry { "would create" } else { "created" }
                );
            }
            Status::Updated => {
                would += 1;
                println!(
                    "  {C_GREEN}+{C_RESET} {d} ({c}): {}",
                    if dry { "would update" } else { "updated" }
                );
            }
            Status::Overwritten => {
                would += 1;
                println!(
                    "  {C_GREEN}+{C_RESET} {d} ({c}): {}",
                    if dry {
                        "would update (replace existing \"krate\" entry)"
                    } else {
                        "updated (replaced existing \"krate\" entry)"
                    }
                );
            }
            Status::Unchanged => {
                println!("  {C_GRAY}-{C_RESET} {d} ({c}): unchanged (already configured)")
            }
            Status::Conflict => println!(
                "  {C_YELLOW}!{C_RESET} {d} ({c}): skipped (existing \"krate\" entry differs; re-run with --force to replace)"
            ),
            Status::Snippet => {
                println!(
                    "  {C_YELLOW}!{C_RESET} {d} ({c}): not changed (cannot merge safely); add this by hand:"
                );
                for l in r.snippet.trim_end_matches('\n').split('\n') {
                    println!("      {l}");
                }
            }
        }
    }
    if dry && would > 0 {
        println!("Re-run without --dry-run to write these files.");
    }
    ExitCode::SUCCESS
}
