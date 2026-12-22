//! The displays, and where windows are on them.

use std::sync::Arc;

use krate_native_platform::screen::{Display, display_of};
use krate_native_platform::{Desktop, WindowCommand};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Serialize;

use super::desk::{Desk, platform_error};
use super::{encode, func};
use crate::registry::Registration;
use crate::shell::log;

#[derive(Serialize)]
struct Changed {
    displays: Vec<Display>,
}

/// The one with this id, or the primary one for the empty id.
fn find<'a>(displays: &'a [Display], id: &str) -> Option<&'a Display> {
    let mut all = displays.iter();
    if id.is_empty() {
        all.find(|d| d.primary)
    } else {
        all.find(|d| d.id == id)
    }
}

impl Desk {
    /// Tells pages of displays that came, went or changed.
    pub fn displays_changed(&self, desktop: &dyn Desktop) {
        match desktop.displays() {
            Ok(displays) => self.screen_events.publish(&Changed { displays }),
            // None is there while the last one is replaced.
            Err(e) => log(format_args!("the displays: {e}")),
        }
    }

    async fn displays(&self) -> HostResult<Vec<Display>> {
        self.on_main(|d| d.displays()).await
    }

    async fn display_of(&self, window: &str) -> HostResult<Display> {
        let on = self.window(window)?.on;
        self.on_main(move |d| {
            let (all, frame) = (d.displays()?, d.window_frame(on)?);
            Ok(display_of(&all, frame).cloned().unwrap_or_default())
        })
        .await
    }

    /// Puts a window in the middle of a display; the empty id is the one it
    /// is on.
    async fn center(&self, window: &str, display: String) -> HostResult<()> {
        let on = self.window(window)?.on;
        let moved = self.on_main(move |d| {
            let (all, frame) = (d.displays()?, d.window_frame(on)?);
            let to = if display.is_empty() {
                display_of(&all, frame)
            } else {
                find(&all, &display)
            };
            let Some(to) = to else {
                let e = HostError::not_found(format!("no display {display:?}"));
                return Ok(Err(e));
            };
            let (x, y) = to.center(frame.width, frame.height);
            let done = d.control(on, WindowCommand::SetPosition(x, y));
            Ok(done.map_err(platform_error))
        });
        moved.await?
    }
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    let [list, primary, of_window, center] = [(); 4].map(|()| desk.clone());
    vec![
        desk.screen_events.stream("krate/screen.events"),
        func("krate/screen.list", move |_, args| {
            let desk = list.clone();
            async move {
                args.done()?;
                encode(&desk.displays().await?)
            }
        }),
        func("krate/screen.primary", move |_, args| {
            let desk = primary.clone();
            async move {
                args.done()?;
                encode(&find(&desk.displays().await?, ""))
            }
        }),
        func("krate/screen.ofWindow", move |_, mut args| {
            let desk = of_window.clone();
            async move {
                let window: Option<String> = args.optional("window")?;
                args.done()?;
                encode(&desk.display_of(&window.unwrap_or_default()).await?)
            }
        }),
        func("krate/screen.centerWindow", move |_, mut args| {
            let desk = center.clone();
            async move {
                let window: String = args.required("window")?;
                let display: Option<String> = args.optional("display")?;
                args.done()?;
                desk.center(&window, display.unwrap_or_default()).await?;
                Ok(Payload::null())
            }
        }),
    ]
}
