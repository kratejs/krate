//! `report.json`: what a release has in it, and why. `krate native package` reads
//! where the programs are from it.

use std::collections::BTreeSet;
use std::path::Path;

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native_proto::ids::sdk_ids;
use serde::{Deserialize, Serialize};

use super::Made;
use crate::app::shell::Parts;
use crate::app::{App, io_error};
use crate::capability::Site;

pub const FILE: &str = "report.json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub app_id: String,
    pub product_name: String,
    pub version: String,
    /// `executable`, or `app-dir` for a shell with the app beside it.
    pub layout: String,
    pub permissions: Vec<Permission>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowlist: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_permissions: Option<Vec<String>>,
    pub areas: Areas,
    /// The areas of the SDK that Go host code imports. They need no permission.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub go_imports: Vec<String>,
    pub host_js: bool,
    pub go_host: bool,
    /// The same of Rust host code.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rust_imports: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rust_host: bool,
    /// The profile that the Go host was compiled with.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pgo: String,
    pub targets: Vec<TargetReport>,
    /// What `krate native profile --memory` measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<serde_json::Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Permission {
    pub name: String,
    pub sites: Vec<Place>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Place {
    pub file: String,
    pub line: i64,
    pub col: i64,
    /// `ui`, or `host` for a module of host code.
    pub kind: String,
    pub symbol: String,
}

/// The areas of the SDK in the shell of the release, and those left out.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Areas {
    pub linked: Vec<String>,
    pub shaken: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TargetReport {
    pub target: String,
    /// Relative to the directory of the report.
    pub binary: String,
    pub size: u64,
    /// What has to stay beside the program.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub host: Vec<String>,
}

impl TargetReport {
    pub(super) fn of(out: &Path, made: &Made, host: Vec<String>) -> Self {
        let inside = made.program.strip_prefix(out).unwrap_or(&made.program);
        Self {
            target: format!("{}/{}", made.target.os, made.target.arch),
            binary: inside.to_string_lossy().replace('\\', "/"),
            size: made.size,
            host,
        }
    }
}

impl From<&Site> for Place {
    fn from(s: &Site) -> Self {
        Self {
            file: s.file.clone(),
            line: s.line,
            col: s.column,
            kind: if s.host { "host" } else { "ui" }.into(),
            symbol: s.symbol.clone(),
        }
    }
}

impl Report {
    /// `parts` are those of the shells of a release.
    pub(super) fn of(
        root: &Path,
        app: &App,
        native: &NativeConfig,
        parts: Option<Parts>,
        profile: Option<&Path>,
        targets: Vec<TargetReport>,
    ) -> Self {
        let m = &app.manifest;
        let needs = app.needs.as_ref();
        let permissions = m.permissions.iter().map(|p| {
            let sites = needs.map(|n| n.sites(p)).unwrap_or_default();
            Permission {
                name: p.clone(),
                sites: sites.into_iter().map(Place::from).collect(),
            }
        });
        let all: BTreeSet<&str> = sdk_ids().iter().map(|i| &*i.area).collect();
        let without = parts.is_some_and(|p| !p.sqlite);
        let (shaken, linked) = all
            .into_iter()
            .map(str::to_owned)
            .partition(|a| without && ["db", "kv"].contains(&&**a));
        let go = app.code.go.as_ref();
        Self {
            app_id: m.app_id.clone(),
            product_name: m.product_name.clone(),
            version: m.version.clone(),
            layout: if parts.is_some() {
                "executable"
            } else {
                "app-dir"
            }
            .into(),
            permissions: permissions.collect(),
            allowlist: native.permissions.clone(),
            window_permissions: m.window.permissions.clone(),
            areas: Areas { linked, shaken },
            go_imports: go.map(|(_, h)| h.areas.clone()).unwrap_or_default(),
            host_js: m.host_js.is_some(),
            memory: None,
            go_host: m.go_host.is_some(),
            rust_imports: app.code.rust.iter().flat_map(|h| h.areas.clone()).collect(),
            rust_host: m.rust_host.is_some(),
            pgo: profile
                .map(|p| {
                    p.strip_prefix(root)
                        .unwrap_or(p)
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .unwrap_or_default(),
            targets,
        }
    }

    /// The report for a shell with the app beside it.
    pub fn of_directory(
        root: &Path,
        out: &Path,
        app: &App,
        native: &NativeConfig,
        made: &[Made],
    ) -> Self {
        let targets = made.iter().map(|m| TargetReport::of(out, m, Vec::new()));
        Self::of(root, app, native, None, None, targets.collect())
    }

    pub fn write(&self, out: &Path) -> Result<(), Vec<Diagnostic>> {
        let write = || {
            std::fs::create_dir_all(out)?;
            let json = serde_json::to_string_pretty(self)? + "\n";
            std::fs::write(out.join(FILE), json)
        };
        write().map_err(|e| io_error("writing the report", &e))
    }

    pub fn read(out: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(out.join(FILE)).ok()?).ok()
    }
}
