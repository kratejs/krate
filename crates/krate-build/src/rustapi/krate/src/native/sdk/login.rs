//! Whether the app starts when the user logs in.

use serde::Serialize;

use super::call;
use crate::{Result, Value};

/// What the system says of it.
pub async fn get() -> Result<Value> {
    call("krate/login.get", ()).await
}

/// `args` are for the app when the system starts it.
pub async fn set(enabled: bool, args: &[&str]) -> Result<()> {
    #[derive(Serialize)]
    struct Options<'a> {
        args: &'a [&'a str],
    }
    call("krate/login.set", (enabled, Options { args })).await
}
