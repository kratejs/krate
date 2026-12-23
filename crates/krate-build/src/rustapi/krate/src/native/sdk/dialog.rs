//! File and message dialogs. Each waits until the user has answered.

use std::path::PathBuf;

use serde::Serialize;

use super::call;
use crate::Result;

/// Shows files with these patterns, such as `*.png`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Open {
    pub title: String,
    /// The folder to start in.
    pub dir: String,
    pub filters: Vec<Filter>,
    pub multiple: bool,
    pub show_hidden: bool,
    /// The window it belongs to. Empty is the main one.
    pub window: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Save {
    pub title: String,
    pub dir: String,
    /// The name it suggests.
    pub name: String,
    pub filters: Vec<Filter>,
    /// Asks before a file is replaced.
    pub overwrite: bool,
    pub window: String,
}

/// Asks for files. None were chosen when the list is empty.
pub async fn open_file(options: Open) -> Result<Vec<PathBuf>> {
    call("krate/dialog.openFile", (options,)).await
}

/// Asks for folders.
pub async fn open_folder(options: Open) -> Result<Vec<PathBuf>> {
    call("krate/dialog.openFolder", (options,)).await
}

/// Asks where to save a file.
pub async fn save_file(options: Save) -> Result<Option<PathBuf>> {
    call("krate/dialog.saveFile", (options,)).await
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Info,
    Warning,
    Error,
    Question,
}

impl Serialize for Kind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_u8(*self as u8)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Message {
    pub kind: Kind,
    pub title: String,
    pub message: String,
    pub detail: String,
    /// From left to right. Without any there is an "OK".
    pub buttons: Vec<String>,
    /// The number of the button that Enter presses.
    pub default: i64,
    pub window: String,
}

/// Shows a message. Gives the number of the button, or nothing when it was
/// closed without one.
pub async fn message(message: Message) -> Result<Option<usize>> {
    let pressed: i64 = call("krate/dialog.message", (message,)).await?;
    Ok(usize::try_from(pressed).ok())
}

/// Asks a question with the answers Yes and No.
pub async fn confirm(title: &str, message: &str) -> Result<bool> {
    let pressed = self::message(Message {
        kind: Kind::Question,
        title: title.into(),
        message: message.into(),
        buttons: vec!["No".into(), "Yes".into()],
        default: 1,
        ..Message::default()
    });
    Ok(pressed.await? == Some(1))
}
