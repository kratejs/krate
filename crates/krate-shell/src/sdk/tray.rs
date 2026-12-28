//! The tray icon of the app.

use std::sync::Arc;

use krate_native_platform::menu::MenuItem;
use krate_native_platform::tray::{Tray, TrayEvent, TrayEventKind, TrayIcon};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Payload, Value, from_value};
use serde::Deserialize;

use super::desk::{Desk, platform_error};
use super::dirs::AppInfo;
use super::menu::{self, Clicked};
use super::notify::sender;
use super::{Args, func};
use crate::registry::Registration;

pub struct TrayArea {
    desk: Arc<Desk>,
    icon: Tray,
}

/// Everything but the image, which is binary.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
    title: String,
    tooltip: String,
    menu: Vec<MenuItem>,
}

fn icon(args: &mut Args) -> HostResult<TrayIcon> {
    let bad = |why: String| HostError::bad_args(format!("krate/tray.set: {why}"));
    let Value::Object(mut fields) = args.value("options")? else {
        return Err(bad("the options must be an object".into()));
    };
    let image = fields.iter().position(|(k, _)| k == "icon");
    let png = match image.map(|at| fields.swap_remove(at).1) {
        Some(Value::Bytes(png)) => png,
        None | Some(Value::Null) => Default::default(),
        Some(other) => {
            let kind = other.kind();
            return Err(bad(format!("the icon must be bytes, not {kind}")));
        }
    };
    let o: Options = from_value(Value::Object(fields)).map_err(|e| bad(e.to_string()))?;
    menu::check(&o.menu)?;
    Ok(TrayIcon {
        title: o.title,
        tooltip: o.tooltip,
        png,
        menu: o.menu,
        ..TrayIcon::default()
    })
}

impl Desk {
    /// Something happened to the tray icon. An item of its menu is also an
    /// item like any other.
    pub fn tray_clicked(&self, event: &TrayEvent) {
        self.tray_events.publish(event);
        if event.kind == TrayEventKind::Menu {
            self.menu_events.publish(&Clicked {
                id: &event.id,
                window: "",
                checked: false,
            });
        }
    }

    /// Publishes an event that a test makes up.
    pub fn inject_tray(&self, json: &str) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Given {
            #[serde(alias = "Kind")]
            kind: TrayEventKind,
            #[serde(default, alias = "ID")]
            id: String,
        }
        let g: Given = serde_json::from_str(json).map_err(|e| format!("tray event: {e}"))?;
        self.tray_clicked(&TrayEvent {
            kind: g.kind,
            id: g.id,
        });
        Ok(())
    }
}

impl TrayArea {
    pub fn new(app: &AppInfo, desk: &Arc<Desk>) -> Arc<Self> {
        // Weak: the function lives in the desk's own areas.
        let to = Arc::downgrade(desk);
        let on_event = Arc::new(move |event| {
            if let Some(desk) = to.upgrade() {
                desk.tray_clicked(&event);
            }
        });
        Arc::new(Self {
            desk: desk.clone(),
            icon: Tray::new(sender(app), on_event),
        })
    }

    pub async fn available(&self) -> bool {
        self.icon.available(self.desk.app().ok()).await
    }

    async fn show(&self, icon: Option<TrayIcon>) -> HostResult<Payload> {
        let done = self.icon.set(self.desk.app().ok(), icon).await;
        done.map(|()| Payload::null()).map_err(platform_error)
    }
}

pub fn area(tray: &Arc<TrayArea>) -> Vec<Registration> {
    let (set, remove) = (tray.clone(), tray.clone());
    vec![
        tray.desk.tray_events.stream("krate/tray.events"),
        func("krate/tray.set", move |_, mut args| {
            let tray = set.clone();
            async move {
                let icon = icon(&mut args)?;
                args.done()?;
                tray.show(Some(icon)).await
            }
        }),
        func("krate/tray.remove", move |_, args| {
            let tray = remove.clone();
            async move {
                args.done()?;
                tray.show(None).await
            }
        }),
    ]
}
