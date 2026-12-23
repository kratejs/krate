//! The clipboard.

use std::path::{Path, PathBuf};

use super::call;
use crate::{Bytes, Result};

pub async fn read_text() -> Result<String> {
    call("krate/clipboard.readText", ()).await
}

pub async fn read_html() -> Result<String> {
    call("krate/clipboard.readHtml", ()).await
}

/// A picture as PNG. Empty when there is none.
pub async fn read_image() -> Result<Bytes> {
    call("krate/clipboard.readImage", ()).await
}

pub async fn read_files() -> Result<Vec<PathBuf>> {
    call("krate/clipboard.readFiles", ()).await
}

/// The names of the formats that are there.
pub async fn formats() -> Result<Vec<String>> {
    call("krate/clipboard.formats", ()).await
}

pub async fn write_text(text: &str) -> Result<()> {
    call("krate/clipboard.writeText", (text,)).await
}

/// Writes a picture, which is a PNG.
pub async fn write_image(png: impl Into<Bytes>) -> Result<()> {
    call("krate/clipboard.writeImage", (png.into(),)).await
}

/// Writes files by their absolute paths.
pub async fn write_files<P: AsRef<Path>>(paths: &[P]) -> Result<()> {
    let paths: Vec<&Path> = paths.iter().map(AsRef::as_ref).collect();
    call("krate/clipboard.writeFiles", (paths,)).await
}

pub async fn clear() -> Result<()> {
    call("krate/clipboard.clear", ()).await
}
