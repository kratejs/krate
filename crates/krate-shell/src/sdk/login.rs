//! Starting the app when the user logs in.

use std::sync::Arc;

use krate_native_platform::login::Login;
use krate_native_proto::wire::Payload;
use serde::Deserialize;

use super::desk::platform_error;
use super::dirs::AppInfo;
use super::{blocking, encode};
use crate::registry::Registration;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
    /// For the app when the system starts it.
    args: Option<Vec<String>>,
}

pub fn area(app: &AppInfo) -> Vec<Registration> {
    let get = Arc::new(Login {
        app_id: app.id.clone(),
        name: app.name.clone(),
    });
    let set = get.clone();
    vec![
        blocking("krate/login.get", move |args| {
            args.done()?;
            encode(&get.get().map_err(platform_error)?)
        }),
        blocking("krate/login.set", move |mut args| {
            let enabled: bool = args.required("enabled")?;
            let options: Option<Options> = args.optional("options")?;
            args.done()?;
            let list = options.unwrap_or_default().args.unwrap_or_default();
            set.set(enabled, &list).map_err(platform_error)?;
            Ok(Payload::null())
        }),
    ]
}
