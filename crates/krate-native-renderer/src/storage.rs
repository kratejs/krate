//! Where `localStorage` is kept.

use std::path::PathBuf;

fn from_env(name: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(name)?);
    dir.is_absolute().then_some(dir)
}

fn data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        from_env("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        Some(from_env("HOME")?.join("Library/Application Support"))
    } else {
        from_env("XDG_DATA_HOME").or_else(|| Some(from_env("HOME")?.join(".local/share")))
    }
}

/// Beside what the webview would keep of the same app. Without such a place it
/// lasts as long as the app runs.
pub fn of_app(id: &str) -> Option<PathBuf> {
    if id.is_empty() {
        return None;
    }
    let dir = data_dir()?.join(id).join("native-renderer");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}
