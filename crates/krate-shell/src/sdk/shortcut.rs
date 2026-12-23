//! Shortcuts that work in every program.

use std::collections::BTreeMap;
use std::sync::Arc;

use krate_native_platform::shortcut::{Shortcut, Shortcuts};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::desk::{Desk, platform_error};
use super::func;
use crate::registry::Registration;

#[derive(Serialize)]
struct Pressed<'a> {
    id: &'a str,
}

pub struct ShortcutArea {
    desk: Arc<Desk>,
    pub keys: Shortcuts,
}

/// Those the app has, by the handle it chose.
pub type Handles = Mutex<BTreeMap<String, Shortcut>>;

impl Desk {
    pub fn shortcut_pressed(&self, id: &str) {
        self.shortcut_events.publish(&Pressed { id });
    }

    /// Publishes a press that a test makes up, of a shortcut the app has.
    pub async fn inject_shortcut(&self, json: &str) -> Result<(), String> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Given {
            #[serde(alias = "ID")]
            id: String,
            #[serde(alias = "Accelerator")]
            accelerator: String,
        }
        let g: Given = serde_json::from_str(json).map_err(|e| format!("shortcut event: {e}"))?;
        if g.id.is_empty() && g.accelerator.is_empty() {
            return Err(
                "shortcut event: accelerator (as the app registered it) or id (the \
                        handle) is required"
                    .into(),
            );
        }
        let wanted = match &*g.accelerator {
            "" => None,
            keys => Some(Shortcut::parse(keys)?),
        };
        let all = self.shortcuts.lock().await;
        let mut hit = false;
        for (id, keys) in all.iter() {
            if (!g.id.is_empty() && *id == g.id) || Some(keys) == wanted.as_ref() {
                self.shortcut_pressed(id);
                hit = true;
            }
        }
        if hit {
            return Ok(());
        }
        let known: Vec<String> = all.iter().map(|(id, k)| format!("{id}={k}")).collect();
        let known = if known.is_empty() {
            "none is registered".to_owned()
        } else {
            format!("registered: {}", known.join(", "))
        };
        Err(format!(
            "no shortcut is registered for {:?}; {known} (the app registers it with \
             shortcut.register, and the operating system must have accepted it)",
            g.id + &g.accelerator
        ))
    }
}

impl ShortcutArea {
    pub fn new(desk: &Arc<Desk>) -> Arc<Self> {
        let to = Arc::downgrade(desk);
        let on_press = Arc::new(move |id: String| {
            if let Some(desk) = to.upgrade() {
                desk.shortcut_pressed(&id);
            }
        });
        Arc::new(Self {
            desk: desk.clone(),
            keys: Shortcuts::new(on_press),
        })
    }

    pub async fn available(&self) -> bool {
        self.keys.available(self.desk.app().ok()).await
    }

    async fn register(&self, handle: String, keys: Shortcut) -> HostResult<()> {
        let mut all = self.desk.shortcuts.lock().await;
        if all.contains_key(&handle) {
            return Err(HostError::bad_args(format!(
                "shortcut handle {handle:?} is already registered"
            )));
        }
        let app = self.desk.app().ok();
        let done = self.keys.register(app, &handle, &keys).await;
        done.map_err(platform_error)?;
        all.insert(handle, keys);
        Ok(())
    }

    async fn unregister(&self, handle: &str) -> HostResult<()> {
        let mut all = self.desk.shortcuts.lock().await;
        if all.remove(handle).is_none() {
            return Ok(());
        }
        let app = self.desk.app().ok();
        let done = self.keys.unregister(app, handle).await;
        done.map_err(platform_error)
    }
}

pub fn area(area: &Arc<ShortcutArea>) -> Vec<Registration> {
    let (register, unregister) = (area.clone(), area.clone());
    vec![
        area.desk.shortcut_events.stream("krate/shortcut.events"),
        func("krate/shortcut.register", move |_, mut args| {
            let area = register.clone();
            async move {
                let handle: String = args.required("handle")?;
                let keys: String = args.required("accelerator")?;
                args.done()?;
                let keys = Shortcut::parse(&keys).map_err(HostError::bad_args)?;
                area.register(handle, keys).await?;
                Ok(Payload::null())
            }
        }),
        func("krate/shortcut.unregister", move |_, mut args| {
            let area = unregister.clone();
            async move {
                let handle: String = args.required("handle")?;
                args.done()?;
                area.unregister(&handle).await?;
                Ok(Payload::null())
            }
        }),
    ]
}
