//! Browser extensions, where the engine has them.

use serde::Deserialize;

use super::call;
use crate::Result;

#[derive(Debug, Clone, Deserialize)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// The names of those that the config lists.
pub async fn declared() -> Result<Vec<String>> {
    call("krate/extension.declared", ()).await
}

pub async fn list() -> Result<Vec<Extension>> {
    call("krate/extension.list", ()).await
}

pub async fn load(name: &str) -> Result<Extension> {
    call("krate/extension.load", (name,)).await
}

pub async fn remove(id: &str) -> Result<()> {
    call("krate/extension.remove", (id,)).await
}
