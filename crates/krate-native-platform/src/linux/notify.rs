//! Notifications over the session bus: `org.freedesktop.Notifications`, or
//! the portal in a sandbox, which is all a Flatpak can count on.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use futures_util::StreamExt;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, Message};

use super::bus;
use crate::clipboard::file_uri;
use crate::notify::{Notification, NotifyEvent, OnNotify, Sender};
use crate::{Error, Result};

const SERVICE: &str = "org.freedesktop.Notifications";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
/// The action of a click on the notification itself.
const DEFAULT: &str = "default";

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Service {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        title: &str,
        body: &str,
        actions: &[&str],
        hints: &HashMap<&str, Value<'_>>,
        timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.portal.Notification",
    default_service = "org.freedesktop.portal.Desktop",
    default_path = "/org/freedesktop/portal/desktop",
    gen_blocking = false
)]
trait Portal {
    fn add_notification(
        &self,
        id: &str,
        notification: &HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;
    fn remove_notification(&self, id: &str) -> zbus::Result<()>;
}

fn failed(e: zbus::Error) -> Error {
    if bus::nobody(&e) {
        Error::Unsupported("a notification without a notification service".into())
    } else {
        Error::failed(format!("the notification service: {e}"))
    }
}

/// A notification that is on the screen.
struct Shown {
    id: String,
    /// The close that follows an action is no dismissal.
    acted: bool,
}

enum Route {
    /// The service gives each notification a number.
    Service(ServiceProxy<'static>, Mutex<HashMap<u32, Shown>>),
    /// The portal takes our ids. It does not tell when one is dismissed.
    Portal(PortalProxy<'static>, Mutex<Sent>),
}

#[derive(Default)]
struct Sent {
    ids: HashSet<String>,
    unnamed: u64,
}

/// A connection with somebody listening on it.
struct Link {
    bus: Connection,
    route: Arc<Route>,
    listener: JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Link {
    async fn open(sandboxed: bool, on_event: OnNotify) -> Result<Self> {
        let bus = bus::session("a notification").await?;
        let portal = sandboxed && bus::has_owner(&bus, PORTAL).await;
        let open = async {
            let (route, signals) = if portal {
                let p = PortalProxy::new(&bus).await?;
                let signals = p.inner().receive_all_signals().await?;
                (Route::Portal(p, Mutex::default()), signals)
            } else {
                let p = ServiceProxy::new(&bus).await?;
                let signals = p.inner().receive_all_signals().await?;
                (Route::Service(p, Mutex::default()), signals)
            };
            zbus::Result::Ok((Arc::new(route), signals))
        };
        let (route, mut signals) = open.await.map_err(failed)?;
        let heard = route.clone();
        // One stream for all signals keeps an action before its close.
        let listener = tokio::spawn(async move {
            while let Some(signal) = signals.next().await {
                if let Some(event) = heard.event(&signal).await {
                    on_event(event);
                }
            }
        });
        Ok(Self {
            bus,
            route,
            listener,
        })
    }

    fn alive(&self) -> bool {
        !self.bus.is_closed() && !self.listener.is_finished()
    }
}

fn action_event(id: &str, action: &str) -> NotifyEvent {
    let action = if action == DEFAULT { "" } else { action };
    NotifyEvent {
        id: id.into(),
        action: action.into(),
        closed: false,
    }
}

impl Route {
    async fn event(&self, signal: &Message) -> Option<NotifyEvent> {
        let header = signal.header();
        let name = header.member()?.as_str();
        let body = signal.body();
        match (self, name) {
            (Self::Service(_, shown), "ActionInvoked") => {
                let (number, action): (u32, String) = body.deserialize().ok()?;
                // Waits for a `send` that has no number yet.
                let mut shown = shown.lock().await;
                let one = shown.get_mut(&number)?;
                one.acted = true;
                Some(action_event(&one.id, &action))
            }
            (Self::Service(_, shown), "NotificationClosed") => {
                let (number, _reason): (u32, u32) = body.deserialize().ok()?;
                let one = shown.lock().await.remove(&number)?;
                (!one.acted).then(|| NotifyEvent {
                    id: one.id,
                    action: String::new(),
                    closed: true,
                })
            }
            (Self::Portal(_, sent), "ActionInvoked") => {
                let (id, action, _): (String, String, Vec<OwnedValue>) = body.deserialize().ok()?;
                let ours = sent.lock().await.ids.contains(&id);
                ours.then(|| action_event(&id, &action))
            }
            _ => None,
        }
    }

    async fn send(&self, app: &str, n: &Notification) -> Result<()> {
        match self {
            Self::Service(service, shown) => {
                let mut shown = shown.lock().await;
                let before = shown.iter().find(|(_, s)| !n.id.is_empty() && s.id == n.id);
                let replaces = before.map_or(0, |(number, _)| *number);
                let mut hints = HashMap::from([("urgency", Value::from(urgency(n)))]);
                if n.silent {
                    hints.insert("suppress-sound", true.into());
                }
                let number = service
                    .notify(
                        app,
                        replaces,
                        &icon(&n.icon),
                        &n.title,
                        &n.body,
                        &actions(n),
                        &hints,
                        timeout(n.timeout_ms),
                    )
                    .await
                    .map_err(failed)?;
                if !n.id.is_empty() {
                    shown.remove(&replaces);
                    let id = n.id.clone();
                    shown.insert(number, Shown { id, acted: false });
                }
                Ok(())
            }
            Self::Portal(portal, sent) => {
                let mut sent = sent.lock().await;
                let id = if n.id.is_empty() {
                    sent.unnamed += 1;
                    format!("krate-{}", sent.unnamed)
                } else {
                    n.id.clone()
                };
                let added = portal.add_notification(&id, &for_portal(n)).await;
                added.map_err(failed)?;
                sent.ids.insert(id);
                Ok(())
            }
        }
    }

    async fn close(&self, id: &str) -> Result<()> {
        match self {
            Self::Service(service, shown) => {
                let shown = shown.lock().await;
                let Some((number, _)) = shown.iter().find(|(_, s)| s.id == id) else {
                    return Ok(());
                };
                // The service answers with the signal that it is closed.
                service.close_notification(*number).await.map_err(failed)
            }
            Self::Portal(portal, sent) => {
                sent.lock().await.ids.remove(id);
                portal.remove_notification(id).await.map_err(failed)
            }
        }
    }
}

fn urgency(n: &Notification) -> u8 {
    n.urgency.clamp(0, 2) as u8
}

/// A file becomes an address; everything else is a name of the icon theme.
fn icon(name: &str) -> String {
    let path = Path::new(name);
    if path.is_absolute() && path.exists() {
        file_uri(path)
    } else {
        name.into()
    }
}

/// Pairs of an id and a label.
fn actions(n: &Notification) -> Vec<&str> {
    if n.actions.is_empty() {
        return Vec::new();
    }
    let buttons = n.actions.iter().flat_map(|a| [&*a.id, &*a.label]);
    [DEFAULT, ""].into_iter().chain(buttons).collect()
}

/// On the bus -1 leaves the time to the service and 0 has no end.
fn timeout(ms: i64) -> i32 {
    match ms {
        0 => -1,
        ms if ms < 0 => 0,
        ms => i32::try_from(ms).unwrap_or(i32::MAX),
    }
}

fn for_portal(n: &Notification) -> HashMap<&str, Value<'_>> {
    let priority = ["low", "normal", "urgent"][usize::from(urgency(n))];
    let mut out = HashMap::from([
        ("title", Value::from(&*n.title)),
        ("body", Value::from(&*n.body)),
        ("priority", Value::from(priority)),
    ]);
    if !n.actions.is_empty() {
        out.insert("default-action", DEFAULT.into());
        let buttons: Vec<HashMap<&str, Value<'_>>> = n
            .actions
            .iter()
            .map(|a| {
                HashMap::from([
                    ("label", Value::from(&*a.label)),
                    ("action", Value::from(&*a.id)),
                ])
            })
            .collect();
        out.insert("buttons", buttons.into());
    }
    // A file outside the sandbox means nothing to the portal.
    if !n.icon.is_empty() && !n.icon.contains('/') {
        let names = Value::from(vec![&*n.icon]);
        out.insert("icon", ("themed", names).into());
    }
    out
}

pub struct Notifier {
    sender: Sender,
    on_event: OnNotify,
    sandboxed: bool,
    link: Mutex<Option<Arc<Link>>>,
}

impl Notifier {
    pub fn new(sender: Sender, on_event: OnNotify) -> Self {
        Self::at(sender, on_event, bus::sandboxed())
    }

    fn at(sender: Sender, on_event: OnNotify, sandboxed: bool) -> Self {
        Self {
            sender,
            on_event,
            sandboxed,
            link: Mutex::default(),
        }
    }

    /// The connection, or a new one when the last has died.
    async fn link(&self) -> Result<Arc<Link>> {
        let mut link = self.link.lock().await;
        if let Some(link) = link.as_ref().filter(|l| l.alive()) {
            return Ok(link.clone());
        }
        let new = Arc::new(Link::open(self.sandboxed, self.on_event.clone()).await?);
        *link = Some(new.clone());
        Ok(new)
    }

    pub async fn available(&self) -> bool {
        match self.link().await {
            Ok(link) => match &*link.route {
                Route::Portal(..) => true,
                Route::Service(..) => bus::has_owner(&link.bus, SERVICE).await,
            },
            Err(_) => false,
        }
    }

    pub async fn send(&self, n: Notification) -> Result<()> {
        let link = self.link().await?;
        bus::in_time(
            "the notification service",
            link.route.send(&self.sender.id, &n),
        )
        .await
    }

    pub async fn close(&self, id: &str) -> Result<()> {
        let link = self.link().await?;
        bus::in_time("the notification service", link.route.close(id)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::Action;
    use std::time::Duration;
    use tokio::sync::mpsc;
    use zbus::object_server::SignalEmitter;

    #[test]
    fn what_the_bus_wants() {
        assert_eq!([timeout(0), timeout(-5), timeout(700)], [-1, 0, 700]);
        assert_eq!(timeout(i64::MAX), i32::MAX);
        assert_eq!(icon("mail-unread"), "mail-unread");
        assert_eq!(icon("/no/such file.png"), "/no/such file.png");
        assert_eq!(icon("/"), "file:///");
        let mut n = Notification::default();
        assert!(actions(&n).is_empty());
        n.actions.push(Action {
            id: "a".into(),
            label: "A".into(),
        });
        assert_eq!(actions(&n), ["default", "", "a", "A"]);
        assert_eq!(urgency(&n), 0);
        n.urgency = 99;
        assert_eq!(urgency(&n), 2);
    }

    /// Both services on one bus, which write down what they are told.
    #[derive(Clone)]
    struct Fake(mpsc::UnboundedSender<String>);

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Fake {
        #[allow(clippy::too_many_arguments)]
        async fn notify(
            &self,
            app: String,
            replaces: u32,
            _icon: String,
            title: String,
            body: String,
            actions: Vec<String>,
            hints: HashMap<String, OwnedValue>,
            timeout: i32,
            #[zbus(signal_emitter)] at: SignalEmitter<'_>,
        ) -> u32 {
            let silent = hints.contains_key("suppress-sound");
            let _ = self.0.send(format!(
                "{app} {replaces} {title} {body} {actions:?} {silent} {timeout}"
            ));
            let number = if replaces == 0 { 40 } else { replaces };
            // Faster than the answer with the number.
            if title == "quick" {
                let _ = Self::action_invoked(&at, number, "yes").await;
                let _ = Self::notification_closed(&at, number, 2).await;
            }
            number
        }

        async fn close_notification(&self, id: u32, #[zbus(signal_emitter)] at: SignalEmitter<'_>) {
            let _ = Self::notification_closed(&at, id, 3).await;
        }

        #[zbus(signal)]
        async fn action_invoked(at: &SignalEmitter<'_>, id: u32, action: &str) -> zbus::Result<()>;
        #[zbus(signal)]
        async fn notification_closed(
            at: &SignalEmitter<'_>,
            id: u32,
            reason: u32,
        ) -> zbus::Result<()>;
    }

    struct FakePortal(mpsc::UnboundedSender<String>);

    #[zbus::interface(name = "org.freedesktop.portal.Notification")]
    impl FakePortal {
        async fn add_notification(
            &self,
            id: String,
            n: HashMap<String, OwnedValue>,
            #[zbus(signal_emitter)] at: SignalEmitter<'_>,
        ) {
            let mut keys: Vec<_> = n.keys().cloned().collect();
            keys.sort();
            let _ = self.0.send(format!("{id} {}", keys.join(",")));
            for (id, action) in [("other", "x"), (&*id, "default"), (&*id, "yes")] {
                let _ = Self::action_invoked(&at, id, action, Vec::new()).await;
            }
        }

        async fn remove_notification(&self, id: String) {
            let _ = self.0.send(format!("remove {id}"));
        }

        #[zbus(signal)]
        async fn action_invoked(
            at: &SignalEmitter<'_>,
            id: &str,
            action: &str,
            parameter: Vec<Value<'_>>,
        ) -> zbus::Result<()>;
    }

    async fn next<T>(from: &mut mpsc::UnboundedReceiver<T>) -> T {
        let next = tokio::time::timeout(Duration::from_secs(10), from.recv()).await;
        next.expect("in time").expect("open")
    }

    fn notifier(sandboxed: bool) -> (Notifier, mpsc::UnboundedReceiver<NotifyEvent>) {
        let (tx, events) = mpsc::unbounded_channel();
        let sender = Sender {
            id: "a.b".into(),
            name: "T".into(),
        };
        let on_event: OnNotify = Arc::new(move |e| drop(tx.send(e)));
        (Notifier::at(sender, on_event, sandboxed), events)
    }

    fn event(id: &str, action: &str, closed: bool) -> NotifyEvent {
        NotifyEvent {
            id: id.into(),
            action: action.into(),
            closed,
        }
    }

    /// Takes the names of the notification services, so it only runs on a bus
    /// made for it.
    #[tokio::test]
    async fn services_show_notifications_and_tell_of_clicks() {
        if std::env::var("KRATE_TEST_BUS").as_deref() != Ok("1") {
            eprintln!("skipped: set KRATE_TEST_BUS=1 on a private session bus");
            return;
        }
        let _turn = bus::PORTAL_TURN.lock().await;
        let (n, mut events) = notifier(false);
        assert!(!n.available().await);
        let mut note = Notification {
            id: "mail".into(),
            title: "quick".into(),
            body: "B".into(),
            actions: vec![Action {
                id: "yes".into(),
                label: "Yes".into(),
            }],
            silent: true,
            ..Notification::default()
        };
        let e = n.send(note.clone()).await.expect_err("nobody is there");
        assert!(matches!(e, Error::Unsupported(_)), "{e}");

        let (tx, mut heard) = mpsc::unbounded_channel();
        let service = Connection::session().await.expect("a bus");
        let (path, portal) = (
            "/org/freedesktop/Notifications",
            "/org/freedesktop/portal/desktop",
        );
        let objects = service.object_server();
        objects.at(path, Fake(tx.clone())).await.expect("served");
        objects.at(portal, FakePortal(tx)).await.expect("served");
        service.request_name(SERVICE).await.expect("the name");
        assert!(n.available().await, "it came later");

        n.send(note.clone()).await.expect("sent");
        assert_eq!(
            next(&mut heard).await,
            r#"a.b 0 quick B ["default", "", "yes", "Yes"] true -1"#
        );
        assert_eq!(next(&mut events).await, event("mail", "yes", false));

        // The close after the action was no event, and forgot the number.
        (note.title, note.silent, note.timeout_ms) = ("slow".into(), false, -1);
        note.actions.clear();
        n.send(note.clone()).await.expect("sent");
        assert_eq!(next(&mut heard).await, "a.b 0 slow B [] false 0");
        n.send(note.clone()).await.expect("sent");
        assert_eq!(next(&mut heard).await, "a.b 40 slow B [] false 0");
        n.close("mail").await.expect("closed");
        assert_eq!(next(&mut events).await, event("mail", "", true));
        n.close("mail").await.expect("gone already");

        // In a sandbox, once there is a portal.
        service.request_name(PORTAL).await.expect("the name");
        let (n, mut events) = notifier(true);
        assert!(n.available().await);
        note.icon = "mail-unread".into();
        n.send(note.clone()).await.expect("sent");
        assert_eq!(next(&mut heard).await, "mail body,icon,priority,title");
        assert_eq!(next(&mut events).await, event("mail", "", false));
        assert_eq!(next(&mut events).await, event("mail", "yes", false));
        n.close("mail").await.expect("closed");
        assert_eq!(next(&mut heard).await, "remove mail");
        note.id.clear();
        n.send(note).await.expect("sent");
        assert!(next(&mut heard).await.starts_with("krate-1 "));
    }
}
