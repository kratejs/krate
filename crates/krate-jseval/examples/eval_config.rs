//! Evaluates a project's krate.config.* the way Go's config loader does
//! (configEvalBootstrap, command "build", mode "production", node shims,
//! empty env) and prints the raw JSON result.
//!
//! Usage: cargo run -p krate-jseval --example eval_config -- <dir|config file>

#[path = "../tests/support/bootstrap.rs"]
mod bootstrap;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const CONFIG_NAMES: &[&str] = &["krate.config.ts", "krate.config.js", "krate.config.mjs"];

fn find_config(arg: &Path) -> Option<PathBuf> {
    if arg.is_file() {
        return Some(arg.to_path_buf());
    }
    CONFIG_NAMES
        .iter()
        .map(|n| arg.join(n))
        .find(|p| p.is_file())
}

fn main() -> ExitCode {
    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("usage: eval_config <project dir | config file>");
        return ExitCode::from(2);
    };
    let arg = std::path::absolute(&arg).unwrap_or_else(|_| PathBuf::from(&arg));
    let Some(config) = find_config(&arg) else {
        eprintln!("no krate.config.ts/js/mjs in {}", arg.display());
        return ExitCode::from(2);
    };
    let dir = config.parent().unwrap_or(Path::new("/")).to_path_buf();
    let spec = format!("./{}", config.file_name().unwrap().to_string_lossy());
    let opts = krate_jseval::Options {
        source: bootstrap::config_eval_bootstrap(&spec, "build", "production"),
        resolve_dir: dir,
        sourcefile: Some("krate-config-bootstrap.ts".into()),
        await_jobs: true,
        node_shims: true,
        // Console output of the config goes to stderr so stdout stays JSON.
        console: Some(std::sync::Arc::new(|level, line| match level {
            krate_jseval::ConsoleLevel::Log => eprintln!("{line}"),
            krate_jseval::ConsoleLevel::Warn => eprintln!("WARN: {line}"),
            krate_jseval::ConsoleLevel::Error => eprintln!("ERROR: {line}"),
        })),
        ..Default::default()
    };
    match krate_jseval::eval(&opts) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            let kind = match &e {
                krate_jseval::EvalError::Module(_) => "module",
                krate_jseval::EvalError::Thrown(_) => "thrown",
                krate_jseval::EvalError::Runtime { .. } => "runtime",
                krate_jseval::EvalError::OutOfMemory { .. } => "out-of-memory",
                krate_jseval::EvalError::Timeout { .. } => "timeout",
                krate_jseval::EvalError::NoResult => "no-result",
                krate_jseval::EvalError::Engine { .. } => "engine",
            };
            eprintln!("evaluating {} failed ({kind}): {e}", config.display());
            ExitCode::FAILURE
        }
    }
}
