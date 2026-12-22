//! What the machine offers, for `krate-shell --doctor`.

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Webview {
    pub name: String,
    /// The library or runtime was found.
    pub present: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub min_version: String,
    /// Present and not too old.
    pub ok: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub libraries: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// How to fix the error.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Display {
    pub available: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub os: &'static str,
    pub arch: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub os_version: String,
    pub webview: Webview,
    pub display: Display,
}

/// Go's names for the operating system and architecture, which the doctor
/// report uses.
pub(crate) fn info() -> Info {
    Info {
        os: match std::env::consts::OS {
            "macos" => "darwin",
            other => other,
        },
        arch: match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        },
        ..Info::default()
    }
}
