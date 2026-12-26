//! The API routes that `krate build` compiled with scriptc
//! (`ssr.apiRuntime: "scriptc"`): one program, run by the supervisor in
//! [`crate::apihost`]. The server matches the route, and the program gets it
//! with the URL and a secret in headers, and answers nobody else.
//!
//! The routes scriptc does not take run on Node, and so do all of them when the
//! program is not there.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::apihost::{Addr, Endpoint, Launch, Process, Ready};
use crate::site::HostOutput;

pub(crate) const SECRET_HEADER: &str = "x-krate-host-secret";
pub(crate) const ROUTE_HEADER: &str = "x-krate-host-route";
pub(crate) const URL_HEADER: &str = "x-krate-host-url";

#[derive(serde::Deserialize)]
struct Entry {
    pattern: String,
    runtime: String,
}

/// `.krate/scriptc-api/routes.json`.
#[derive(serde::Deserialize)]
struct Manifest {
    #[serde(default)]
    program: Option<String>,
    routes: Vec<Entry>,
}

/// What the last build compiled.
#[derive(Clone, Default)]
pub(crate) struct Plan {
    program: PathBuf,
    routes: HashSet<String>,
}

impl Plan {
    /// Reads what the build left. Without a program there are no routes; an
    /// error says what is wrong.
    pub fn read(root: &Path) -> Result<Plan, String> {
        let dir = root.join(".krate").join("scriptc-api");
        let file = dir.join("routes.json");
        let text = std::fs::read(&file).map_err(|e| format!("reading {}: {e}", file.display()))?;
        let m: Manifest = serde_json::from_slice(&text)
            .map_err(|e| format!("reading {}: {e}", file.display()))?;
        let Some(name) = m.program else {
            return Ok(Plan::default());
        };
        let program = dir.join(name);
        if !program.is_file() {
            return Err(format!("{} is missing", program.display()));
        }
        let compiled = m.routes.into_iter().filter(|r| r.runtime == "scriptc");
        Ok(Plan {
            program,
            routes: compiled.map(|r| r.pattern).collect(),
        })
    }

    pub fn has(&self, route: &str) -> bool {
        self.routes.contains(route)
    }
}

fn listen(addr: &Addr) -> Vec<(&'static str, String)> {
    let port = match addr {
        Addr::Tcp(p) => *p,
        #[cfg(unix)]
        Addr::Unix(_) => 0,
    };
    vec![("KRATE_SCRIPTC_PORT", port.to_string())]
}

/// The host of the compiled routes; cheap to clone. Without any it never
/// started.
#[derive(Clone)]
pub struct ScriptcHost {
    process: Process<Plan>,
    secret: Arc<str>,
}

impl ScriptcHost {
    pub(crate) async fn start(
        root: &Path,
        plan: Plan,
        mut env: Vec<(String, String)>,
        output: HostOutput,
    ) -> ScriptcHost {
        let secret = crate::sidecar::random_secret();
        env.push(("KRATE_SCRIPTC_SECRET".into(), secret.clone()));
        env.push(("KRATE_PARENT_PID".into(), std::process::id().to_string()));
        let host = ScriptcHost {
            process: Process::new("scriptc API", "scriptcapi", root, output),
            secret: secret.into(),
        };
        if plan.routes.is_empty() {
            return host;
        }
        let prepare = Arc::new(move || {
            Ok(Launch {
                program: plan.program.clone(),
                env: listen,
                vars: env.clone(),
                ready: Ready::Port,
                timeout: crate::sidecar::START_LIMIT,
                routes: plan.clone(),
            })
        });
        match host.process.start(prepare).await {
            Ok(e) => host.process.line(
                &format!(
                    "  * scriptc API -> {} ({} routes)",
                    e.address(),
                    e.routes.routes.len()
                ),
                false,
            ),
            Err(e) => host
                .process
                .line(&format!("  ! scriptc API host not started: {e}"), true),
        }
        host
    }

    /// Whether the program answers this route (`/api/users/[id]`).
    pub fn has(&self, route: &str) -> bool {
        self.process.with_routes(|p| p.has(route)).unwrap_or(false)
    }

    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }

    pub(crate) async fn live(&self) -> Result<Arc<Endpoint<Plan>>, String> {
        self.process.wait().await
    }

    pub(crate) async fn gone(&self, host: &Arc<Endpoint<Plan>>) -> bool {
        self.process.gone(host).await
    }

    /// Stops the program and waits for it to exit.
    pub async fn stop(&self) {
        self.process.stop().await;
    }
}
