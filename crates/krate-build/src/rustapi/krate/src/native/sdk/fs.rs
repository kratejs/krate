//! Files as pages use them: only below the directories of the app, and those that
//! the user chose in a dialog. Host code can use `std::fs`, which has no such
//! limits and is faster.

use std::path::Path;

use serde::Deserialize;

use super::call;
use crate::{Bytes, Date, Result};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mod_time: Date,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub mod_time: Date,
    pub mode: u32,
}

pub async fn read_file(path: impl AsRef<Path>) -> Result<Bytes> {
    call("krate/fs.readFile", (path.as_ref(),)).await
}

pub async fn read_text(path: impl AsRef<Path>) -> Result<String> {
    call("krate/fs.readText", (path.as_ref(),)).await
}

pub async fn read_dir(path: impl AsRef<Path>) -> Result<Vec<Entry>> {
    call("krate/fs.readDir", (path.as_ref(),)).await
}

pub async fn stat(path: impl AsRef<Path>) -> Result<Info> {
    call("krate/fs.stat", (path.as_ref(),)).await
}

pub async fn exists(path: impl AsRef<Path>) -> Result<bool> {
    call("krate/fs.exists", (path.as_ref(),)).await
}

pub async fn write_file(path: impl AsRef<Path>, data: impl Into<Bytes>) -> Result<()> {
    call("krate/fs.writeFile", (path.as_ref(), data.into())).await
}

pub async fn write_text(path: impl AsRef<Path>, text: &str) -> Result<()> {
    call("krate/fs.writeText", (path.as_ref(), text)).await
}

pub async fn mkdir(path: impl AsRef<Path>) -> Result<()> {
    call("krate/fs.mkdir", (path.as_ref(),)).await
}

pub async fn remove(path: impl AsRef<Path>, recursive: bool) -> Result<()> {
    call("krate/fs.remove", (path.as_ref(), recursive)).await
}

pub async fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<()> {
    call("krate/fs.rename", (from.as_ref(), to.as_ref())).await
}
