//! Debuggers for host code: Delve for the Go host, and the inspectors of Node
//! and Deno. The names of the variables are those that the shell reads.

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value, json};

use crate::go::program;

const ADDRESS_VAR: &str = "KRATE_GOHOST_DEBUG";
const PROGRAM_VAR: &str = "KRATE_GOHOST_DLV";
/// Names a Delve that is in no usual place.
const DELVE_VAR: &str = "KRATE_DLV";
/// Where Delve listens by default.
pub const DEFAULT: &str = "127.0.0.1:2345";

/// The debugger of Go and where it will listen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delve {
    pub program: PathBuf,
    pub address: SocketAddr,
    /// The default address is taken.
    pub moved: bool,
}

impl Delve {
    /// Finds Delve and an address for it. `wanted` is `--debug-addr`.
    pub fn find(wanted: &str) -> Result<Self, String> {
        let (address, moved) = address(wanted)?;
        Ok(Self {
            program: find_program()?,
            address,
            moved,
        })
    }

    /// What the shell has to know.
    pub fn env(&self) -> Vec<(String, String)> {
        let program = self.program.to_string_lossy().into_owned();
        vec![
            (ADDRESS_VAR.into(), self.address.to_string()),
            (PROGRAM_VAR.into(), program),
        ]
    }

    /// How VS Code attaches to it.
    pub fn vscode(&self) -> Value {
        json!({
            "name": "Krate: attach to the Go host",
            "type": "go",
            "request": "attach",
            "mode": "remote",
            "host": self.address.ip().to_string(),
            "port": self.address.port(),
            "apiVersion": 2,
        })
    }
}

fn find_program() -> Result<PathBuf, String> {
    if cfg!(all(windows, target_arch = "aarch64")) {
        return Err("Delve does not support Windows on ARM (windows/arm64); debug the Go host on x64 or another OS".into());
    }
    if let Some(given) = std::env::var_os(DELVE_VAR).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(&given);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!("${DELVE_VAR} is {given:?}, which is not a file"))
        };
    }
    if let Some(path) = program("dlv") {
        return Ok(path);
    }
    // Where `go install` puts it.
    let file = format!("dlv{}", std::env::consts::EXE_SUFFIX);
    let ask = |name: &str| {
        let out = Command::new(program("go")?).args(["env", name]).output();
        let text = String::from_utf8(out.ok()?.stdout).ok()?;
        Some(text.trim().to_owned()).filter(|t| !t.is_empty())
    };
    let bin = ask("GOBIN").map(PathBuf::from);
    let paths = ask("GOPATH").unwrap_or_default();
    let paths = std::env::split_paths(&paths).map(|p| p.join("bin"));
    let mut all = bin.into_iter().chain(paths).map(|d| d.join(&file));
    all.find(|p| p.is_file()).ok_or_else(|| {
        format!(
            "dlv (the Delve debugger) is not installed, so the Go host cannot be debugged\n  install it:  go install github.com/go-delve/delve/cmd/dlv@latest\n  then make sure the go bin directory is on your PATH, or set ${DELVE_VAR} to the binary"
        )
    })
}

/// A free loopback address for Delve, and whether it is another one than the
/// default. Whoever reaches a debugger can run code in the app.
fn address(wanted: &str) -> Result<(SocketAddr, bool), String> {
    let text = match wanted {
        "" => DEFAULT.to_owned(),
        w => match w.rsplit_once(':') {
            Some(("" | "localhost", port)) => format!("127.0.0.1:{port}"),
            _ => w.to_owned(),
        },
    };
    let address: SocketAddr = text
        .parse()
        .map_err(|_| format!("--debug-addr {wanted:?}: use host:port, for example {DEFAULT}"))?;
    if !address.ip().is_loopback() {
        return Err(format!(
            "--debug-addr {wanted:?}: the debugger can run code in your app, so it only listens on a loopback address (127.0.0.1, ::1 or localhost)"
        ));
    }
    let free = |a: SocketAddr| TcpListener::bind(a).and_then(|l| l.local_addr());
    match free(address) {
        Ok(address) => Ok((address, false)),
        Err(_) if !wanted.is_empty() => Err(format!("--debug-addr {wanted:?} is already in use")),
        Err(_) => free(SocketAddr::new(address.ip(), 0))
            .map(|a| (a, true))
            .map_err(|_| "no free port for the debugger".into()),
    }
}

/// How VS Code attaches to a host child with `--inspect`. It connects again
/// when an edit restarts the child.
pub fn vscode_child(runtime: &str, address: SocketAddr) -> Value {
    json!({
        "name": format!("Krate: attach to the {runtime} host"),
        "type": "node",
        "request": "attach",
        "address": address.ip().to_string(),
        "port": address.port(),
        "restart": true,
        "sourceMaps": true,
        "skipFiles": ["<node_internals>/**"],
        "localRoot": "${workspaceFolder}",
        "remoteRoot": "${workspaceFolder}",
        "continueOnAttach": false,
    })
}

/// Adds configurations to the text of a `launch.json`, in the place of those
/// with the same names. None when the text has comments, which would be lost.
fn merge(text: &str, configurations: &[Value]) -> Option<String> {
    let mut all: Map<String, Value> = if text.trim().is_empty() {
        Map::new()
    } else {
        serde_json::from_str(text).ok()?
    };
    all.entry("version").or_insert_with(|| "0.2.0".into());
    let list = all.entry("configurations").or_insert_with(|| json!([]));
    let list = list.as_array_mut()?;
    for new in configurations {
        match list.iter_mut().find(|c| c["name"] == new["name"]) {
            Some(old) => *old = new.clone(),
            None => list.push(new.clone()),
        }
    }
    Some(serde_json::to_string_pretty(&all).ok()? + "\n")
}

/// Writes the configurations into `.vscode/launch.json`. False when the file
/// has to stay as it is.
pub fn write_vscode(root: &Path, configurations: &[Value]) -> std::io::Result<bool> {
    let path = root.join(".vscode/launch.json");
    let old = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        old => old?,
    };
    let Some(new) = merge(&old, configurations) else {
        return Ok(false);
    };
    std::fs::create_dir_all(root.join(".vscode"))?;
    std::fs::write(path, new)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_the_debugger() {
        let (any, moved) = address("localhost:0").expect("free");
        assert!(any.ip().is_loopback() && any.port() != 0 && !moved);
        for (bad, why) in [
            ("0.0.0.0:2345", "loopback"),
            ("192.168.0.4:1", "loopback"),
            ("2345", "host:port"),
            ("127.0.0.1:x", "host:port"),
        ] {
            assert!(address(bad).is_err_and(|e| e.contains(why)), "{bad}");
        }
        let taken = TcpListener::bind("127.0.0.1:0").expect("a port");
        let taken = taken.local_addr().map(|a| (a, taken)).expect("an address");
        assert!(address(&taken.0.to_string()).is_err_and(|e| e.contains("in use")));
    }

    #[test]
    fn launch_configurations_are_merged() {
        let new = [json!({"name": "a", "port": 2}), json!({"name": "b"})];
        let old = r#"{"configurations": [{"name": "a", "port": 1}, {"name": "mine"}], "x": 1}"#;
        let text = merge(old, &new).expect("merged");
        let all: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(
            all["configurations"],
            json!([{"name": "a", "port": 2}, {"name": "mine"}, {"name": "b"}])
        );
        assert_eq!((&all["x"], &all["version"]), (&json!(1), &json!("0.2.0")));
        assert!(merge("", &new).is_some());
        assert_eq!(merge("{ // mine\n}", &new), None);
        assert_eq!(merge(r#"{"configurations": 1}"#, &new), None);
    }
}
