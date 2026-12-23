//! The windows on X11.
//!
//! `winit` opens the windows and reads their input. A second connection, with a
//! thread that waits on it, moves and sizes windows, tells of their state and
//! shows the surfaces, which work while the loop of `winit` is held up by a page
//! that shows a dialog.

mod access;
mod clipboard;
mod drag;
mod fallback;
mod files;
mod inbox;
mod server;
mod window;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use krate_native_platform::chrome::Feature;
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog};
use krate_native_platform::layout::Rect;
use krate_native_platform::screen::Display;
use krate_native_platform::{Error, Options, Result, WindowRef, probe as report};
use krate_native_renderer::window::{
    App, Loop, OsWindow, Surface, SurfaceKind, Toolkit, Waker, WindowEvent, WindowSpec,
};
use winit::application::ApplicationHandler;
use winit::event::StartCause;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use self::clipboard::Clipboard;
use self::drag::Drags;
use self::files::Files;
use self::inbox::{Inbox, Told};
use self::server::Server;
use self::window::SoftWindow;

scoped_tls::scoped_thread_local! {
    /// The loop while it runs: only it opens windows.
    static LOOP: ActiveEventLoop
}

pub fn probe() -> report::Display {
    match x11rb::connect(None) {
        Ok(_) => report::Display {
            available: true,
            detail: "X11".into(),
        },
        Err(e) => report::Display {
            available: false,
            detail: e.to_string(),
        },
    }
}

pub fn start(options: &Options) -> Result<Box<dyn Loop>> {
    let failed =
        |e: String| Error::failed(format!("the native renderer needs an X11 display: {e}"));
    let display = probe();
    if !display.available {
        return Err(failed(display.detail));
    }
    let events = EventLoop::<()>::with_user_event();
    let events = { events }.build().map_err(|e| failed(e.to_string()))?;
    // Every app has the same executable.
    accesskit_atspi_common::set_app_name(options.app_id.clone());
    let inbox = Arc::new(Inbox::new(events.create_proxy()));
    let server = Server::connect(inbox.clone()).map_err(failed)?;
    let clipboard = Clipboard::connect("CLIPBOARD").map_err(failed)?;
    let drags = Drags::connect(inbox.clone()).map_err(failed)?;
    let kit = Rc::new(Kit {
        app_id: options.app_id.clone(),
        inbox,
        server,
        clipboard,
        drags,
        files: Files::new(options),
        windows: RefCell::default(),
        scale: Cell::new(1.0),
        ended: Cell::new(false),
    });
    Ok(Box::new(SoftLoop { events, kit }))
}

struct Kit {
    app_id: String,
    inbox: Arc<Inbox>,
    server: Arc<Server>,
    clipboard: Clipboard,
    drags: Arc<Drags>,
    files: Files,
    /// Those that are open. The renderer owns them.
    windows: RefCell<HashMap<WindowId, (WindowRef, Weak<SoftWindow>)>>,
    /// That of the last window.
    scale: Cell<f64>,
    ended: Cell<bool>,
}

impl Kit {
    fn windows(&self) -> Vec<(WindowRef, Rc<SoftWindow>)> {
        let mut all = self.windows.borrow_mut();
        all.retain(|_, (_, w)| w.strong_count() > 0);
        all.values()
            .filter_map(|(id, w)| Some((*id, w.upgrade()?)))
            .collect()
    }

    /// A window hears what the renderer is about to.
    fn hears(&self, id: WindowRef, event: &WindowEvent) {
        if let WindowEvent::Visible(_) | WindowEvent::Access(_) = event {
            let windows = self.windows();
            if let Some((_, window)) = windows.iter().find(|(w, _)| *w == id) {
                window.hears(event);
            }
        }
    }
}

impl Toolkit for Kit {
    fn waker(&self) -> Waker {
        let inbox = self.inbox.clone();
        Arc::new(move || inbox.wake())
    }

    fn open(&self, id: WindowRef, spec: &WindowSpec<'_>) -> Result<Rc<dyn OsWindow>> {
        if !LOOP.is_set() {
            return Err(Error::failed("the event loop does not run yet"));
        }
        let window = LOOP
            .with(|on| SoftWindow::open(on, (&self.server, &self.drags), &self.inbox, &self.app_id, id, spec))?;
        let window = Rc::new(window);
        self.scale.set(window.scale());
        let key = window.key();
        self.windows
            .borrow_mut()
            .insert(key, (id, Rc::downgrade(&window)));
        Ok(window)
    }

    fn surface(
        &self,
        kind: SurfaceKind,
        owner: Option<&dyn OsWindow>,
        at: Rect,
        title: &str,
    ) -> Option<Rc<dyn Surface>> {
        let owner = owner.map_or(0, OsWindow::handle);
        let owner = u32::try_from(owner).unwrap_or(0);
        let surface = self.server.surface(kind, owner, at, title)?;
        Some(Rc::new(surface))
    }

    fn wait(&self, app: &dyn App, limit: Duration) {
        for told in self.inbox.urgent(limit) {
            match told {
                Told::Surface(surface, event) => app.surface(surface, event),
                Told::Window(id, event) => {
                    self.hears(id, &event);
                    app.window(id, event);
                }
                Told::Displays => {}
            }
        }
    }

    fn displays(&self) -> Result<Vec<Display>> {
        let list = self.server.monitors();
        if list.is_empty() {
            return Err(Error::Unsupported("the list of displays".into()));
        }
        let scale = self.scale.get();
        let logical = |r: Rect| {
            let n = |v: i32| (f64::from(v) / scale).round() as i32;
            Rect::new(n(r.x), n(r.y), n(r.width), n(r.height))
        };
        let display = |m: server::Monitor| Display {
            id: m.name.clone(),
            name: m.name,
            scale,
            primary: m.primary,
            refresh_hz: m.refresh_hz,
            ..Display::placed(logical(m.bounds), logical(m.work))
        };
        Ok(list.into_iter().map(display).collect())
    }

    fn work_area(&self, x: i32, y: i32) -> Rect {
        let list = self.server.monitors();
        let on = |m: &&server::Monitor| {
            let r = m.bounds;
            x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height
        };
        let found = list.iter().find(on).or(list.first());
        found.map_or(Rect::new(0, 0, 1280, 800), |m| m.work)
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        self.server.pointer()
    }

    fn features(&self) -> Vec<Feature> {
        vec![Feature::TitleBar, Feature::Drag, Feature::Resize]
    }

    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        self.clipboard.read(format)
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        self.clipboard.formats()
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        self.clipboard.write(entries)
    }

    fn can_choose_files(&self) -> Result<()> {
        self.files.available()
    }

    fn choose_files(
        &self,
        parent: Option<&dyn OsWindow>,
        dialog: &FileDialog,
        answer: Answer<Chosen>,
    ) {
        let parent = parent.map_or(0, OsWindow::handle);
        self.files.choose(parent, dialog.clone(), answer);
    }

    fn quit(&self) {
        self.ended.set(true);
        self.inbox.wake();
    }
}

struct SoftLoop {
    events: EventLoop<()>,
    kit: Rc<Kit>,
}

impl Loop for SoftLoop {
    fn toolkit(&self) -> Rc<dyn Toolkit> {
        self.kit.clone()
    }

    fn run(self: Box<Self>, app: Rc<dyn App>) -> Result<()> {
        let mut running = Running { app, kit: self.kit };
        let ran = self.events.run_app(&mut running);
        ran.map_err(|e| Error::failed(format!("the event loop: {e}")))
    }
}

struct Running {
    app: Rc<dyn App>,
    kit: Rc<Kit>,
}

impl Running {
    /// The events of the second connection, in their order.
    fn told(&self) {
        while let Some(told) = self.kit.inbox.next() {
            match told {
                Told::Window(id, event) => {
                    self.kit.hears(id, &event);
                    self.app.window(id, event);
                }
                Told::Surface(id, event) => self.app.surface(id, event),
                Told::Displays => self.app.displays_changed(),
            }
        }
    }

    /// Draws the windows whose time has come. The result is when the next one
    /// wants to be drawn.
    fn draw(&self) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        for (id, window) in self.kit.windows() {
            let Some(at) = window.wants_paint() else {
                continue;
            };
            if at <= Instant::now() {
                window.painted();
                self.app.window(id, WindowEvent::Paint);
            }
            if let Some(at) = window.wants_paint() {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        next
    }
}

impl ApplicationHandler<()> for Running {
    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {}

    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, _: &ActiveEventLoop, (): ()) {}

    fn window_event(
        &mut self,
        on: &ActiveEventLoop,
        key: WindowId,
        event: winit::event::WindowEvent,
    ) {
        let found = self.kit.windows.borrow().get(&key).cloned();
        let Some((id, window)) = found.and_then(|(id, w)| Some((id, w.upgrade()?))) else {
            return;
        };
        LOOP.set(on, || {
            if let Some(event) = window.translate(event) {
                if event == WindowEvent::Resized {
                    self.kit.scale.set(window.scale());
                }
                self.app.window(id, event);
            }
        });
    }

    fn about_to_wait(&mut self, on: &ActiveEventLoop) {
        let next = LOOP.set(on, || {
            self.told();
            for (id, window) in self.kit.windows() {
                let waited = [window.take_ended(), window.take_dead()];
                for event in waited.into_iter().flatten() {
                    self.app.window(id, event);
                }
                if let Some(paths) = window.take_dropped() {
                    // winit gives no position, and the window saw no motion during
                    // the drag: the drop is where the pointer is now.
                    let at = self.kit.server.pointer().zip(window.origin());
                    let at = at.map(|((x, y), (ox, oy))| (f64::from(x - ox), f64::from(y - oy)));
                    self.app.window(id, WindowEvent::Drop { paths, at });
                }
            }
            let due = self.app.turn();
            let paint = self.draw();
            match (due, paint) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        });
        if self.kit.ended.get() {
            on.exit();
        }
        on.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}
