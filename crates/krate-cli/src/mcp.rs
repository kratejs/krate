//! `krate-rs mcp [dir]`: the MCP server over stdio.

use std::process::ExitCode;

pub fn run(argv: &[String]) -> ExitCode {
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!(
            "Usage: krate mcp [dir]\n\nRun the MCP server (Model Context Protocol) over stdio.\n"
        );
        return ExitCode::SUCCESS;
    }
    if argv.iter().any(|a| a == "--http") {
        eprintln!("krate-rs mcp: --http is not supported yet; use stdio");
        return ExitCode::FAILURE;
    }
    let dir = argv
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map_or(".", String::as_str);
    let root = match std::path::absolute(dir) {
        Ok(p) if p.is_dir() => p,
        _ => {
            eprintln!("krate-rs mcp: project directory {dir} does not exist");
            return ExitCode::FAILURE;
        }
    };
    let mut server = krate_tools::mcp::Server::new(root);
    match server.serve_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("krate-rs mcp: {e}");
            ExitCode::FAILURE
        }
    }
}
