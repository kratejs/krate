//! Battery, idle time, sleep and the screen lock.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use krate_native_platform::power::{Awake, Power, PowerEvent, Sample};
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Serialize;

use super::desk::{Desk, platform_error};
use super::{encode, func, stream};
use crate::registry::Registration;

/// How often the battery and the idle time are looked at while a page
/// listens; no system tells of them.
const EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct State {
    on_battery: bool,
    /// -1 when it is not known.
    idle_seconds: f64,
    locked: bool,
    idle_state: &'static str,
}

#[derive(Serialize)]
struct Told {
    kind: PowerEvent,
}

/// Turns samples into events.
#[derive(Default)]
struct Tracker {
    on_battery: Option<bool>,
    idle: bool,
    /// Told by the system, which not always says it when it is asked.
    locked: bool,
    /// Seconds without input that count as idle; 0 for never.
    threshold: f64,
}

impl Tracker {
    fn is_idle(&self, seconds: f64) -> bool {
        self.threshold > 0.0 && seconds >= self.threshold
    }

    fn update(&mut self, s: Sample) -> Vec<PowerEvent> {
        let mut events = Vec::new();
        let before = self.on_battery.replace(s.on_battery);
        if before.is_some_and(|b| b != s.on_battery) {
            events.push(if s.on_battery {
                PowerEvent::Battery
            } else {
                PowerEvent::Ac
            });
        }
        if let Some(seconds) = s.idle {
            let idle = self.is_idle(seconds);
            if idle != self.idle && self.threshold > 0.0 {
                events.push(if idle {
                    PowerEvent::Idle
                } else {
                    PowerEvent::Active
                });
            }
            self.idle = idle;
        }
        events
    }

    fn told(&mut self, event: PowerEvent) {
        match event {
            PowerEvent::Lock => self.locked = true,
            PowerEvent::Unlock => self.locked = false,
            _ => {}
        }
    }

    fn state(&self, s: Sample) -> State {
        let locked = s.locked || self.locked;
        State {
            on_battery: s.on_battery,
            idle_seconds: s.idle.unwrap_or(-1.0),
            locked,
            idle_state: match s.idle {
                _ if locked => "locked",
                None => "unknown",
                Some(seconds) if self.is_idle(seconds) => "idle",
                Some(_) => "active",
            },
        }
    }
}

#[derive(Default)]
struct Blockers {
    last: u64,
    held: HashMap<String, Awake>,
}

pub struct PowerArea {
    desk: Arc<Desk>,
    power: Power,
    tracker: Mutex<Tracker>,
    blockers: Mutex<Blockers>,
    /// Alive while pages listen.
    listening: tokio::sync::Mutex<std::sync::Weak<Listening>>,
}

/// Looks at the system until it is dropped.
struct Listening {
    _watch: krate_native_platform::power::Watch,
    look: tokio::task::JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.look.abort();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PowerArea {
    pub fn new(app_id: &str, desk: &Arc<Desk>) -> Arc<Self> {
        Arc::new(Self {
            desk: desk.clone(),
            power: Power::new(app_id),
            tracker: Mutex::default(),
            blockers: Mutex::default(),
            listening: tokio::sync::Mutex::default(),
        })
    }

    pub fn available(&self) -> bool {
        self.power.available(self.desk.app().ok())
    }

    async fn sample(&self) -> HostResult<Sample> {
        let sample = self.power.sample(self.desk.app().ok()).await;
        sample.map_err(platform_error)
    }

    /// Takes an event of the system.
    pub fn told(&self, kind: PowerEvent) {
        lock(&self.tracker).told(kind);
        self.desk.power_events.publish(&Told { kind });
    }

    /// Starts looking, or joins those who do.
    async fn listen(self: &Arc<Self>) -> Arc<Listening> {
        let mut listening = self.listening.lock().await;
        if let Some(there) = listening.upgrade() {
            return there;
        }
        // Weak: it is this area that holds the function in the end.
        let to = Arc::downgrade(self);
        let on_event = Arc::new(move |event| {
            if let Some(area) = to.upgrade() {
                area.told(event);
            }
        });
        let watch = self.power.watch(on_event).await;
        let area = self.clone();
        let look = tokio::spawn(async move {
            let mut ticks = tokio::time::interval(EVERY);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                let Ok(sample) = area.sample().await else {
                    continue;
                };
                let events = lock(&area.tracker).update(sample);
                for kind in events {
                    area.desk.power_events.publish(&Told { kind });
                }
            }
        });
        let new = Arc::new(Listening {
            _watch: watch,
            look,
        });
        *listening = Arc::downgrade(&new);
        new
    }

    async fn stay_awake(&self, reason: &str, display: bool) -> HostResult<String> {
        let app = self.desk.app().ok();
        let awake = self.power.stay_awake(app, reason, display).await;
        let awake = awake.map_err(platform_error)?;
        let mut blockers = lock(&self.blockers);
        blockers.last += 1;
        let id = format!("b{}", blockers.last);
        blockers.held.insert(id.clone(), awake);
        Ok(id)
    }
}

pub fn area(area: &Arc<PowerArea>) -> Vec<Registration> {
    let [events, state, idle, threshold, prevent, allow] = [(); 6].map(|()| area.clone());
    vec![
        stream("krate/power.events", move |_, args, out| {
            let area = events.clone();
            async move {
                args.done()?;
                if !area.available() {
                    area.sample().await?;
                }
                // First, or an event of the first look is lost.
                let told = area.desk.power_events.follow(out);
                let _listening = area.listen().await;
                told.await
            }
        }),
        func("krate/power.state", move |_, args| {
            let area = state.clone();
            async move {
                args.done()?;
                let sample = area.sample().await?;
                let state = lock(&area.tracker).state(sample);
                encode(&state)
            }
        }),
        func("krate/power.idleTime", move |_, args| {
            let area = idle.clone();
            async move {
                args.done()?;
                encode(&area.sample().await?.idle.unwrap_or(-1.0))
            }
        }),
        func("krate/power.setIdleThreshold", move |_, mut args| {
            let area = threshold.clone();
            async move {
                let seconds: f64 = args.required("seconds")?;
                args.done()?;
                let mut tracker = lock(&area.tracker);
                tracker.threshold = seconds.max(0.0);
                if tracker.threshold == 0.0 {
                    tracker.idle = false;
                }
                Ok(Payload::null())
            }
        }),
        func("krate/power.preventSleep", move |_, mut args| {
            let area = prevent.clone();
            async move {
                let reason: String = args.required("reason")?;
                let display: Option<bool> = args.optional("display")?;
                args.done()?;
                let id = area.stay_awake(&reason, display.unwrap_or_default());
                encode(&id.await?)
            }
        }),
        func("krate/power.allowSleep", move |_, mut args| {
            let area = allow.clone();
            async move {
                let id: String = args.required("id")?;
                args.done()?;
                // An unknown one is fine.
                let held = lock(&area.blockers).held.remove(&id);
                drop(held);
                Ok(Payload::null())
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(on_battery: bool, idle: Option<f64>) -> Sample {
        Sample {
            on_battery,
            idle,
            locked: false,
        }
    }

    /// The rules of Go's `sdk/power/tracker.go`.
    #[test]
    fn samples_become_events() {
        use PowerEvent::{Ac, Active, Battery, Idle};
        let mut t = Tracker::default();
        assert_eq!(t.update(sample(true, Some(900.0))), [], "the first look");
        assert_eq!(t.update(sample(false, Some(900.0))), [Ac]);
        t.threshold = 60.0;
        assert_eq!(t.update(sample(true, Some(60.0))), [Battery, Idle]);
        assert_eq!(t.update(sample(true, Some(63.0))), []);
        assert_eq!(t.update(sample(true, None)), [], "not known for a moment");
        assert_eq!(t.update(sample(true, Some(1.0))), [Active]);
    }

    #[test]
    fn the_state_says_how_the_user_is() {
        let mut t = Tracker::default();
        let is = |t: &Tracker, idle| t.state(sample(false, idle)).idle_state;
        assert_eq!(is(&t, Some(900.0)), "active", "without a threshold");
        assert_eq!(is(&t, None), "unknown");
        t.threshold = 60.0;
        assert_eq!(is(&t, Some(900.0)), "idle");
        t.told(PowerEvent::Lock);
        assert_eq!(is(&t, Some(1.0)), "locked");
        t.told(PowerEvent::Suspend);
        t.told(PowerEvent::Unlock);
        assert_eq!(is(&t, Some(1.0)), "active");
        let json = serde_json::to_string(&t.state(sample(true, None))).expect("json");
        let want = r#"{"onBattery":true,"idleSeconds":-1.0,"locked":false,"idleState":"unknown"}"#;
        assert_eq!(json, want);
    }
}
