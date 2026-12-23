//! logind and UPower on the system bus, and what a session has against
//! sleep and for the idle time.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type};
use zbus::{Connection, Proxy};

use super::bus;
use crate::power::{Awake, OnPower, PowerEvent, Sample};
use crate::{AppHandle, Error, Result};

const LOGIN: &str = "org.freedesktop.login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
/// systemd takes it for the session of the caller.
const ANY_SESSION: &str = "/org/freedesktop/login1/session/auto";
const SAVER: &str = "org.freedesktop.ScreenSaver";
const SAVER_PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];
/// These services answer at once or never.
const PATIENCE: Duration = Duration::from_secs(5);

/// A connection that is made when it is needed, and again when it broke.
#[derive(Default)]
struct Line(Mutex<Option<Connection>>);

impl Line {
    async fn get(&self, connect: impl AsyncFnOnce() -> Option<Connection>) -> Option<Connection> {
        let mut held = self.0.lock().await;
        if held.as_ref().is_none_or(|c| c.is_closed()) {
            *held = connect().await;
        }
        held.clone()
    }
}

pub struct Power {
    app_id: String,
    system: Line,
    session: Line,
}

async fn call<A, R>(
    bus: &Connection,
    (service, path, interface): (&str, &str, &str),
    method: &str,
    args: &A,
) -> Option<R>
where
    A: serde::Serialize + DynamicType,
    R: serde::de::DeserializeOwned + Type,
{
    let asked = bus.call_method(Some(service), path, Some(interface), method, args);
    let answer = tokio::time::timeout(PATIENCE, asked).await.ok()?.ok()?;
    answer.body().deserialize().ok()
}

async fn property<T: TryFrom<OwnedValue>>(
    bus: &Connection,
    (service, path, interface): (&str, &str, &str),
    name: &str,
) -> Option<T> {
    let properties = (service, path, "org.freedesktop.DBus.Properties");
    let value: OwnedValue = call(bus, properties, "Get", &(interface, name)).await?;
    value.try_into().ok()
}

/// The object of the session the app runs in.
async fn my_session(system: &Connection) -> String {
    let manager = (LOGIN, "/org/freedesktop/login1", MANAGER);
    let id = std::env::var("XDG_SESSION_ID").unwrap_or_default();
    let mut path: Option<OwnedObjectPath> = None;
    if !id.is_empty() {
        path = call(system, manager, "GetSession", &id).await;
    }
    if path.is_none() {
        path = call(system, manager, "GetSessionByPID", &std::process::id()).await;
    }
    path.map_or_else(|| ANY_SESSION.to_owned(), |p| p.to_string())
}

/// What the kernel knows of the power supplies: plugged in, or a battery that
/// gets empty.
fn on_battery(supplies: &Path) -> bool {
    let (mut plugged, mut discharging) = (false, false);
    for supply in std::fs::read_dir(supplies).into_iter().flatten().flatten() {
        let read = |name| {
            let text = std::fs::read_to_string(supply.path().join(name));
            text.unwrap_or_default().trim().to_ascii_lowercase()
        };
        match &*read("type") {
            "battery" => discharging |= read("status") == "discharging",
            kind if kind == "mains" || kind == "wireless" || kind.starts_with("usb") => {
                plugged |= read("online") == "1";
            }
            _ => {}
        }
    }
    discharging && !plugged
}

/// Ends a blocker when it is dropped.
struct Inhibited {
    bus: Connection,
    object: (&'static str, &'static str, &'static str),
    method: &'static str,
    cookie: u32,
    runtime: tokio::runtime::Handle,
}

impl Drop for Inhibited {
    fn drop(&mut self) {
        let (bus, object, method, cookie) =
            (self.bus.clone(), self.object, self.method, self.cookie);
        self.runtime.spawn(async move {
            let _: Option<()> = call(&bus, object, method, &cookie).await;
        });
    }
}

impl Power {
    pub fn new(app_id: &str) -> Self {
        Self {
            app_id: if app_id.is_empty() { "krate" } else { app_id }.into(),
            system: Line::default(),
            session: Line::default(),
        }
    }

    async fn system(&self) -> Option<Connection> {
        self.system
            .get(async || {
                let made = tokio::time::timeout(PATIENCE, Connection::system()).await;
                made.ok()?.ok()
            })
            .await
    }

    async fn session(&self) -> Option<Connection> {
        self.session
            .get(async || bus::session("the state of the session").await.ok())
            .await
    }

    async fn idle(&self, system: Option<&(Connection, String)>) -> Option<f64> {
        if let Some(bus) = self.session().await {
            let mutter = "org.gnome.Mutter.IdleMonitor";
            let monitor = (mutter, "/org/gnome/Mutter/IdleMonitor/Core", mutter);
            if let Some(ms) = call::<_, u64>(&bus, monitor, "GetIdletime", &()).await {
                return Some(ms as f64 / 1000.0);
            }
            for path in SAVER_PATHS {
                let saver = (SAVER, path, SAVER);
                if let Some(ms) = call::<_, u32>(&bus, saver, "GetSessionIdleTime", &()).await {
                    return Some(f64::from(ms) / 1000.0);
                }
            }
        }
        let (bus, session) = system?;
        let session = (LOGIN, session.as_str(), SESSION);
        if !property::<bool>(bus, session, "IdleHint").await? {
            return Some(0.0);
        }
        let since: u64 = property(bus, session, "IdleSinceHint").await?;
        let since = UNIX_EPOCH + Duration::from_micros(since);
        let idle = SystemTime::now().duration_since(since);
        Some(idle.unwrap_or_default().as_secs_f64())
    }

    pub async fn sample(&self, _: Option<&AppHandle>) -> Result<Sample> {
        let system = match self.system().await {
            Some(bus) => {
                let session = my_session(&bus).await;
                Some((bus, session))
            }
            None => None,
        };
        let mut sample = Sample {
            idle: self.idle(system.as_ref()).await,
            ..Sample::default()
        };
        let mut battery = None;
        if let Some((bus, session)) = &system {
            let session = (LOGIN, session.as_str(), SESSION);
            let locked = property(bus, session, "LockedHint").await;
            sample.locked = locked.unwrap_or_default();
            let upower = "org.freedesktop.UPower";
            let upower = (upower, "/org/freedesktop/UPower", upower);
            battery = property(bus, upower, "OnBattery").await;
        }
        sample.on_battery =
            battery.unwrap_or_else(|| on_battery(Path::new("/sys/class/power_supply")));
        Ok(sample)
    }

    pub async fn watch(&self, on_event: OnPower) -> Box<dyn Send + Sync> {
        // Dropping the set ends its tasks.
        let mut tasks = JoinSet::new();
        let Some(bus) = self.system().await else {
            return Box::new(());
        };
        let session = my_session(&bus).await;
        let heard = async {
            let manager = Proxy::new(&bus, LOGIN, "/org/freedesktop/login1", MANAGER).await?;
            let mut sleep = manager.receive_signal("PrepareForSleep").await?;
            let tell = on_event.clone();
            tasks.spawn(async move {
                while let Some(signal) = sleep.next().await {
                    match signal.body().deserialize::<bool>() {
                        Ok(true) => tell(PowerEvent::Suspend),
                        Ok(false) => tell(PowerEvent::Resume),
                        Err(_) => {}
                    }
                }
            });
            // Signals come from the real object, not from its other name.
            let mut rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .sender(LOGIN)?
                .interface(SESSION)?;
            if session != ANY_SESSION {
                rule = rule.path(session)?;
            }
            let mut locks = zbus::MessageStream::for_match_rule(rule.build(), &bus, None).await?;
            tasks.spawn(async move {
                while let Some(Ok(signal)) = locks.next().await {
                    match signal.header().member().map(|m| m.as_str()) {
                        Some("Lock") => on_event(PowerEvent::Lock),
                        Some("Unlock") => on_event(PowerEvent::Unlock),
                        _ => {}
                    }
                }
            });
            zbus::Result::Ok(())
        };
        if let Err(e) = heard.await {
            eprintln!("krate: sleep and the screen lock are not told: {e}");
        }
        Box::new(std::sync::Mutex::new(tasks))
    }

    pub async fn stay_awake(
        &self,
        _: Option<&AppHandle>,
        reason: &str,
        display: bool,
    ) -> Result<Awake> {
        const NONE: &str = "keeping the machine awake (no service of the session takes a request)";
        let none = || Error::Unsupported(NONE.into());
        let bus = self.session().await.ok_or_else(none)?;
        let held = |object, method, cookie| Inhibited {
            bus: bus.clone(),
            object,
            method,
            cookie,
            runtime: tokio::runtime::Handle::current(),
        };
        let app = self.app_id.as_str();
        // GNOME: 4 is about sleep, 8 about the session getting idle.
        let gnome = "org.gnome.SessionManager";
        let gnome = (gnome, "/org/gnome/SessionManager", gnome);
        let what = if display { 12u32 } else { 4 };
        if let Some(cookie) = call(&bus, gnome, "Inhibit", &(app, 0u32, reason, what)).await {
            return Ok(Awake(Box::new(held(gnome, "Uninhibit", cookie))));
        }
        // Others have one service for sleep and one for the screen.
        let sleep = (
            "org.freedesktop.PowerManagement",
            "/org/freedesktop/PowerManagement/Inhibit",
            "org.freedesktop.PowerManagement.Inhibit",
        );
        let mut all = Vec::new();
        if let Some(cookie) = call(&bus, sleep, "Inhibit", &(app, reason)).await {
            all.push(held(sleep, "UnInhibit", cookie));
        }
        if display || all.is_empty() {
            for path in SAVER_PATHS {
                let saver = (SAVER, path, SAVER);
                if let Some(cookie) = call(&bus, saver, "Inhibit", &(app, reason)).await {
                    all.push(held(saver, "UnInhibit", cookie));
                    break;
                }
            }
        }
        if all.is_empty() {
            return Err(none());
        }
        Ok(Awake(Box::new(all)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::mpsc;

    use super::*;

    #[test]
    fn the_kernel_knows_the_supplies() {
        let dir = std::env::temp_dir().join(format!("krate-supplies-{}", std::process::id()));
        let supply = |name: &str, files: &[(&str, &str)]| {
            std::fs::create_dir_all(dir.join(name)).expect("a directory");
            for (file, text) in files {
                std::fs::write(dir.join(name).join(file), text).expect("a file");
            }
        };
        assert!(!on_battery(&dir), "nothing is known");
        supply(
            "BAT0",
            &[("type", "Battery\n"), ("status", "Discharging\n")],
        );
        assert!(on_battery(&dir));
        supply("AC", &[("type", "Mains\n"), ("online", "0\n")]);
        assert!(on_battery(&dir));
        supply("ucsi", &[("type", "USB\n"), ("online", "1\n")]);
        assert!(!on_battery(&dir), "plugged in, whatever the battery does");
        std::fs::remove_dir_all(dir).expect("removed");
    }

    struct Saver(mpsc::UnboundedSender<String>);

    #[zbus::interface(name = "org.freedesktop.ScreenSaver")]
    impl Saver {
        fn get_session_idle_time(&self) -> u32 {
            4500
        }

        fn inhibit(&self, app: String, reason: String) -> u32 {
            let _ = self.0.send(format!("{app}: {reason}"));
            7
        }

        #[zbus(name = "UnInhibit")]
        fn un_inhibit(&self, cookie: u32) {
            let _ = self.0.send(format!("end {cookie}"));
        }
    }

    struct Session;

    #[zbus::interface(name = "org.freedesktop.login1.Session")]
    impl Session {
        #[zbus(property)]
        fn locked_hint(&self) -> bool {
            true
        }
    }

    struct Manager;

    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl Manager {
        #[zbus(name = "GetSessionByPID")]
        fn get_session_by_pid(&self, _pid: u32) -> OwnedObjectPath {
            OwnedObjectPath::try_from("/org/freedesktop/login1/session/_1").expect("a path")
        }
    }

    async fn next<T>(from: &mut mpsc::UnboundedReceiver<T>) -> T {
        let next = tokio::time::timeout(Duration::from_secs(120), from.recv()).await;
        next.expect("in time").expect("open")
    }

    /// Plays the services, so it only runs on a bus made for it, which is
    /// also the system bus of the test.
    #[tokio::test]
    async fn services_of_the_system_and_the_session() {
        if std::env::var("KRATE_TEST_BUS").as_deref() != Ok("1") {
            eprintln!("skipped: set KRATE_TEST_BUS=1 on a private session bus");
            return;
        }
        let power = Power::new("a.b");
        let on_bus = async || Connection::session().await.ok();
        let _held = power.system.get(on_bus).await.expect("a bus");
        let e = power.stay_awake(None, "work", false).await.err();
        assert!(matches!(e, Some(Error::Unsupported(_))), "{e:?}");
        assert_eq!(power.sample(None).await.expect("a sample").idle, None);

        let (tx, mut asked) = mpsc::unbounded_channel();
        let desktop = Connection::session().await.expect("a bus");
        let objects = desktop.object_server();
        let session = "/org/freedesktop/login1/session/_1";
        objects.at("/ScreenSaver", Saver(tx)).await.expect("served");
        objects.at(session, Session).await.expect("served");
        let manager = objects.at("/org/freedesktop/login1", Manager).await;
        manager.expect("served");
        for name in [SAVER, LOGIN] {
            desktop.request_name(name).await.expect("the name");
        }
        let sample = power.sample(None).await.expect("a sample");
        assert_eq!((sample.idle, sample.locked), (Some(4.5), true));

        let awake = power.stay_awake(None, "work", false).await.expect("awake");
        assert_eq!(next(&mut asked).await, "a.b: work");
        drop(awake);
        assert_eq!(next(&mut asked).await, "end 7");

        let (tx, mut events) = mpsc::unbounded_channel();
        let watch = power
            .watch(Arc::new(move |e| {
                let _ = tx.send(e);
            }))
            .await;
        let emit = async |path: &str, interface: &str, name: &str| {
            let sent = desktop.emit_signal(None::<&str>, path, interface, name, &true);
            sent.await.expect("sent");
        };
        emit("/org/freedesktop/login1/session/_2", SESSION, "Lock").await;
        emit(session, SESSION, "Unlock").await;
        assert_eq!(
            next(&mut events).await,
            PowerEvent::Unlock,
            "of this session"
        );
        emit("/org/freedesktop/login1", MANAGER, "PrepareForSleep").await;
        assert_eq!(next(&mut events).await, PowerEvent::Suspend);
        drop(watch);
        emit(session, SESSION, "Lock").await;
        let end = tokio::time::timeout(Duration::from_secs(120), events.recv()).await;
        assert_eq!(end.expect("the watch ends"), None);
    }
}
