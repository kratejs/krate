//! Files that pages download.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Options {
    /// An absolute path. Empty asks for every file.
    pub dir: String,
    /// Asks although there is a directory.
    pub ask: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Started,
    Progress,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Download {
    pub id: u64,
    pub view: String,
    pub url: String,
    pub path: String,
    pub state: State,
    pub received: u64,
    /// -1 when it is not known.
    pub total: i64,
    pub error: String,
}

/// Says where downloads go.
pub async fn configure(options: Options) -> Result<()> {
    call("krate/downloads.configure", (options,)).await
}

pub async fn list() -> Result<Vec<Download>> {
    call("krate/downloads.list", ()).await
}

pub async fn cancel(id: u64) -> Result<()> {
    call("krate/downloads.cancel", (id,)).await
}

pub fn events() -> Subscription<Download> {
    subscribe("krate/downloads.events", ())
}
