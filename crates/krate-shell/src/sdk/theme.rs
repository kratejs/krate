//! Light or dark: what the system has, and what the app's own title bars and
//! menus follow.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use krate_native_platform::theme::{Appearance, OnTheme, Source, Theme, Watch};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Serialize;
use tokio::sync::Notify;

use super::desk::{Desk, platform_error};
use super::{encode, func};
use crate::registry::Registration;
use crate::shell::log;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Scheme {
    Light,
    Dark,
}

fn scheme(dark: bool) -> Scheme {
    if dark { Scheme::Dark } else { Scheme::Light }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    /// What the app's title bars have.
    scheme: Scheme,
    high_contrast: bool,
    system: Scheme,
    source: Source,
}

#[derive(Default)]
struct State {
    source: Source,
    system: Option<Appearance>,
}

impl State {
    fn told(&self) -> Told {
        let system = self.system.unwrap_or_default();
        Told {
            scheme: scheme(self.source.is_dark(system)),
            high_contrast: system.high_contrast,
            system: scheme(system.dark),
            source: self.source,
        }
    }
}

pub struct ThemeArea {
    desk: Arc<Desk>,
    theme: Theme,
    state: Mutex<State>,
    changed: Arc<Notify>,
    watch: Mutex<Option<Watch>>,
}

impl ThemeArea {
    pub fn new(desk: &Arc<Desk>) -> Arc<Self> {
        Arc::new(Self {
            desk: desk.clone(),
            theme: Theme::new(),
            state: Mutex::default(),
            changed: Arc::default(),
            watch: Mutex::default(),
        })
    }

    pub fn available(&self) -> bool {
        self.theme.available(self.desk.app().ok())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The system may look different now.
    pub fn changed(&self) {
        self.changed.notify_one();
    }

    /// Follows the system as long as the app runs, whether a page asks or
    /// not: the title bars have to.
    pub async fn follow(self: Arc<Self>) {
        let changed = self.changed.clone();
        let on_change: OnTheme = Arc::new(move || changed.notify_one());
        // Before the first look, or a change between them is lost.
        let watch = self.theme.watch(on_change).await;
        *self.watch.lock().unwrap_or_else(PoisonError::into_inner) = Some(watch);
        loop {
            if let Err(e) = self.look().await {
                log(format_args!("the theme of the system: {}", e.message));
                return;
            }
            self.changed.notified().await;
        }
    }

    /// Reads the system, dresses the windows and tells the pages.
    async fn look(&self) -> HostResult<()> {
        let system = self.read().await?;
        let (first, before, now) = {
            let mut state = self.state();
            let before = state.told();
            let first = state.system.replace(system).is_none();
            (first, before, state.told())
        };
        if first || before != now {
            self.dress().await;
            self.desk.theme_events.publish(&now);
        }
        Ok(())
    }

    async fn read(&self) -> HostResult<Appearance> {
        let read = self.theme.read(self.desk.app().ok()).await;
        read.map_err(platform_error)
    }

    /// Browser mode has no windows to dress.
    async fn dress(&self) {
        let (source, dark) = {
            let state = self.state();
            (state.source, state.told().scheme == Scheme::Dark)
        };
        if let Ok(app) = self.desk.app() {
            let done = app.call(move |d| d.set_theme(source, dark)).await;
            if let Ok(Err(e)) = done {
                log(format_args!("the theme of the windows: {e}"));
            }
        }
    }

    async fn get(&self) -> HostResult<Told> {
        if self.state().system.is_none() {
            // Not for `follow`, which dresses the windows at its first look.
            let system = self.read().await?;
            let state = State {
                source: self.state().source,
                system: Some(system),
            };
            return Ok(state.told());
        }
        Ok(self.state().told())
    }

    async fn set(&self, source: Source) -> HostResult<()> {
        let system = self.read().await?;
        let (before, now) = {
            let mut state = self.state();
            let before = state.told();
            state.source = source;
            state.system = Some(system);
            (before, state.told())
        };
        self.dress().await;
        if before != now {
            self.desk.theme_events.publish(&now);
        }
        Ok(())
    }
}

pub fn area(area: &Arc<ThemeArea>) -> Vec<Registration> {
    let (get, set) = (area.clone(), area.clone());
    vec![
        area.desk.theme_events.stream("krate/theme.events"),
        func("krate/theme.get", move |_, args| {
            let area = get.clone();
            async move {
                args.done()?;
                encode(&area.get().await?)
            }
        }),
        func("krate/theme.set", move |_, mut args| {
            let area = set.clone();
            async move {
                let name: String = args.required("source")?;
                args.done()?;
                let source = Source::parse(&name).ok_or_else(|| {
                    HostError::bad_args(format!(
                        "theme source {name:?}: want system, light or dark"
                    ))
                })?;
                area.set(source).await?;
                Ok(Payload::null())
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_of_the_app_wins() {
        let mut state = State::default();
        let json = |s: &State| serde_json::to_string(&s.told()).expect("json");
        assert_eq!(
            json(&state),
            r#"{"scheme":"light","highContrast":false,"system":"light","source":"system"}"#
        );
        state.system = Some(Appearance {
            dark: true,
            high_contrast: true,
        });
        assert_eq!(state.told().scheme, Scheme::Dark);
        state.source = Source::Light;
        assert_eq!(
            json(&state),
            r#"{"scheme":"light","highContrast":true,"system":"dark","source":"light"}"#
        );
        assert_eq!(Source::parse("DARK"), Some(Source::Dark));
        assert_eq!(Source::parse(""), Some(Source::System));
        assert_eq!(Source::parse("blue"), None);
    }
}
