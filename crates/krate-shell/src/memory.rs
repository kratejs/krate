//! What the processes of the app cost: the `memory` command and page of a dev
//! run.

use std::io;
use std::sync::Arc;

use krate_native_platform::memstat::{SOURCE, Usage, WebProcess, sample};
use krate_native_platform::{AppHandle, Response};
use serde::Serialize;

use crate::shell::Shell;

pub const PATH: &str = "/__krate/dev/memory";

/// The fields and names are those of Go's `memstat.Report`.
#[derive(Debug, Serialize)]
pub struct Report {
    os: &'static str,
    source: &'static str,
    procs: Vec<Process>,
    total: Process,
    /// What could not be told.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
struct Process {
    pid: u32,
    name: String,
    role: String,
    #[serde(flatten)]
    usage: Usage,
}

fn role(process: WebProcess) -> &'static str {
    match process {
        WebProcess::Web => "webview:web",
        WebProcess::Network => "webview:network",
        WebProcess::Gpu => "webview:gpu",
        WebProcess::Other => "webview:other",
    }
}

/// Reads the memory of processes with these roles, each once. Those that
/// ended meanwhile are left out.
fn collect(targets: Vec<(u32, String)>, notes: Vec<String>) -> Report {
    let mut report = Report {
        os: krate_native_platform::system_info().os,
        source: SOURCE,
        procs: Vec::new(),
        total: Process {
            role: "total".into(),
            ..Process::default()
        },
        notes,
    };
    for (pid, role) in targets {
        if report.procs.iter().any(|p| p.pid == pid) {
            continue;
        }
        match sample(pid) {
            Ok((name, usage)) => {
                report.total.usage += usage;
                report.procs.push(Process {
                    pid,
                    name,
                    role,
                    usage,
                });
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => report.notes.push(format!("process {pid}: {e}")),
        }
    }
    report
}

impl Shell {
    pub async fn memory(&self, app: Option<&AppHandle>) -> Result<Report, String> {
        let mut targets = vec![(std::process::id(), "shell".to_owned())];
        targets.extend(self.hosts.processes().await);
        let mut notes = Vec::new();
        if let Some(app) = app {
            let asked = app.call(|d| d.web_processes()).await;
            let (processes, more) = asked.map_err(|e| e.to_string())?;
            let named = |(pid, kind)| (pid, role(kind).to_owned());
            targets.extend(processes.into_iter().map(named));
            notes = more;
        }
        let collected = tokio::task::spawn_blocking(move || collect(targets, notes));
        collected.await.map_err(|e| e.to_string())
    }

    pub async fn serve_memory(self: &Arc<Self>) -> Response {
        let report = self.memory(self.desk.app().ok()).await;
        let json = report.and_then(|r| serde_json::to_vec(&r).map_err(|e| e.to_string()));
        match json {
            Ok(json) => Response::full(http::StatusCode::OK, "application/json", json),
            Err(e) => Response::text(http::StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_adds_up() {
        let own = std::process::id();
        let targets = vec![
            (own, "shell".into()),
            (own, "again".into()),
            (u32::MAX / 2, "gone".into()),
        ];
        let r = collect(targets, vec!["a note".into()]);
        assert_eq!(r.procs.len(), 1);
        assert_eq!(r.total.usage, r.procs[0].usage);
        let json = serde_json::to_string(&r).expect("json");
        for part in [
            r#""role":"shell","rss":"#,
            r#""privateDirty":"#,
            r#""notes":["a note"]"#,
        ] {
            assert!(json.contains(part), "{part} in {json}");
        }
    }
}
