//! The system: the directories of the app, secrets and links.

use std::path::PathBuf;

use serde::Deserialize;

use super::call;
use crate::Result;

/// Where the app keeps its data. It is there after the call.
pub async fn app_data_dir() -> Result<PathBuf> {
    call("krate/os.appDataDir", ()).await
}

pub async fn cache_dir() -> Result<PathBuf> {
    call("krate/os.cacheDir", ()).await
}

pub async fn config_dir() -> Result<PathBuf> {
    call("krate/os.configDir", ()).await
}

pub async fn log_dir() -> Result<PathBuf> {
    call("krate/os.logDir", ()).await
}

pub async fn temp_dir() -> Result<PathBuf> {
    call("krate/os.tempDir", ()).await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub os: String,
    pub arch: String,
    pub os_version: String,
    pub hostname: String,
    pub locale: String,
    pub app_id: String,
    pub app_version: String,
}

pub async fn info() -> Result<Info> {
    call("krate/os.info", ()).await
}

/// Opens a link with the program of the user for it.
pub async fn open_external(url: &str) -> Result<()> {
    call("krate/os.openExternal", (url,)).await
}

/// Keeps a secret in the keychain of the system.
pub async fn secret_set(key: &str, value: &str) -> Result<()> {
    call("krate/os.secretSet", (key, value)).await
}

pub async fn secret_get(key: &str) -> Result<Option<String>> {
    call("krate/os.secretGet", (key,)).await
}

pub async fn secret_delete(key: &str) -> Result<()> {
    call("krate/os.secretDelete", (key,)).await
}
