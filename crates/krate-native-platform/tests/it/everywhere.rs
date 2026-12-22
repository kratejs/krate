//! What the app does outside of its windows: the tray icon.

use krate_native_platform::menu::MenuItem;
use krate_native_platform::tray::TrayIcon;
use krate_native_platform::{Error, Result};

use crate::Test;
use crate::system_ui::PIXEL;

impl Test {
    async fn show_tray(&self, icon: Option<TrayIcon>) -> Result<()> {
        self.app.call(|d| d.set_tray(icon)).await.expect("running")
    }

    /// Without the bus: on Linux this is the tray of older desktops, which the
    /// scenario brings along.
    pub async fn tray(&mut self) {
        #[cfg(target_os = "linux")]
        let docked = xtray::start();
        self.show_tray(None).await.expect("nothing to remove");
        let item = |id: &str| MenuItem {
            id: id.into(),
            label: id.into(),
            ..MenuItem::default()
        };
        let icon = TrayIcon {
            title: "Title".into(),
            tooltip: "A tip".into(),
            png: PIXEL.into(),
            menu: vec![item("open"), item("more")],
            ..TrayIcon::default()
        };
        let bad = TrayIcon {
            png: b"no image".as_slice().into(),
            ..icon.clone()
        };
        let refused = self.show_tray(Some(bad.clone())).await;
        assert!(matches!(refused, Err(Error::Failed(_))), "{refused:?}");
        let shown = self.show_tray(Some(icon.clone())).await;
        #[cfg(windows)]
        if let Err(e) = &shown {
            // A session without Explorer has no notification area.
            println!("  no tray here: {e}");
            return;
        }
        shown.expect("shown");
        #[cfg(target_os = "linux")]
        self.click_docked(docked).await;
        assert!(self.show_tray(Some(bad)).await.is_err());
        let plain = TrayIcon {
            menu: Vec::new(),
            ..icon
        };
        self.show_tray(Some(plain)).await.expect("changed");
        for _ in 0..2 {
            self.show_tray(None).await.expect("removed");
        }
    }

    #[cfg(target_os = "linux")]
    async fn click_docked(&mut self, docked: tokio::sync::oneshot::Receiver<()>) {
        use krate_native_platform::Event;
        use krate_native_platform::tray::{TrayEvent, TrayEventKind};

        use crate::{input, soon};

        soon("the icon in the tray", async { docked.await.ok() }).await;
        for (button, kind) in [
            ("1", TrayEventKind::Click),
            ("2", TrayEventKind::MiddleClick),
            ("3", TrayEventKind::RightClick),
        ] {
            input::click_at(8, 8, button).await;
            self.wait(&Event::Tray(kind.into())).await;
        }
        // The menu is open now.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        input::keys(&self.app, &["Down", "Down", "Return"]).await;
        self.wait(&Event::Tray(TrayEvent::menu("more"))).await;
    }
}

/// A system tray that holds one icon, in the corner of the screen.
#[cfg(target_os = "linux")]
mod xtray {
    use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

    use tokio::sync::oneshot;

    type Display = *mut c_void;

    const OVERRIDE_REDIRECT: c_ulong = 1 << 9;
    const CLIENT_MESSAGE: c_int = 33;
    const REQUEST_DOCK: c_ulong = 0;

    /// Tells when an icon is in.
    pub fn start() -> oneshot::Receiver<()> {
        let (docked, wait) = oneshot::channel();
        let (ready, up) = std::sync::mpsc::channel();
        // SAFETY: the thread has the connection for itself.
        std::thread::spawn(move || unsafe { run(&ready, docked) });
        up.recv().expect("the tray runs");
        wait
    }

    unsafe fn run(ready: &std::sync::mpsc::Sender<()>, docked: oneshot::Sender<()>) {
        // SAFETY: the signatures are those of Xlib.h, and the structures have
        // the sizes of a system with 64 bits.
        unsafe {
            let x = libloading::Library::new("libX11.so.6").expect("libX11");
            macro_rules! x {
                ($name:literal, fn($($a:ty),* $(,)?) $(-> $r:ty)?) => {
                    x.get::<unsafe extern "C" fn($($a),*) $(-> $r)?>($name).expect("a function")
                };
            }
            let open = x!(b"XOpenDisplay\0", fn(*const c_char) -> Display);
            let root = x!(b"XDefaultRootWindow\0", fn(Display) -> c_ulong);
            let atom = x!(
                b"XInternAtom\0",
                fn(Display, *const c_char, c_int) -> c_ulong
            );
            let create = x!(
                b"XCreateWindow\0",
                fn(
                    Display,
                    c_ulong,
                    c_int,
                    c_int,
                    c_uint,
                    c_uint,
                    c_uint,
                    c_int,
                    c_uint,
                    *mut c_void,
                    c_ulong,
                    *const c_ulong,
                ) -> c_ulong
            );
            let map = x!(b"XMapRaised\0", fn(Display, c_ulong) -> c_int);
            let own = x!(
                b"XSetSelectionOwner\0",
                fn(Display, c_ulong, c_ulong, c_ulong) -> c_int
            );
            let reparent = x!(
                b"XReparentWindow\0",
                fn(Display, c_ulong, c_ulong, c_int, c_int) -> c_int
            );
            let sync = x!(b"XSync\0", fn(Display, c_int) -> c_int);
            let next = x!(b"XNextEvent\0", fn(Display, *mut c_ulong) -> c_int);

            let d = open(std::ptr::null());
            assert!(!d.is_null(), "a display");
            // XSetWindowAttributes: only override_redirect.
            let mut attributes = [0; 15];
            attributes[11] = 1;
            let tray = create(
                d,
                root(d),
                0,
                0,
                32,
                32,
                0,
                0,
                1,
                std::ptr::null_mut(),
                OVERRIDE_REDIRECT,
                attributes.as_ptr(),
            );
            map(d, tray);
            own(d, atom(d, c"_NET_SYSTEM_TRAY_S0".as_ptr(), 0), tray, 0);
            sync(d, 0);
            ready.send(()).expect("somebody waits");
            let opcode = atom(d, c"_NET_SYSTEM_TRAY_OPCODE".as_ptr(), 0);
            let mut docked = Some(docked);
            loop {
                let mut event = [0; 24];
                next(d, event.as_mut_ptr());
                // XClientMessageEvent: the type, the kind of message, and from
                // the seventh word on its data.
                if event[0] as c_int != CLIENT_MESSAGE
                    || event[5] != opcode
                    || event[8] != REQUEST_DOCK
                {
                    continue;
                }
                reparent(d, event[9], tray, 0, 0);
                map(d, event[9]);
                sync(d, 0);
                if let Some(docked) = docked.take() {
                    let _ = docked.send(());
                }
            }
        }
    }
}
