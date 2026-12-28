//! The clipboard.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::call;
use crate::{Bytes, Result};

pub async fn read_text() -> Result<String> {
    call("krate/clipboard.readText", ()).await
}

pub async fn read_html() -> Result<String> {
    call("krate/clipboard.readHtml", ()).await
}

/// A picture as PNG.
pub async fn read_image() -> Result<Option<Bytes>> {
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

pub async fn read_rtf() -> Result<String> {
    call("krate/clipboard.readRtf", ()).await
}

/// The data of a format by its name in [`formats`].
pub async fn read_format(format: &str) -> Result<Option<Bytes>> {
    call("krate/clipboard.readFormat", (format,)).await
}

pub async fn write_format(format: &str, data: impl Into<Bytes>) -> Result<()> {
    call("krate/clipboard.writeFormat", (format, data.into())).await
}

/// The same content in several forms. A program that pastes takes the one it can.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Data {
    pub text: String,
    pub html: String,
    pub rtf: String,
    /// A PNG.
    pub image: Option<Bytes>,
    pub files: Vec<PathBuf>,
}

/// Writes all forms at once, and gives the names of those that were written.
pub async fn write(data: Data) -> Result<Vec<String>> {
    call("krate/clipboard.write", (data,)).await
}

pub async fn clear() -> Result<()> {
    call("krate/clipboard.clear", ()).await
}
