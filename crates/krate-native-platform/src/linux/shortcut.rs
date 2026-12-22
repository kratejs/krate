//! Global shortcuts: key grabs on X11, and the portal on Wayland, where no
//! program can take keys by itself.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_int, c_uint, c_ulong};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use futures_util::StreamExt;
use rustix::event::{PollFd, PollFlags, poll};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};
use zbus::{Connection, Proxy};

use super::ffi::{NULL, Ptr, X11, cstr};
use super::{bus, portal};
use crate::shortcut::{OnPress, Shortcut};
use crate::{AppHandle, Error, Result};

const PORTAL: &str = "org.freedesktop.portal.GlobalShortcuts";

const SHIFT: c_uint = 1;
const CAPS_LOCK: c_uint = 1 << 1;
const CONTROL: c_uint = 1 << 2;
const ALT: c_uint = 1 << 3;
const NUM_LOCK: c_uint = 1 << 4;
const SUPER: c_uint = 1 << 6;
/// A grab names all modifiers, so there is one for each state of the locks.
const LOCKS: [c_uint; 4] = [0, CAPS_LOCK, NUM_LOCK, CAPS_LOCK | NUM_LOCK];
const KEY_PRESS: c_int = 2;
const ASYNC: c_int = 1;

fn unsupported() -> Error {
    Error::Unsupported(
        "a global shortcut in this session (Wayland without the GlobalShortcuts portal)".into(),
    )
}

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn wayland() -> bool {
    set("WAYLAND_DISPLAY") && !set("KRATE_FORCE_X11_SHORTCUTS")
}

/// The name X has for a key.
fn keysym(key: &str) -> String {
    let lower = key.to_lowercase();
    match lower.as_str() {
        "esc" | "escape" => "Escape".into(),
        "enter" | "return" => "Return".into(),
        "tab" => "Tab".into(),
        "backspace" => "BackSpace".into(),
        "delete" => "Delete".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "space" | "plus" | "minus" => lower,
        one if one.chars().count() == 1 => lower,
        _ => key.into(),
    }
}

fn modifiers(keys: &Shortcut) -> c_uint {
    let all = [
        (keys.control, CONTROL),
        (keys.shift, SHIFT),
        (keys.alt, ALT),
        (keys.meta, SUPER),
    ];
    all.iter().filter(|(on, _)| *on).map(|(_, m)| m).sum()
}

/// `XKeyEvent`, in the room of the largest event.
#[repr(C)]
struct KeyEvent {
    kind: c_int,
    serial: c_ulong,
    sent: c_int,
    display: Ptr,
    windows: [c_ulong; 3],
    time: c_ulong,
    places: [c_int; 4],
    state: c_uint,
    code: c_uint,
    same_screen: c_int,
}

#[repr(C)]
union XEvent {
    key: std::mem::ManuallyDrop<KeyEvent>,
    room: [c_ulong; 24],
}

/// The connection whose errors are caught, and whether there was one.
static MINE: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(NULL);
static REFUSED: AtomicBool = AtomicBool::new(false);
/// GDK's handler, which gets every other error.
static BEFORE: AtomicUsize = AtomicUsize::new(0);

type ErrorHandler = unsafe extern "C" fn(Ptr, Ptr) -> c_int;

unsafe extern "C" fn on_error(display: Ptr, error: Ptr) -> c_int {
    if display == MINE.load(Ordering::Acquire) {
        REFUSED.store(true, Ordering::Release);
        return 0;
    }
    match BEFORE.load(Ordering::Acquire) {
        0 => 0,
        // SAFETY: XSetErrorHandler returned it, so it is a handler.
        before => unsafe { std::mem::transmute::<usize, ErrorHandler>(before)(display, error) },
    }
}

enum Command {
    Grab(String, Shortcut, oneshot::Sender<Result<()>>),
    Release(String),
}

/// A thread with a connection of its own to the X server, so its events never
/// mix with those of GTK. It ends when this is dropped.
struct Grabber {
    commands: mpsc::Sender<Command>,
    /// Written to after a command, and closed at the end.
    wake: OwnedFd,
}

struct Keys {
    x: X11,
    display: Ptr,
    root: c_ulong,
    grabs: BTreeMap<String, (c_int, c_uint)>,
    on_press: OnPress,
}

impl Drop for Keys {
    fn drop(&mut self) {
        MINE.store(NULL, Ordering::Release);
        // SAFETY: the connection is this value's own. The server gives up its
        // grabs with it.
        unsafe { (self.x.XCloseDisplay)(self.display) };
    }
}

impl Grabber {
    async fn start(on_press: OnPress) -> Result<Self> {
        let pipe = rustix::pipe::pipe().map_err(|e| Error::failed(e.to_string()))?;
        let (commands, work) = mpsc::channel();
        let (started, ready) = oneshot::channel();
        let run = move || match Keys::open(on_press) {
            Ok(keys) => {
                let _ = started.send(Ok(()));
                keys.run(&work, pipe.0.as_fd());
            }
            Err(e) => drop(started.send(Err(e))),
        };
        std::thread::Builder::new()
            .name("krate-shortcuts".into())
            .spawn(run)
            .map_err(|e| Error::failed(e.to_string()))?;
        ready.await.unwrap_or_else(|_| Err(unsupported()))?;
        Ok(Self {
            commands,
            wake: pipe.1,
        })
    }

    fn tell(&self, command: Command) {
        // The thread only ends after this value.
        let _ = self.commands.send(command);
        let _ = rustix::io::write(&self.wake, &[0]);
    }

    async fn grab(&self, name: &str, keys: &Shortcut) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tell(Command::Grab(name.into(), keys.clone(), tx));
        rx.await
            .unwrap_or_else(|_| Err(Error::failed("the shortcuts have ended")))
    }
}

impl Keys {
    fn open(on_press: OnPress) -> Result<Self> {
        if !set("DISPLAY") {
            return Err(unsupported());
        }
        let x = X11::load().map_err(|_| unsupported())?;
        // SAFETY: the handler has the type of one and handles every display.
        unsafe {
            let display = (x.XOpenDisplay)(std::ptr::null());
            if display.is_null() {
                return Err(unsupported());
            }
            MINE.store(display, Ordering::Release);
            let before = (x.XSetErrorHandler)(on_error as *const () as Ptr) as usize;
            if before != on_error as *const () as usize {
                BEFORE.store(before, Ordering::Release);
            }
            let root = (x.XDefaultRootWindow)(display);
            Ok(Self {
                x,
                display,
                root,
                grabs: BTreeMap::new(),
                on_press,
            })
        }
    }

    fn run(mut self, commands: &mpsc::Receiver<Command>, wake: BorrowedFd<'_>) {
        // SAFETY: the connection stays open for as long as this runs.
        let server = unsafe { BorrowedFd::borrow_raw((self.x.XConnectionNumber)(self.display)) };
        loop {
            // Xlib may have read events along with an answer, and then the
            // socket stays quiet.
            self.read_events();
            let mut fds = [
                PollFd::new(&server, PollFlags::IN),
                PollFd::new(&wake, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return,
                Ok(_) => {}
            }
            if fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR) {
                return;
            }
            if fds[1].revents().is_empty() {
                continue;
            }
            let mut bytes = [0; 16];
            if !matches!(rustix::io::read(wake, &mut bytes), Ok(1..)) {
                return;
            }
            for command in commands.try_iter() {
                match command {
                    Command::Grab(name, keys, done) => drop(done.send(self.grab(name, &keys))),
                    Command::Release(name) => {
                        if let Some((code, mods)) = self.grabs.remove(&name) {
                            self.release(code, mods);
                        }
                    }
                }
            }
        }
    }

    fn read_events(&self) {
        let mut event = XEvent { room: [0; 24] };
        // SAFETY: the event has the room Xlib wants, and a key event is read
        // as one.
        while unsafe { (self.x.XPending)(self.display) } > 0 {
            let (code, state) = unsafe {
                (self.x.XNextEvent)(self.display, (&raw mut event).cast());
                if event.key.kind != KEY_PRESS {
                    continue;
                }
                (event.key.code, event.key.state)
            };
            let state = state & !(CAPS_LOCK | NUM_LOCK);
            for (name, grab) in &self.grabs {
                if (grab.0.cast_unsigned(), grab.1) == (code, state) {
                    (self.on_press)(name.clone());
                }
            }
        }
    }

    fn grab(&mut self, name: String, keys: &Shortcut) -> Result<()> {
        // SAFETY: the connection is open and the name ends with a NUL.
        let code = unsafe {
            let symbol = (self.x.XStringToKeysym)(cstr(&keysym(&keys.key)).as_ptr());
            if symbol == 0 {
                return Err(Error::failed(format!("unknown key {:?}", keys.key)));
            }
            c_int::from((self.x.XKeysymToKeycode)(self.display, symbol))
        };
        if code == 0 {
            let key = &keys.key;
            return Err(Error::failed(format!(
                "the key {key:?} is not on this keyboard"
            )));
        }
        let mods = modifiers(keys);
        if self.grabs.values().any(|g| *g == (code, mods)) {
            return Err(Error::failed(format!(
                "the app has the shortcut {keys} already"
            )));
        }
        REFUSED.store(false, Ordering::Release);
        for lock in LOCKS {
            // SAFETY: as above. Errors come with the next answer.
            unsafe {
                let (x, root) = (&self.x, self.root);
                (x.XGrabKey)(self.display, code, mods | lock, root, 0, ASYNC, ASYNC);
            }
        }
        // SAFETY: as above.
        unsafe { (self.x.XSync)(self.display, 0) };
        if REFUSED.load(Ordering::Acquire) {
            self.release(code, mods);
            return Err(Error::failed(format!(
                "another program has the shortcut {keys}"
            )));
        }
        self.grabs.insert(name, (code, mods));
        Ok(())
    }

    fn release(&self, code: c_int, mods: c_uint) {
        for lock in LOCKS {
            // SAFETY: the connection is open.
            unsafe { (self.x.XUngrabKey)(self.display, code, mods | lock, self.root) };
        }
        // SAFETY: as above.
        unsafe { (self.x.XSync)(self.display, 0) };
    }
}

/// How the portal writes a shortcut, such as `CTRL+SHIFT+k`.
fn trigger(keys: &Shortcut) -> String {
    let mut parts = keys.held(["CTRL", "ALT", "SHIFT", "LOGO"]);
    let one = keys.key.chars().count() == 1;
    let key = if one {
        keys.key.to_lowercase()
    } else {
        keys.key.clone()
    };
    parts.push(&key);
    parts.join("+")
}

/// A session of the portal, which has its shortcuts for good: another set
/// needs another session.
struct Session {
    bus: Connection,
    path: OwnedObjectPath,
    listener: JoinHandle<()>,
}

impl Session {
    async fn open(all: &BTreeMap<String, Shortcut>, on_press: OnPress) -> Result<Self> {
        let failed = |e: zbus::Error| Error::failed(format!("the desktop portal: {e}"));
        let bus = bus::session("a global shortcut").await?;
        if !portal::offers(&bus, PORTAL).await {
            return Err(unsupported());
        }
        let quick = Duration::from_secs(10);
        let made = portal::ask(&bus, PORTAL, "CreateSession", quick, |mut options| {
            options.insert("session_handle_token", portal::token().into());
            (options,)
        });
        let path = made.await?.remove("session_handle");
        // A string by the documentation, though it names an object.
        let path = path
            .and_then(|v| String::try_from(v).ok())
            .and_then(|p| ObjectPath::try_from(p).ok())
            .map(OwnedObjectPath::from)
            .ok_or_else(|| Error::failed("the desktop portal opened no session"))?;

        let portal = Proxy::new(&bus, portal::NAME, portal::PATH, PORTAL).await;
        let presses = portal.map_err(failed)?.receive_signal("Activated").await;
        let mut presses = presses.map_err(failed)?;
        let listener = tokio::spawn({
            let mine = path.clone();
            async move {
                while let Some(press) = presses.next().await {
                    // The session, the name, the time and options.
                    type Press = (OwnedObjectPath, String, u64, portal::Answer);
                    if let Ok((path, name, ..)) = press.body().deserialize::<Press>()
                        && path == mine
                    {
                        on_press(name);
                    }
                }
            }
        });
        // From here on, dropping the session closes it.
        let session = Self {
            bus,
            path,
            listener,
        };
        let list: Vec<(&str, HashMap<&str, Value<'_>>)> = all
            .iter()
            .map(|(name, keys)| {
                let trigger = trigger(keys);
                let about = format!("Krate shortcut {trigger}");
                let options = HashMap::from([
                    ("description", Value::from(about)),
                    ("preferred_trigger", Value::from(trigger)),
                ]);
                (&**name, options)
            })
            .collect();
        // The user may be asked.
        let patience = Duration::from_secs(120);
        let bound = portal::ask(&session.bus, PORTAL, "BindShortcuts", patience, |options| {
            (&session.path, list, "", options)
        });
        bound.await?;
        Ok(session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.listener.abort();
        let (bus, path) = (self.bus.clone(), self.path.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let interface = "org.freedesktop.portal.Session";
                if let Ok(s) = Proxy::new(&bus, portal::NAME, path, interface).await {
                    let _: zbus::Result<()> = s.call("Close", &()).await;
                }
            });
        }
    }
}

#[derive(Default)]
struct State {
    grabber: Option<Grabber>,
    /// Those of the portal.
    bound: BTreeMap<String, Shortcut>,
    session: Option<Session>,
}

pub struct Shortcuts {
    on_press: OnPress,
    state: Mutex<State>,
}

impl Shortcuts {
    pub fn new(on_press: OnPress) -> Self {
        Self {
            on_press,
            state: Mutex::default(),
        }
    }

    pub async fn available(&self, app: Option<&AppHandle>) -> bool {
        if !wayland() {
            return app.is_some();
        }
        match bus::session("a global shortcut").await {
            Ok(bus) => portal::offers(&bus, PORTAL).await,
            Err(_) => false,
        }
    }

    pub async fn register(
        &self,
        app: Option<&AppHandle>,
        name: &str,
        keys: &Shortcut,
    ) -> Result<()> {
        let mut state = self.state.lock().await;
        // The grabs need GDK, which has to set its handler for errors first.
        if app.is_some() && !wayland() {
            if state.grabber.is_none() {
                match Grabber::start(self.on_press.clone()).await {
                    Ok(grabber) => state.grabber = Some(grabber),
                    Err(Error::Unsupported(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            if let Some(grabber) = &state.grabber {
                return grabber.grab(name, keys).await;
            }
        }
        let mut all = state.bound.clone();
        all.insert(name.into(), keys.clone());
        state.session = Some(Session::open(&all, self.on_press.clone()).await?);
        state.bound = all;
        Ok(())
    }

    pub async fn unregister(&self, _: Option<&AppHandle>, name: &str) -> Result<()> {
        let mut state = self.state.lock().await;
        if state.bound.remove(name).is_none() {
            if let Some(grabber) = &state.grabber {
                grabber.tell(Command::Release(name.into()));
            }
            return Ok(());
        }
        state.session = None;
        if !state.bound.is_empty() {
            let left = Session::open(&state.bound, self.on_press.clone()).await?;
            state.session = Some(left);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::mpsc;
    use zbus::message::Header;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::OwnedValue;

    fn keys(text: &str) -> Shortcut {
        Shortcut::parse(text).expect("keys")
    }

    #[test]
    fn keys_as_x_and_the_portal_name_them() {
        for (key, name) in [
            ("K", "k"),
            ("Esc", "Escape"),
            ("F5", "F5"),
            ("SPACE", "space"),
        ] {
            assert_eq!(keysym(key), name);
        }
        assert_eq!(modifiers(&keys("Ctrl+Shift+K")), CONTROL | SHIFT);
        assert_eq!(modifiers(&keys("Alt+Super+F5")), ALT | SUPER);
        assert_eq!(trigger(&keys("Super+Shift+Ctrl+K")), "CTRL+SHIFT+LOGO+k");
        assert_eq!(trigger(&keys("Alt+F5")), "ALT+F5");
        assert_eq!(size_of::<XEvent>(), 24 * size_of::<c_ulong>());
    }

    /// A portal whose user allows everything but the name "no".
    struct Fake(mpsc::UnboundedSender<String>);

    type Given = HashMap<String, OwnedValue>;

    async fn respond(
        bus: &Connection,
        to: &Header<'_>,
        options: &Given,
        code: u32,
        results: Given,
    ) {
        let text = |v: &OwnedValue| String::try_from(v.try_clone().expect("a copy")).expect("text");
        let sender = to
            .sender()
            .expect("a sender")
            .trim_start_matches(':')
            .replace('.', "_");
        let token = text(&options["handle_token"]);
        let path = format!("{}/request/{sender}/{token}", portal::PATH);
        let interface = "org.freedesktop.portal.Request";
        let body = (code, results);
        let sent = bus.emit_signal(None::<&str>, path, interface, "Response", &body);
        sent.await.expect("sent");
    }

    #[zbus::interface(name = "org.freedesktop.portal.GlobalShortcuts")]
    impl Fake {
        // Lower case, unlike the properties of other services.
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            1
        }

        async fn create_session(
            &self,
            options: Given,
            #[zbus(header)] from: Header<'_>,
            #[zbus(connection)] bus: &Connection,
        ) -> OwnedObjectPath {
            let token =
                String::try_from(options["session_handle_token"].try_clone().expect("a copy"));
            let session = format!("{}/session/{}", portal::PATH, token.expect("text"));
            let named = Value::from(session).try_to_owned().expect("a value");
            let results = HashMap::from([("session_handle".to_owned(), named)]);
            // Before the call has its answer.
            respond(bus, &from, &options, 0, results).await;
            ObjectPath::from_static_str_unchecked("/r").into()
        }

        async fn bind_shortcuts(
            &self,
            session: OwnedObjectPath,
            list: Vec<(String, Given)>,
            _parent: String,
            options: Given,
            #[zbus(header)] from: Header<'_>,
            #[zbus(connection)] bus: &Connection,
            #[zbus(signal_emitter)] at: SignalEmitter<'_>,
        ) -> OwnedObjectPath {
            let names: Vec<_> = list.iter().map(|(name, _)| &**name).collect();
            let _ = self.0.send(names.join(","));
            let refused = names.contains(&"no");
            respond(bus, &from, &options, u32::from(refused), Given::new()).await;
            // Another app's press, and one of each of these.
            let other = ObjectPath::from_static_str_unchecked("/other");
            let _ = Self::activated(&at, &other, "other", 1, Given::new()).await;
            for name in names {
                let _ = Self::activated(&at, &session, name, 1, Given::new()).await;
            }
            ObjectPath::from_static_str_unchecked("/r").into()
        }

        #[zbus(signal)]
        async fn activated(
            at: &SignalEmitter<'_>,
            session: &ObjectPath<'_>,
            name: &str,
            time: u64,
            options: Given,
        ) -> zbus::Result<()>;
    }

    /// Plays the portal, so it only runs on a bus made for it.
    #[tokio::test]
    async fn the_portal_takes_shortcuts() {
        if std::env::var("KRATE_TEST_BUS").as_deref() != Ok("1") {
            eprintln!("skipped: set KRATE_TEST_BUS=1 on a private session bus");
            return;
        }
        let _turn = bus::PORTAL_TURN.lock().await;
        let (tx, mut presses) = mpsc::unbounded_channel();
        let all = Shortcuts::new(Arc::new(move |name| drop(tx.send(name))));
        // Without an app there are no grabs, so this is the way of Wayland.
        let e = all.register(None, "a", &keys("Ctrl+K")).await;
        assert!(matches!(e, Err(Error::Unsupported(_))), "{e:?}");

        let (tx, mut bound) = mpsc::unbounded_channel();
        let desktop = Connection::session().await.expect("a bus");
        let served = desktop.object_server().at(portal::PATH, Fake(tx)).await;
        served.expect("served");
        desktop.request_name(portal::NAME).await.expect("the name");
        async fn next(from: &mut mpsc::UnboundedReceiver<String>) -> String {
            let next = tokio::time::timeout(Duration::from_secs(10), from.recv()).await;
            next.expect("in time").expect("open")
        }

        all.register(None, "a", &keys("Ctrl+K"))
            .await
            .expect("bound");
        assert_eq!(next(&mut bound).await, "a");
        assert_eq!(next(&mut presses).await, "a");
        all.register(None, "b", &keys("Ctrl+J"))
            .await
            .expect("bound");
        assert_eq!(next(&mut bound).await, "a,b", "all of them again");
        assert_eq!(next(&mut presses).await, "a");
        assert_eq!(next(&mut presses).await, "b");
        assert!(all.register(None, "no", &keys("Ctrl+N")).await.is_err());
        assert_eq!(next(&mut bound).await, "a,b,no");
        all.unregister(None, "a").await.expect("given back");
        let left = next(&mut bound).await;
        assert_eq!(left, "b", "the refused one was forgotten");
    }
}
