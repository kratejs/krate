//! Tools of developers: where they attach, and the DevTools protocol from
//! within the app. Only in a dev run or an app built with `native.debug`.

use std::sync::Arc;
use std::time::Duration;

use krate_native_platform::Error;
use krate_native_platform::engine::Endpoint;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Payload, Value};
use serde::Serialize;
use tokio::sync::mpsc;

use super::desk::Desk;
use super::{Args, encode, func, stream};
use crate::registry::Registration;

const PATIENCE: Duration = Duration::from_secs(30);
/// Events that wait for a reader; more are lost.
const QUEUE: usize = 256;

#[derive(Serialize)]
struct Told {
    enabled: bool,
    #[serde(flatten)]
    endpoint: Endpoint,
    /// The protocol can be spoken within the app.
    cdp: bool,
}

fn no_protocol() -> Error {
    Error::Unsupported(
        match std::env::consts::OS {
            "linux" => {
                "the Chrome DevTools Protocol (WebKitGTK speaks the WebKit Inspector protocol)"
            }
            "macos" => "a DevTools protocol (WKWebView has none; use Safari's Develop menu)",
            _ => "the Chrome DevTools Protocol",
        }
        .into(),
    )
}

fn check(on: bool) -> HostResult<()> {
    if on {
        return Ok(());
    }
    Err(HostError::unsupported(
        "automation is off (it runs in dev, or in a build with native.debug)",
    ))
}

/// Stops the events of the protocol when their reader is gone.
struct Watch {
    desk: Arc<Desk>,
    id: u64,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let id = self.id;
        if let Ok(app) = self.desk.app() {
            app.post(move |d| {
                if let Some(tools) = d.devtools() {
                    tools.unwatch(id);
                }
            });
        }
    }
}

/// JSON of the engine, as one value.
fn json(text: &str) -> HostResult<Payload> {
    let text = if text.is_empty() { "{}" } else { text };
    // Through a value: a key of the protocol must not pass for one of ours.
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| HostError::internal(format!("the engine sent no JSON: {e}")))?;
    encode(&value)
}

/// The parameters of a method.
fn parameters(args: &mut Args) -> HostResult<String> {
    let value = args.value("params")?;
    let bad = |e: &dyn std::fmt::Display| {
        HostError::bad_args(format!("krate/automation.cdp: params: {e}"))
    };
    if value == Value::Null {
        return Ok("{}".into());
    }
    let payload = Payload::from_value(&value).map_err(|e| bad(&e))?;
    if payload.blobs().is_empty() {
        Ok(payload.json().to_owned())
    } else {
        Err(bad(&"binary data"))
    }
}

pub fn area(desk: &Arc<Desk>, on: bool) -> Vec<Registration> {
    let (endpoint, call, events) = (desk.clone(), desk.clone(), desk.clone());
    vec![
        func("krate/automation.endpoint", move |_, args| {
            let desk = endpoint.clone();
            async move {
                args.done()?;
                let has = |d: &dyn krate_native_platform::Desktop| {
                    Ok((d.endpoint(), d.devtools().is_some()))
                };
                let (endpoint, cdp) = match on && desk.app().is_ok() {
                    true => desk.on_main(has).await?,
                    false => (None, false),
                };
                encode(&Told {
                    enabled: on,
                    endpoint: endpoint.unwrap_or_default(),
                    cdp,
                })
            }
        }),
        func("krate/automation.cdp", move |_, mut args| {
            let desk = call.clone();
            async move {
                let method: String = args.required("method")?;
                let params = parameters(&mut args)?;
                let view: Option<String> = args.optional("view")?;
                args.done()?;
                check(on)?;
                desk.app()?;
                let view = desk.view_or_main(view.as_deref())?.view;
                let what = method.clone();
                let result = desk.ask_engine(&what, PATIENCE, move |d, answer| {
                    let tools = d.devtools().ok_or_else(no_protocol)?;
                    tools.call(view, &method, &params, answer)
                });
                json(&result.await?)
            }
        }),
        stream("krate/automation.cdpEvents", move |_, mut args, out| {
            let desk = events.clone();
            async move {
                let event: String = args.required("event")?;
                let view: Option<String> = args.optional("view")?;
                args.done()?;
                check(on)?;
                desk.app()?;
                let view = desk.view_or_main(view.as_deref())?.view;
                let (tell, mut told) = mpsc::channel(QUEUE);
                let watch = desk.on_main(move |d| {
                    let tools = d.devtools().ok_or_else(no_protocol)?;
                    // The reader is behind, or gone.
                    let tell = move |params| drop(tell.try_send(params));
                    tools.watch(view, &event, Box::new(tell))
                });
                let _watch = Watch {
                    id: watch.await?,
                    desk: desk.clone(),
                };
                while let Some(params) = told.recv().await {
                    out.send(json(&params)?).await?;
                }
                Ok(())
            }
        }),
    ]
}
