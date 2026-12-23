//! Battery, idle time, sleep and the screen lock: logind, UPower and the
//! services of the session on Linux, IOKit and notifications on macOS, and
//! window messages on Windows.

use std::sync::Arc;

use serde::Serialize;

use crate::{AppHandle, Result};

#[cfg(target_os = "linux")]
use crate::linux::power as os;

/// What the system says at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    pub on_battery: bool,
    /// Seconds since the last key or movement of the pointer, if known.
    pub idle: Option<f64>,
    pub locked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerEvent {
    Suspend,
    Resume,
    Lock,
    Unlock,
    Ac,
    Battery,
    Idle,
    Active,
}

/// Runs on any thread and must not block.
pub type OnPower = Arc<dyn Fn(PowerEvent) + Send + Sync>;

/// Keeps the machine awake until it is dropped.
pub struct Awake(#[allow(dead_code)] pub(crate) Box<dyn Send + Sync>);

pub struct Power(os::Power);

/// Tells of events until it is dropped.
pub struct Watch(#[allow(dead_code)] Box<dyn Send + Sync>);

impl Power {
    pub fn new(app_id: &str) -> Self {
        Self(os::Power::new(app_id))
    }

    pub fn available(&self, app: Option<&AppHandle>) -> bool {
        cfg!(target_os = "linux") || (cfg!(any(windows, target_os = "macos")) && app.is_some())
    }

    pub async fn sample(&self, app: Option<&AppHandle>) -> Result<Sample> {
        self.0.sample(app).await
    }

    /// Tells of sleep and the lock. Windows and macOS tell of them as
    /// [`crate::Event::Power`] instead, whether anyone asks or not.
    pub async fn watch(&self, on_event: OnPower) -> Watch {
        Watch(self.0.watch(on_event).await)
    }

    /// Keeps the machine awake, and with `display` its screen on. The reason
    /// is for the user.
    pub async fn stay_awake(
        &self,
        app: Option<&AppHandle>,
        reason: &str,
        display: bool,
    ) -> Result<Awake> {
        self.0.stay_awake(app, reason, display).await
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    use super::{AppHandle, Awake, OnPower, Result, Sample};
    use crate::Error;

    pub struct Power;

    fn windowed(app: Option<&AppHandle>) -> Result<&AppHandle> {
        app.ok_or_else(|| Error::Unsupported("power information without a window".into()))
    }

    impl Power {
        pub fn new(_: &str) -> Self {
            Self
        }

        pub async fn sample(&self, app: Option<&AppHandle>) -> Result<Sample> {
            windowed(app)?.call(|d| d.power()).await?
        }

        pub async fn watch(&self, _: OnPower) -> Box<dyn Send + Sync> {
            Box::new(())
        }

        pub async fn stay_awake(
            &self,
            app: Option<&AppHandle>,
            reason: &str,
            display: bool,
        ) -> Result<Awake> {
            let reason = reason.to_owned();
            let stay = move |d: &dyn crate::Desktop| d.stay_awake(&reason, display);
            windowed(app)?.call(stay).await?
        }
    }
}

/// Which messages of Windows are events.
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod messages {
    use super::PowerEvent;

    const SUSPEND: usize = 4;
    const RESUME: usize = 7;
    const RESUME_BY_ITSELF: usize = 18;
    const LOCK: usize = 7;
    const UNLOCK: usize = 8;

    /// The parameter of `WM_POWERBROADCAST`. Two of them tell of one wake-up.
    pub fn broadcast(what: usize, asleep: bool) -> Option<PowerEvent> {
        match what {
            SUSPEND => Some(PowerEvent::Suspend),
            RESUME | RESUME_BY_ITSELF if asleep => Some(PowerEvent::Resume),
            _ => None,
        }
    }

    /// The parameter of `WM_WTSSESSION_CHANGE`.
    pub fn session(what: usize) -> Option<PowerEvent> {
        match what {
            LOCK => Some(PowerEvent::Lock),
            UNLOCK => Some(PowerEvent::Unlock),
            _ => None,
        }
    }

    /// Seconds between two counts of milliseconds, which start again at 0
    /// after 49 days.
    pub fn idle(now: u32, last: u32) -> f64 {
        f64::from(now.wrapping_sub(last)) / 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::messages::{broadcast, idle, session};
    use super::*;

    #[test]
    fn messages_of_windows() {
        assert_eq!(broadcast(4, false), Some(PowerEvent::Suspend));
        assert_eq!(broadcast(18, true), Some(PowerEvent::Resume));
        assert_eq!(broadcast(7, false), None, "the second word of a wake-up");
        assert_eq!(broadcast(10, true), None, "the battery changed");
        assert_eq!(session(7), Some(PowerEvent::Lock));
        assert_eq!(session(8), Some(PowerEvent::Unlock));
        assert_eq!(session(5), None, "a session that begins");
        assert_eq!(idle(5000, 2000), 3.0);
        assert_eq!(idle(1000, u32::MAX - 999), 2.0);
        let json = serde_json::to_string(&PowerEvent::Ac).expect("json");
        assert_eq!(json, "\"ac\"");
    }
}
