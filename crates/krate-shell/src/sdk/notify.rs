//! Notifications of the desktop.

use std::sync::Arc;

use krate_native_platform::notify::{Notification, Notifier, NotifyEvent, OnNotify, Sender};
use krate_native_proto::HostError;
use krate_native_proto::wire::Payload;

use super::desk::platform_error;
use super::dirs::AppInfo;
use super::func;
use super::topic::Topic;
use crate::registry::Registration;

pub struct NotifyArea {
    pub notifier: Notifier,
    events: Arc<Topic>,
    #[cfg(windows)]
    clicks: clicks::Clicks,
}

/// A click can start an app on Windows and macOS, and then comes before any
/// page listens.
fn publish(events: &Topic, event: &NotifyEvent) {
    if event.closed || cfg!(target_os = "linux") {
        events.publish(event);
    } else {
        events.publish_kept(event);
    }
}

/// What the desktop calls the app.
pub fn sender(app: &AppInfo) -> Sender {
    let name = if app.name.is_empty() {
        &app.id
    } else {
        &app.name
    };
    Sender {
        id: app.id.clone(),
        name: name.clone(),
    }
}

impl NotifyArea {
    pub fn new(app: &AppInfo) -> Arc<Self> {
        let events = Topic::new();
        let to = events.clone();
        let on_event: OnNotify = Arc::new(move |event| publish(&to, &event));
        Arc::new(Self {
            notifier: Notifier::new(sender(app), on_event),
            events,
            #[cfg(windows)]
            clicks: clicks::Clicks::new(&app.id),
        })
    }
}

pub fn area(area: &Arc<NotifyArea>) -> Vec<Registration> {
    let (send, close) = (area.clone(), area.clone());
    vec![
        area.events.stream("krate/notify.events"),
        func("krate/notify.send", move |_, mut args| {
            let area = send.clone();
            async move {
                let mut n: Notification = args.required("notification")?;
                args.done()?;
                n.validate()
                    .map_err(|e| HostError::bad_args(format!("krate/notify.send: {e}")))?;
                let sent = area.notifier.send(n).await;
                sent.map(|()| Payload::null()).map_err(platform_error)
            }
        }),
        func("krate/notify.close", move |_, mut args| {
            let area = close.clone();
            async move {
                let id: String = args.required("id")?;
                args.done()?;
                let closed = area.notifier.close(&id).await;
                closed.map(|()| Payload::null()).map_err(platform_error)
            }
        }),
    ]
}

/// Windows starts the program again for a click on a notification.
#[cfg(windows)]
mod clicks {
    use std::sync::{Arc, OnceLock};

    use krate_native_platform::notify::NotifyEvent;
    use krate_native_proto::toast::{Click, scheme};

    use super::{NotifyArea, publish};
    use crate::sdk::app::{AppArea, launch_args};
    use crate::sdk::instance::{self, Instance, Launch, OnLaunch};
    use crate::shell::log;

    pub struct Clicks {
        /// Where the copies of the app take clicks.
        address: String,
        scheme: String,
        listening: OnceLock<Instance>,
    }

    impl Clicks {
        pub fn new(app_id: &str) -> Self {
            Self {
                address: format!("{app_id}.notify"),
                scheme: scheme(app_id),
                listening: OnceLock::new(),
            }
        }
    }

    fn event(click: Click) -> NotifyEvent {
        NotifyEvent {
            id: click.id,
            action: click.action,
            closed: false,
        }
    }

    impl NotifyArea {
        /// Hands the click this process was started for to a copy of the app
        /// that runs, and returns true. Without one the page gets it later.
        /// This process then takes the next ones.
        pub(crate) async fn clicked(&self, app: &Arc<AppArea>) -> bool {
            let mine = &self.clicks;
            let args = launch_args();
            if let Some(click) = Click::in_args(&mine.scheme, &args) {
                krate_native_platform::allow_foreground();
                let launch = Launch {
                    args,
                    dir: String::new(),
                };
                match instance::pass_on(None, &mine.address, &launch).await {
                    Ok(true) => return true,
                    Ok(false) => {}
                    Err(e) => log(format_args!("passing on the click: {e}")),
                }
                publish(&self.events, &event(click));
            }
            let (scheme, events, app) = (mine.scheme.clone(), self.events.clone(), app.clone());
            let on_launch: OnLaunch = Arc::new(move |launch: Launch| {
                if let Some(click) = Click::in_args(&scheme, &launch.args) {
                    app.raise();
                    publish(&events, &event(click));
                }
            });
            match instance::share(None, &mine.address, on_launch) {
                Ok(listening) => drop(mine.listening.set(listening)),
                Err(e) => log(format_args!(
                    "clicks on notifications will start another copy: {e}"
                )),
            }
            false
        }
    }
}
