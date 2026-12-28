//! A connection to the X server besides that of `winit`: it moves and sizes
//! windows, tells of their state, and shows surfaces. A thread waits for its
//! events.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use krate_doc::{Image, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};
use krate_native_platform::layout::Rect;
use krate_native_platform::{WindowCommand, WindowRef, WindowState};
use krate_native_renderer::window::{Surface, SurfaceEvent, SurfaceKind, WindowEvent};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureWindowAux,
    ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, FOCUS_IN_EVENT, GrabMode,
    GrabStatus, ImageFormat, InputFocus, MapState, NotifyDetail, NotifyMode, PropMode, StackMode,
    UNMAP_NOTIFY_EVENT, UnmapNotifyEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::inbox::{Inbox, Told};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_NAME,
        _NET_ACTIVE_WINDOW,
        _NET_FRAME_EXTENTS,
        _NET_SUPPORTING_WM_CHECK,
        _NET_WORKAREA,
        _MOTIF_WM_HINTS,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_POPUP_MENU,
        _NET_WM_WINDOW_TYPE_DROPDOWN_MENU,
        _NET_WM_WINDOW_TYPE_COMBO,
        _NET_WM_WINDOW_TYPE_TOOLTIP,
        _NET_WM_WINDOW_TYPE_DIALOG,
        _NET_WM_STATE_MODAL,
        _NET_WM_STATE_SKIP_TASKBAR,
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        WM_CHANGE_STATE,
        WM_STATE,
        UTF8_STRING,
    }
}

/// What the window manager says about a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct States {
    maximized: bool,
    minimized: bool,
    fullscreen: bool,
    always_on_top: bool,
    visible: bool,
}

/// Rectangles in pixels of the device.
#[derive(Clone, Debug)]
pub struct Monitor {
    pub name: String,
    pub bounds: Rect,
    /// The part docks and panels leave free.
    pub work: Rect,
    pub primary: bool,
    /// 0 when it is not known.
    pub refresh_hz: f64,
}

struct Watched {
    window: WindowRef,
    scale: f64,
    seen: bool,
    focused: bool,
    resizable: bool,
    /// The size a window that cannot be resized is held at.
    fixed: (u32, u32),
}

pub struct Server {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    inbox: Arc<Inbox>,
    watched: Mutex<HashMap<Window, Watched>>,
    /// Menus, lists and dialogs.
    surfaces: Mutex<HashSet<Window>>,
    /// That of the root window, which the surfaces share.
    depth: u8,
    /// The first keycode, keysyms for each keycode, and the keysyms.
    keys: Mutex<Option<(u8, u8, Vec<u32>)>>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

fn px(v: i32, scale: f64) -> u32 {
    (f64::from(v) * scale).round().max(1.0) as u32
}

impl Server {
    pub fn connect(inbox: Arc<Inbox>) -> Result<Arc<Self>, String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let (conn, screen) = x11rb::connect(None).map_err(|e| text(&e))?;
        let screen = conn.setup().roots.get(screen).ok_or("it has no screen")?;
        let (root, depth) = (screen.root, screen.root_depth);
        let atoms = Atoms::new(&conn).map_err(|e| text(&e))?;
        let atoms = atoms.reply().map_err(|e| text(&e))?;
        let server = Arc::new(Self {
            conn,
            root,
            atoms,
            inbox,
            watched: Mutex::default(),
            surfaces: Mutex::default(),
            depth,
            keys: Mutex::default(),
        });
        let changes = randr::NotifyMask::SCREEN_CHANGE;
        let _ = server.conn.randr_select_input(root, changes);
        let _ = server.conn.flush();
        let watcher = server.clone();
        std::thread::Builder::new()
            .name("krate-x11".into())
            .spawn(move || watcher.watch())
            .map_err(|e| text(&e))?;
        Ok(server)
    }

    fn has_manager(&self) -> bool {
        self.property32(self.root, self.atoms._NET_SUPPORTING_WM_CHECK)
            .is_some_and(|v| !v.is_empty())
    }

    fn property32(&self, window: Window, property: u32) -> Option<Vec<u32>> {
        let reply = self
            .conn
            .get_property(false, window, property, AtomEnum::ANY, 0, 1024)
            .ok()?
            .reply()
            .ok()?;
        let values: Vec<u32> = reply.value32()?.collect();
        Some(values)
    }

    /// Whether the window manager has the window: mapped, or minimized.
    fn managed(&self, window: Window) -> bool {
        self.has_manager()
            && (self.mapped(window)
                || self
                    .property32(window, self.atoms.WM_STATE)
                    .is_some_and(|v| v.first().is_some_and(|s| *s != 0)))
    }

    fn mapped(&self, window: Window) -> bool {
        self.conn
            .get_window_attributes(window)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|a| a.map_state != MapState::UNMAPPED)
    }

    fn to_root(&self, window: Window, kind: u32, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, window, kind, data);
        let _ = self.conn.send_event(
            false,
            self.root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        );
    }

    /// Adds or removes window manager states. A mapped window asks the
    /// window manager; a withdrawn one carries them in its property.
    fn net_state(&self, window: Window, add: bool, first: u32, second: u32) {
        if self.managed(window) {
            self.to_root(
                window,
                self.atoms._NET_WM_STATE,
                [add as u32, first, second, 1, 0],
            );
            return;
        }
        let mut states = self
            .property32(window, self.atoms._NET_WM_STATE)
            .unwrap_or_default();
        states.retain(|a| *a != first && *a != second);
        if add {
            states.push(first);
            if second != 0 {
                states.push(second);
            }
        }
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms._NET_WM_STATE,
            AtomEnum::ATOM,
            &states,
        );
    }

    /// Holds a window that cannot be resized at its size.
    fn write_hints(&self, window: Window) {
        let fixed = {
            let watched = lock(&self.watched);
            let Some(w) = watched.get(&window).filter(|w| !w.resizable) else {
                return;
            };
            (w.fixed.0.cast_signed(), w.fixed.1.cast_signed())
        };
        let hints = WmSizeHints::get_normal_hints(&self.conn, window);
        let hints = hints.ok().and_then(|c| c.reply().ok()).flatten();
        let mut hints = hints.unwrap_or_default();
        hints.min_size = Some(fixed);
        hints.max_size = Some(fixed);
        let _ = hints.set_normal_hints(&self.conn, window);
    }

    fn states(&self, window: Window) -> States {
        let a = &self.atoms;
        let states = self.property32(window, a._NET_WM_STATE).unwrap_or_default();
        let has = |atom: u32| states.contains(&atom);
        let iconic = self
            .property32(window, a.WM_STATE)
            .is_some_and(|v| v.first() == Some(&3));
        States {
            maximized: has(a._NET_WM_STATE_MAXIMIZED_VERT) && has(a._NET_WM_STATE_MAXIMIZED_HORZ),
            minimized: has(a._NET_WM_STATE_HIDDEN) || iconic,
            fullscreen: has(a._NET_WM_STATE_FULLSCREEN),
            always_on_top: has(a._NET_WM_STATE_ABOVE),
            visible: self.mapped(window) && !iconic,
        }
    }

    /// The frame the window manager put around a window: left, right, top and
    /// bottom.
    fn extents(&self, window: Window) -> [i32; 4] {
        let found = self.property32(window, self.atoms._NET_FRAME_EXTENTS);
        let found = found.and_then(|v| <[u32; 4]>::try_from(v).ok());
        found.unwrap_or_default().map(u32::cast_signed)
    }

    pub fn state(&self, window: Window, scale: f64) -> WindowState {
        let states = self.states(window);
        let outer = self.outer(window, scale);
        let size = self.origin(window).map_or((0, 0), |(_, size)| size);
        let logical = |v: u32| (f64::from(v) / scale).round() as i32;
        WindowState {
            x: outer.x,
            y: outer.y,
            width: logical(size.0),
            height: logical(size.1),
            maximized: states.maximized,
            minimized: states.minimized,
            fullscreen: states.fullscreen,
            always_on_top: states.always_on_top,
            // The renderer knows it.
            decorated: true,
            visible: states.visible,
            focused: lock(&self.watched).get(&window).is_some_and(|w| w.focused),
            title: self.title(window),
        }
    }

    /// The window with its frame, in pixels of a page.
    pub fn outer(&self, window: Window, scale: f64) -> Rect {
        let Some(((x, y), (w, h))) = self.origin(window) else {
            return Rect::default();
        };
        let [left, right, top, bottom] = self.extents(window);
        let n = |v: i32| (f64::from(v) / scale).round() as i32;
        let width = w.cast_signed() + left + right;
        let height = h.cast_signed() + top + bottom;
        Rect::new(n(x - left), n(y - top), n(width), n(height))
    }

    fn title(&self, window: Window) -> String {
        self.conn
            .get_property(
                false,
                window,
                self.atoms._NET_WM_NAME,
                AtomEnum::ANY,
                0,
                4096,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            .unwrap_or_default()
    }

    pub fn command(&self, window: Window, command: &WindowCommand) {
        use WindowCommand as C;
        let a = &self.atoms;
        let scale = lock(&self.watched).get(&window).map_or(1.0, |w| w.scale);
        match command {
            C::SetTitle(title) => {
                let text = title.as_bytes();
                for (name, kind) in [
                    (a._NET_WM_NAME, a.UTF8_STRING),
                    (AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()),
                ] {
                    let replace = PropMode::REPLACE;
                    let _ = self
                        .conn
                        .change_property8(replace, window, name, kind, text);
                }
            }
            C::SetSize(width, height) => {
                let size = (px(*width, scale), px(*height, scale));
                if let Some(w) = lock(&self.watched).get_mut(&window) {
                    w.fixed = size;
                }
                self.write_hints(window);
                let change = ConfigureWindowAux::new().width(size.0).height(size.1);
                let _ = self.conn.configure_window(window, &change);
            }
            C::SetPosition(x, y) => {
                let at = |v: i32| (f64::from(v) * scale).round() as i32;
                let change = ConfigureWindowAux::new().x(at(*x)).y(at(*y));
                let _ = self.conn.configure_window(window, &change);
            }
            C::SetFullscreen(on) => self.net_state(window, *on, a._NET_WM_STATE_FULLSCREEN, 0),
            C::SetAlwaysOnTop(on) => self.net_state(window, *on, a._NET_WM_STATE_ABOVE, 0),
            C::Maximize => self.maximize(window, true),
            C::Minimize => self.to_root(window, a.WM_CHANGE_STATE, [3, 0, 0, 0, 0]),
            C::Restore => {
                if self.states(window).minimized {
                    // Mapping a minimized window brings it back; so does
                    // activating it, for a window manager that keeps minimized
                    // windows mapped.
                    let _ = self.conn.map_window(window);
                    self.to_root(window, a._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
                }
                self.net_state(window, false, a._NET_WM_STATE_FULLSCREEN, 0);
                self.maximize(window, false);
            }
            C::Focus => {
                let _ = self.conn.map_window(window);
                if self.has_manager() {
                    // Source 2 is a pager: what an application asks for itself
                    // may be refused as focus stealing.
                    self.to_root(window, a._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
                } else {
                    let _ = self.conn.set_input_focus(
                        InputFocus::POINTER_ROOT,
                        window,
                        x11rb::CURRENT_TIME,
                    );
                }
            }
            C::Show => {
                let _ = self.conn.map_window(window);
            }
            C::Hide => {
                let _ = self.conn.unmap_window(window);
                // What a client sends to withdraw a managed window.
                let event = UnmapNotifyEvent {
                    response_type: UNMAP_NOTIFY_EVENT,
                    sequence: 0,
                    event: self.root,
                    window,
                    from_configure: false,
                };
                let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
                let _ = self.conn.send_event(false, self.root, to, event);
            }
            // The core does these.
            C::Close | C::SetDecorated(_) | C::SetPreventClose(_) | C::Release => {}
        }
        let _ = self.conn.flush();
    }

    fn maximize(&self, window: Window, on: bool) {
        let a = &self.atoms;
        let (vertical, horizontal) = (
            a._NET_WM_STATE_MAXIMIZED_VERT,
            a._NET_WM_STATE_MAXIMIZED_HORZ,
        );
        self.net_state(window, on, vertical, horizontal);
    }

    pub fn set_decorated(&self, window: Window, on: bool) {
        let hints = self.atoms._MOTIF_WM_HINTS;
        let value = [2, 0, u32::from(on), 0, 0];
        let _ = self
            .conn
            .change_property32(PropMode::REPLACE, window, hints, hints, &value);
        let _ = self.conn.flush();
    }

    fn tell(&self, window: WindowRef, event: WindowEvent) {
        self.inbox.tell(Told::Window(window, event));
    }

    fn watch(&self) {
        while let Ok(event) = self.conn.wait_for_event() {
            if self.surface_event(&event) {
                continue;
            }
            match event {
                Event::MapNotify(e) => self.state_changed(e.window),
                Event::UnmapNotify(e) => self.state_changed(e.window),
                Event::PropertyNotify(e)
                    if e.atom == self.atoms._NET_WM_STATE || e.atom == self.atoms.WM_STATE =>
                {
                    self.state_changed(e.window);
                }
                Event::FocusIn(e) | Event::FocusOut(e) => {
                    // A menu grabs the keyboard, which is no change for the app.
                    if matches!(e.mode, NotifyMode::GRAB | NotifyMode::UNGRAB)
                        || matches!(e.detail, NotifyDetail::POINTER | NotifyDetail::INFERIOR)
                    {
                        continue;
                    }
                    let on = e.response_type & 0x7f == FOCUS_IN_EVENT;
                    let changed = {
                        let mut watched = lock(&self.watched);
                        let w = watched.get_mut(&e.event).filter(|w| w.focused != on);
                        w.map(|w| {
                            w.focused = on;
                            w.window
                        })
                    };
                    if let Some(window) = changed {
                        self.tell(window, WindowEvent::Focus(on));
                    }
                }
                Event::RandrScreenChangeNotify(_) => self.inbox.tell(Told::Displays),
                _ => {}
            }
        }
    }

    fn state_changed(&self, window: Window) {
        if !lock(&self.watched).contains_key(&window) {
            return;
        }
        let states = self.states(window);
        let seen = states.visible && !states.minimized;
        let changed = {
            let mut watched = lock(&self.watched);
            let w = watched.get_mut(&window).filter(|w| w.seen != seen);
            w.map(|w| {
                w.seen = seen;
                w.window
            })
        };
        if let Some(window) = changed {
            self.tell(window, WindowEvent::Visible(seen));
        }
    }

    fn is_surface(&self, window: Window) -> bool {
        lock(&self.surfaces).contains(&window)
    }

    /// Forwards the input of a surface to the run thread. True when the
    /// event was one.
    fn surface_event(&self, event: &Event) -> bool {
        let (window, input) = match event {
            Event::Expose(e) if e.count == 0 => (e.window, SurfaceEvent::Paint),
            Event::Expose(e) => return self.is_surface(e.window),
            Event::MotionNotify(e) => (
                e.event,
                SurfaceEvent::Move(e.root_x as i32, e.root_y as i32),
            ),
            Event::ButtonPress(e) => {
                let at = (e.root_x as i32, e.root_y as i32);
                let input = match e.detail {
                    4 => SurfaceEvent::Wheel(at.0, at.1, -1),
                    5 => SurfaceEvent::Wheel(at.0, at.1, 1),
                    6 | 7 => return self.is_surface(e.event),
                    button => SurfaceEvent::Down(at.0, at.1, button),
                };
                (e.event, input)
            }
            Event::ButtonRelease(e) => {
                if (4..=7).contains(&e.detail) {
                    return self.is_surface(e.event);
                }
                (
                    e.event,
                    SurfaceEvent::Up(e.root_x as i32, e.root_y as i32, e.detail),
                )
            }
            Event::KeyPress(e) => {
                let Some(key) = self.key_name(e.detail, u16::from(e.state)) else {
                    return self.is_surface(e.event);
                };
                let state = u16::from(e.state);
                let mut mods = 0;
                for (bit, m) in [
                    (1u16, MOD_SHIFT),
                    (4, MOD_CTRL),
                    (8, MOD_ALT),
                    (64, MOD_META),
                ] {
                    if state & bit != 0 {
                        mods |= m;
                    }
                }
                (e.event, SurfaceEvent::Key(key, mods))
            }
            Event::KeyRelease(e) => return self.is_surface(e.event),
            Event::LeaveNotify(e) => return self.is_surface(e.event),
            Event::EnterNotify(e) => return self.is_surface(e.event),
            Event::ClientMessage(e)
                if e.type_ == self.atoms.WM_PROTOCOLS
                    && e.data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW =>
            {
                (e.window, SurfaceEvent::Close)
            }
            Event::MappingNotify(_) => {
                *lock(&self.keys) = None;
                return true;
            }
            _ => return false,
        };
        if !self.is_surface(window) {
            return false;
        }
        self.inbox.tell(Told::Surface(window.into(), input));
        true
    }

    /// The DOM name of the key a keycode makes with a modifier state.
    fn key_name(&self, keycode: u8, state: u16) -> Option<String> {
        let mut keys = lock(&self.keys);
        if keys.is_none() {
            let setup = self.conn.setup();
            let (min, max) = (setup.min_keycode, setup.max_keycode);
            let reply = self
                .conn
                .get_keyboard_mapping(min, max - min + 1)
                .ok()?
                .reply()
                .ok()?;
            *keys = Some((min, reply.keysyms_per_keycode, reply.keysyms));
        }
        let (min, per, syms) = keys.as_ref()?;
        let row = (keycode.checked_sub(*min)? as usize) * *per as usize;
        let plain = *syms.get(row)?;
        let shifted = syms.get(row + 1).copied().filter(|s| *s != 0);
        let sym = if state & 1 != 0 {
            shifted.unwrap_or(plain)
        } else {
            plain
        };
        keysym_name(sym)
    }

    /// The monitors, the primary one first. A server without monitor information
    /// has one: its screen.
    pub fn monitors(&self) -> Vec<Monitor> {
        let area = self.property32(self.root, self.atoms._NET_WORKAREA);
        let area = area.filter(|v| v.len() >= 4).map(|v| {
            let v = |i: usize| v[i].cast_signed();
            Rect::new(v(0), v(1), v(2), v(3))
        });
        let work = |b: Rect| {
            let Some(a) = area else { return b };
            let (x0, y0) = (b.x.max(a.x), b.y.max(a.y));
            let x1 = (b.x + b.width).min(a.x + a.width);
            let y1 = (b.y + b.height).min(a.y + a.height);
            if x1 > x0 && y1 > y0 {
                Rect::new(x0, y0, x1 - x0, y1 - y0)
            } else {
                b
            }
        };
        let rates = self.refresh_rates();
        let found = self.conn.randr_get_monitors(self.root, true).ok();
        let found = found.and_then(|c| c.reply().ok());
        let mut list: Vec<Monitor> = found
            .iter()
            .flat_map(|reply| &reply.monitors)
            .enumerate()
            .map(|(n, m)| {
                let name = self.conn.get_atom_name(m.name).ok();
                let name = name.and_then(|c| c.reply().ok());
                let name = name.map(|r| String::from_utf8_lossy(&r.name).into_owned());
                let (w, h) = (m.width.into(), m.height.into());
                let bounds = Rect::new(m.x.into(), m.y.into(), w, h);
                let output = m.outputs.first();
                Monitor {
                    name: name
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("display-{n}")),
                    bounds,
                    work: work(bounds),
                    primary: m.primary,
                    refresh_hz: output.and_then(|o| rates.get(o)).copied().unwrap_or(0.0),
                }
            })
            .collect();
        if list.is_empty()
            && let Some((_, (width, height))) = self.origin(self.root)
        {
            let bounds = Rect::new(0, 0, width.cast_signed(), height.cast_signed());
            list.push(Monitor {
                name: "screen".into(),
                bounds,
                work: work(bounds),
                primary: true,
                refresh_hz: 0.0,
            });
        }
        if !list.iter().any(|m| m.primary)
            && let Some(first) = list.first_mut()
        {
            first.primary = true;
        }
        list.sort_by_key(|m| !m.primary);
        list
    }

    /// How often each output shows a picture, in Hertz.
    fn refresh_rates(&self) -> HashMap<randr::Output, f64> {
        let mut rates = HashMap::new();
        let found = self.conn.randr_get_screen_resources_current(self.root).ok();
        let Some(all) = found.and_then(|c| c.reply().ok()) else {
            return rates;
        };
        for crtc in &all.crtcs {
            let info = self.conn.randr_get_crtc_info(*crtc, all.config_timestamp);
            let Some(info) = info.ok().and_then(|c| c.reply().ok()) else {
                continue;
            };
            let Some(mode) = all.modes.iter().find(|m| m.id == info.mode) else {
                continue;
            };
            let dots = f64::from(mode.htotal) * f64::from(mode.vtotal);
            if dots > 0.0 {
                let rate = f64::from(mode.dot_clock) / dots;
                rates.extend(
                    info.outputs
                        .iter()
                        .map(|o| (*o, (rate * 100.0).round() / 100.0)),
                );
            }
        }
        rates
    }

    /// Watches a window of `winit`.
    pub fn adopt(&self, xid: Window, window: WindowRef, scale: f64, fixed: Option<(u32, u32)>) {
        lock(&self.watched).insert(
            xid,
            Watched {
                window,
                scale,
                seen: false,
                focused: false,
                resizable: fixed.is_none(),
                fixed: fixed.unwrap_or_default(),
            },
        );
        let events =
            EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE;
        let change = ChangeWindowAttributesAux::new().event_mask(events);
        let _ = self.conn.change_window_attributes(xid, &change);
        let _ = self.conn.flush();
    }

    pub fn forget(&self, xid: Window) {
        lock(&self.watched).remove(&xid);
    }

    pub fn set_scale(&self, xid: Window, scale: f64) {
        if let Some(w) = lock(&self.watched).get_mut(&xid) {
            w.scale = scale;
        }
    }

    /// Where the content of a window is on the screen, and its size.
    pub fn origin(&self, xid: Window) -> Option<((i32, i32), (u32, u32))> {
        let size = self.conn.get_geometry(xid).ok()?.reply().ok()?;
        let at = self.conn.translate_coordinates(xid, self.root, 0, 0);
        let at = at.ok()?.reply().ok()?;
        Some((
            (at.dst_x.into(), at.dst_y.into()),
            (size.width.into(), size.height.into()),
        ))
    }

    pub fn pointer(&self) -> Option<(i32, i32)> {
        let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((reply.root_x.into(), reply.root_y.into()))
    }

    /// Opens a surface at a place on the screen. `owner` is 0 without a window.
    pub fn surface(
        self: &Arc<Self>,
        kind: SurfaceKind,
        owner: Window,
        at: Rect,
        title: &str,
    ) -> Option<SoftSurface> {
        let id = self.conn.generate_id().ok()?;
        let dialog = kind == SurfaceKind::Dialog;
        let events = EventMask::EXPOSURE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::KEY_PRESS;
        let how = CreateWindowAux::new()
            .background_pixel(0xffff_ffff)
            .border_pixel(0)
            .override_redirect(u32::from(!dialog))
            .save_under(1)
            .event_mask(events);
        lock(&self.surfaces).insert(id);
        let surface = SoftSurface {
            server: self.clone(),
            id,
        };
        let place = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let size = |v: i32| v.clamp(1, i16::MAX.into()) as u16;
        self.conn
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                id,
                self.root,
                place(at.x),
                place(at.y),
                size(at.width),
                size(at.height),
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &how,
            )
            .ok()?;
        let a = &self.atoms;
        let atom = u32::from(AtomEnum::ATOM);
        let mut properties = vec![(
            a._NET_WM_WINDOW_TYPE,
            atom,
            vec![match kind {
                SurfaceKind::Menu => a._NET_WM_WINDOW_TYPE_POPUP_MENU,
                SurfaceKind::List => a._NET_WM_WINDOW_TYPE_COMBO,
                SurfaceKind::Dialog => a._NET_WM_WINDOW_TYPE_DIALOG,
                SurfaceKind::Tip => a._NET_WM_WINDOW_TYPE_TOOLTIP,
            }],
        )];
        if owner != 0 {
            let transient = AtomEnum::WM_TRANSIENT_FOR.into();
            properties.push((transient, AtomEnum::WINDOW.into(), vec![owner]));
        }
        if dialog {
            let states = vec![a._NET_WM_STATE_MODAL, a._NET_WM_STATE_SKIP_TASKBAR];
            properties.push((a._NET_WM_STATE, atom, states));
            properties.push((a.WM_PROTOCOLS, atom, vec![a.WM_DELETE_WINDOW]));
        }
        for (name, kind, values) in properties {
            let replace = PropMode::REPLACE;
            let _ = self
                .conn
                .change_property32(replace, id, name, kind, &values);
        }
        if dialog {
            self.command(id, &WindowCommand::SetTitle(title.to_owned()));
            // It has one size and is placed where it was put.
            let size = Some((at.width, at.height));
            let hints = WmSizeHints {
                position: Some((WmSizeHintsSpecification::ProgramSpecified, at.x, at.y)),
                min_size: size,
                max_size: size,
                ..WmSizeHints::default()
            };
            let _ = hints.set_normal_hints(&self.conn, id);
        }
        let _ = self.conn.map_window(id);
        let above = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        let _ = self.conn.configure_window(id, &above);
        let _ = self.conn.flush();
        Some(surface)
    }
}

/// The DOM key name of an X keysym: the keys a menu, a list or a dialog
/// takes, and characters.
fn keysym_name(sym: u32) -> Option<String> {
    let named = match sym {
        0xff51 | 0xff96 => "ArrowLeft",
        0xff52 | 0xff97 => "ArrowUp",
        0xff53 | 0xff98 => "ArrowRight",
        0xff54 | 0xff99 => "ArrowDown",
        0xff0d | 0xff8d => "Enter",
        0xff1b => "Escape",
        0xff50 | 0xff95 => "Home",
        0xff57 | 0xff9c => "End",
        0xff55 | 0xff9a => "PageUp",
        0xff56 | 0xff9b => "PageDown",
        0xff09 | 0xfe20 => "Tab",
        0xff08 => "Backspace",
        0xffff => "Delete",
        0xffbe..=0xffc9 => return Some(format!("F{}", sym - 0xffbe + 1)),
        0x20 => " ",
        0x21..=0x7e | 0xa0..=0xff => return char::from_u32(sym).map(String::from),
        0x0100_0000..=0x0110_ffff => return char::from_u32(sym - 0x0100_0000).map(String::from),
        _ => return None,
    };
    Some(named.to_string())
}

/// A window of the renderer itself: a menu, a list or a dialog.
pub struct SoftSurface {
    server: Arc<Server>,
    id: Window,
}

impl Drop for SoftSurface {
    fn drop(&mut self) {
        lock(&self.server.surfaces).remove(&self.id);
        let _ = self.server.conn.destroy_window(self.id);
        let _ = self.server.conn.flush();
    }
}

impl Surface for SoftSurface {
    fn id(&self) -> u64 {
        self.id.into()
    }

    fn put(&self, image: &Image) {
        let (conn, depth) = (&self.server.conn, self.server.depth);
        let row = image.width as usize * 4;
        // Only true colors with four bytes for a pixel are written.
        if row == 0 || image.rgba.len() < row * image.height as usize || !matches!(depth, 24 | 32) {
            return;
        }
        let Ok(gc) = conn.generate_id() else { return };
        if conn.create_gc(gc, self.id, &CreateGCAux::new()).is_err() {
            return;
        }
        // Those of the server are blue, green, red and one that does not count.
        let pixels = image.rgba.as_chunks::<4>().0;
        let pixels: Vec<u8> = pixels
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], 255])
            .collect();
        // In strips a request can carry.
        let most = conn.maximum_request_bytes().saturating_sub(64).max(4096);
        let mut y = 0;
        for strip in pixels.chunks((most / row).max(1) * row) {
            let rows = (strip.len() / row) as u16;
            let _ = conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.id,
                gc,
                image.width as u16,
                rows,
                0,
                y,
                0,
                depth,
                strip,
            );
            y += rows.cast_signed();
        }
        let _ = conn.free_gc(gc);
        let _ = conn.flush();
    }

    fn origin(&self) -> Option<(i32, i32)> {
        self.server.origin(self.id).map(|(at, _)| at)
    }

    fn grab(&self) -> bool {
        let conn = &self.server.conn;
        let (mode, now) = (GrabMode::ASYNC, x11rb::CURRENT_TIME);
        let events =
            EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
        let (none, id) = (x11rb::NONE, self.id);
        let pointer = conn.grab_pointer(false, id, events, mode, mode, none, none, now);
        let pointer = pointer.ok().and_then(|c| c.reply().ok());
        if pointer.is_none_or(|r| r.status != GrabStatus::SUCCESS) {
            return false;
        }
        let keyboard = conn.grab_keyboard(false, id, now, mode, mode);
        let keyboard = keyboard.ok().and_then(|c| c.reply().ok());
        let taken = keyboard.is_some_and(|r| r.status == GrabStatus::SUCCESS);
        if !taken {
            let _ = conn.ungrab_pointer(now);
            let _ = conn.flush();
        }
        taken
    }

    fn ungrab(&self) {
        let conn = &self.server.conn;
        let _ = conn.ungrab_pointer(x11rb::CURRENT_TIME);
        let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
        let _ = conn.flush();
    }

    fn focus(&self) {
        let conn = &self.server.conn;
        let _ = conn.set_input_focus(InputFocus::PARENT, self.id, x11rb::CURRENT_TIME);
        let _ = conn.flush();
    }
}
