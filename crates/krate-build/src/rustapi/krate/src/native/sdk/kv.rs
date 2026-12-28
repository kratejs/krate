//! Values by their keys, kept in the database of the app. Pages read and write
//! the same ones.

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::call;
use crate::Result;

pub async fn get<T: DeserializeOwned>(key: &str) -> Result<Option<T>> {
    call("krate/kv.get", (key,)).await
}

pub async fn set(key: &str, value: impl Serialize) -> Result<()> {
    call("krate/kv.set", (key, value)).await
}

pub async fn delete(key: &str) -> Result<()> {
    call("krate/kv.delete", (key,)).await
}

/// The keys that start with a text, sorted.
pub async fn keys(prefix: &str) -> Result<Vec<String>> {
    call("krate/kv.keys", (prefix,)).await
}
