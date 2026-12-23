//! Dialogs of the system.

use std::path::PathBuf;

/// Receives the answer to something the user is asked, on the main thread. It
/// is dropped without a call when the app quits first.
pub type Answer<T> = Box<dyn FnOnce(T) + Send>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileMode {
    #[default]
    Open,
    Save,
    Folder,
}

/// Limits a file dialog to some files, by patterns such as `*.png`. Letter
/// case does not matter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileFilter {
    pub name: String,
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDialog {
    pub mode: FileMode,
    pub title: String,
    /// Where it starts.
    pub dir: String,
    /// The suggested name of a file to save.
    pub name: String,
    pub filters: Vec<FileFilter>,
    /// Several files or folders, not when saving.
    pub multiple: bool,
    pub show_hidden: bool,
    /// Asks before a file is replaced.
    pub confirm_overwrite: bool,
}

/// The files the user chose; none when the dialog was canceled.
pub type Chosen = Vec<PathBuf>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MessageKind {
    #[default]
    Info,
    Warning,
    Error,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageDialog {
    pub kind: MessageKind,
    pub title: String,
    pub message: String,
    pub detail: String,
    /// Left to right. None means one "OK".
    pub buttons: Vec<String>,
    /// The index of the button the Return key presses.
    pub default: usize,
}

/// The index of the button that was pressed, `None` for a closed dialog.
pub type Pressed = Option<usize>;
