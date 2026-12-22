//! Worker declarations and the rules for the environment of a start request.

use serde::{Deserialize, Serialize};

use crate::manifest::nil;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RestartPolicy {
    /// `never` (also when empty), `onFailure` or `always`.
    #[serde(deserialize_with = "nil", skip_serializing_if = "String::is_empty")]
    pub policy: String,
    /// Restarts in a row before the worker counts as failed; 0 means 5.
    #[serde(deserialize_with = "nil", skip_serializing_if = "is_zero")]
    pub max: i64,
    /// Delay before the first restart; 0 means 200 ms.
    #[serde(deserialize_with = "nil", skip_serializing_if = "is_zero")]
    pub backoff_ms: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// One background worker process of `app.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkerSpec {
    pub name: String,
    pub runtime: String,
    pub entry: String,
    #[serde(deserialize_with = "nil", skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(deserialize_with = "nil", skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// What the worker may call in the SDK. Empty means nothing.
    #[serde(deserialize_with = "nil", skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
    #[serde(deserialize_with = "nil")]
    pub restart: RestartPolicy,
    #[serde(deserialize_with = "nil", skip_serializing_if = "std::ops::Not::not")]
    pub autostart: bool,
}

fn valid_name(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

impl WorkerSpec {
    pub fn validate(&self) -> Result<(), String> {
        let name = &self.name;
        if !valid_name(name) {
            return Err(format!(
                "worker name {name:?}: use letters, digits, '_', '.' and '-' (up to 64, not starting with a symbol)"
            ));
        }
        if self.entry.is_empty() {
            return Err(format!("worker {name:?}: entry is empty"));
        }
        if !["node", "bun", "deno", "go", "exec"].contains(&self.runtime.as_str()) {
            return Err(format!(
                "worker {name:?}: runtime {:?} is not node, bun, deno, go or exec",
                self.runtime
            ));
        }
        let policy = &self.restart.policy;
        if !["", "never", "onFailure", "always"].contains(&policy.as_str()) {
            return Err(format!(
                "worker {name:?}: restart policy {policy:?} is not never, onFailure or always"
            ));
        }
        if self.restart.max < 0 || self.restart.backoff_ms < 0 {
            return Err(format!(
                "worker {name:?}: restart max and backoffMs cannot be negative"
            ));
        }
        Ok(())
    }
}

/// Variables that change how a runtime or the dynamic loader loads code, or
/// which certificates it trusts. Compared in upper case.
const DENIED: &[&str] = &[
    "PATH",
    "PATHEXT",
    "COMSPEC",
    "IFS",
    "BASH_ENV",
    "ENV",
    "GODEBUG",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PYTHONHOME",
    "PERL5LIB",
    "PERL5OPT",
    "RUBYOPT",
    "RUBYLIB",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "ELECTRON_RUN_AS_NODE",
];
const DENIED_PREFIXES: &[&str] = &["KRATE_", "LD_", "DYLD_", "NODE_", "BUN_", "DENO_"];

/// Checks the environment a start request adds to a worker. A page that may
/// start a worker must not be able to run code of its choice in it
/// (`NODE_OPTIONS=--import=data:...`) or point it at another SDK endpoint.
pub fn validate_env<'a>(
    env: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> Result<(), String> {
    for (name, value) in env {
        let identifier = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !identifier {
            return Err(format!(
                "environment variable name {name:?} is not a plain identifier"
            ));
        }
        if value.contains('\0') {
            return Err(format!(
                "environment variable {name}: the value contains a NUL byte"
            ));
        }
        let upper = name.to_ascii_uppercase();
        let family = DENIED_PREFIXES.iter().any(|p| upper.starts_with(p));
        if DENIED.contains(&upper.as_str()) || (family && upper != "NODE_ENV") {
            return Err(format!(
                "environment variable {name} cannot be set when a worker starts: it changes how the worker loads code or what the shell passes to it (put runtime flags in the worker's command)"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_and_shell_variables_are_refused() {
        let check = |k: &str, v: &str| validate_env([(&k.to_string(), &v.to_string())]);
        for (k, v) in [
            (
                "NODE_OPTIONS",
                "--import=data:text/javascript,process.exit(7)",
            ),
            ("node_options", "--require=/tmp/x.js"),
            ("LD_PRELOAD", "/tmp/x.so"),
            ("DYLD_INSERT_LIBRARIES", "/tmp/x.dylib"),
            ("KRATE_GOHOST_PARENT", "unix:/tmp/other.sock"),
            ("KRATE_APP_DIR", "/tmp"),
            ("BUN_OPTIONS", "--preload=/tmp/x.ts"),
            ("DENO_DIR", "/tmp/cache"),
            ("PATH", "/tmp"),
            ("A=B", "c"),
            ("", "c"),
            ("OK", "nul\0byte"),
        ] {
            let e = check(k, v).expect_err(k);
            assert!(e.contains("environment"), "{e}");
        }
        assert!(check("JOB_MODE", "fast").is_ok());
        assert!(check("NODE_ENV", "test").is_ok());
    }
}
