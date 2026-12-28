//! The badge and the progress on the app's icon.

use std::sync::Arc;

use krate_native_platform::badge::{Badge, BadgeChange, Progress};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use tokio::sync::Mutex;

use super::desk::{Desk, platform_error};
use super::{encode, func};
use crate::registry::Registration;

pub struct BadgeArea {
    desk: Arc<Desk>,
    icon: Badge,
    /// What the icon shows. No system tells it.
    shown: Mutex<(String, Progress)>,
}

impl BadgeArea {
    pub fn new(app_id: &str, desk: &Arc<Desk>) -> Arc<Self> {
        Arc::new(Self {
            desk: desk.clone(),
            icon: Badge::new(app_id),
            shown: Mutex::default(),
        })
    }

    pub async fn available(&self) -> bool {
        self.icon.available(self.desk.app().ok()).await
    }

    async fn change(&self, change: BadgeChange) -> HostResult<Payload> {
        // Held until the icon shows it, so that changes keep their order.
        let mut shown = self.shown.lock().await;
        let done = self.icon.change(self.desk.app().ok(), change.clone()).await;
        done.map_err(platform_error)?;
        match change {
            BadgeChange::Text(text) => shown.0 = text,
            BadgeChange::Progress(progress) => shown.1 = progress,
            BadgeChange::Urgent(_) => {}
        }
        Ok(Payload::null())
    }
}

pub fn area(area: &Arc<BadgeArea>) -> Vec<Registration> {
    let [set, get, set_progress, progress, urgent] = [(); 5].map(|()| area.clone());
    vec![
        func("krate/badge.set", move |_, mut args| {
            let area = set.clone();
            async move {
                let text: String = args.required("text")?;
                args.done()?;
                area.change(BadgeChange::Text(text)).await
            }
        }),
        func("krate/badge.get", move |_, args| {
            let area = get.clone();
            async move {
                args.done()?;
                encode(&area.shown.lock().await.0)
            }
        }),
        func("krate/badge.setProgress", move |_, mut args| {
            let area = set_progress.clone();
            async move {
                let state: String = args.required("state")?;
                let value: Option<f64> = args.optional("value")?;
                args.done()?;
                let progress = Progress::new(&state, value.unwrap_or_default());
                let bad = |e| HostError::bad_args(format!("krate/badge.setProgress: {e}"));
                area.change(BadgeChange::Progress(progress.map_err(bad)?))
                    .await
            }
        }),
        func("krate/badge.progress", move |_, args| {
            let area = progress.clone();
            async move {
                args.done()?;
                encode(&area.shown.lock().await.1)
            }
        }),
        func("krate/badge.setUrgent", move |_, mut args| {
            let area = urgent.clone();
            async move {
                let on: bool = args.required("on")?;
                args.done()?;
                area.change(BadgeChange::Urgent(on)).await
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::testing::{call, desk};
    use super::*;

    /// Without a change that the system would hear of.
    #[tokio::test]
    async fn what_the_icon_cannot_show_is_not_kept() {
        let dir = tempfile::tempdir().expect("a directory");
        let area = area(&BadgeArea::new("a.b", &desk(dir.path())));
        for (id, args, code) in [
            ("krate/badge.setProgress", r#"["busy", 0.5]"#, "bad_args"),
            ("krate/badge.setProgress", "[]", "bad_args"),
            // Neither a launcher of Linux nor a system without a window.
            ("krate/badge.set", r#"["new"]"#, "unsupported"),
        ] {
            assert_eq!(call(&area, id, args).await, Err(code.into()), "{id}");
        }
        let get = call(&area, "krate/badge.get", "[]").await;
        assert_eq!(get.as_deref(), Ok("\"\""));
        let progress = call(&area, "krate/badge.progress", "[]").await;
        assert_eq!(progress.as_deref(), Ok(r#"{"state":"none","value":0}"#));
    }
}
