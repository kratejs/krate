//! The mark on the icon of the app.

use serde::Deserialize;

use super::call;
use crate::{Error, Result};

/// Sets the text of the badge. An empty one takes it away.
pub async fn set(text: &str) -> Result<()> {
    call("krate/badge.set", (text,)).await
}

pub async fn get() -> Result<String> {
    call("krate/badge.get", ()).await
}

/// The progress on the icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    None,
    /// From 0 to 1.
    Normal(f64),
    Indeterminate,
    Paused(f64),
    Error(f64),
}

pub async fn set_progress(progress: Progress) -> Result<()> {
    let (state, value) = match progress {
        Progress::None => ("none", None),
        Progress::Normal(v) => ("normal", Some(v)),
        Progress::Indeterminate => ("indeterminate", None),
        Progress::Paused(v) => ("paused", Some(v)),
        Progress::Error(v) => ("error", Some(v)),
    };
    call("krate/badge.setProgress", (state, value)).await
}

pub async fn progress() -> Result<Progress> {
    #[derive(Deserialize)]
    struct Told {
        state: String,
        value: f64,
    }
    let Told { state, value } = call("krate/badge.progress", ()).await?;
    Ok(match state.as_str() {
        "none" => Progress::None,
        "normal" => Progress::Normal(value),
        "indeterminate" => Progress::Indeterminate,
        "paused" => Progress::Paused(value),
        "error" => Progress::Error(value),
        other => {
            return Err(Error::new(
                "bad_result",
                format!("no progress is {other:?}"),
            ));
        }
    })
}

/// Asks for the attention of the user.
pub async fn set_urgent(on: bool) -> Result<()> {
    call("krate/badge.setUrgent", (on,)).await
}
