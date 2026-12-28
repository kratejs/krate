//! Dragging between this app and other programs: version 5 of XDND.
//!
//! `winit` knows only files that come in. The windows name another window of ours as
//! their proxy, so that everything about drags comes to the connection here, whose
//! thread waits for it. What is dragged is the selection `XdndSelection`, served and
//! read like the clipboard.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use krate_doc::editing::transfer::{Allowed, Effect};
use krate_doc::{Image, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};
use krate_native_platform::WindowRef;
use krate_native_platform::clipboard::Entry;
use krate_native_renderer::window::{DragSource, Mods, WindowEvent};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ClipOrdering, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, EventMask, ImageFormat, KeyButMask, PropMode, StackMode, Window,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::clipboard::{Clipboard, format_of, targets};
use super::inbox::{Inbox, Told};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware,
        XdndProxy,
        XdndEnter,
        XdndPosition,
        XdndStatus,
        XdndLeave,
        XdndDrop,
        XdndFinished,
        XdndTypeList,
        XdndActionList,
        XdndActionCopy,
        XdndActionMove,
        XdndActionLink,
        XdndActionAsk,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DND,
        _NET_WM_WINDOW_OPACITY,
    }
}

const VERSION: u32 = 5;
/// How long the program that got a drop may take to say that it has it.
const PATIENCE: Duration = Duration::from_secs(5);
/// Formats that are read of a drop. Others are the business of the programs that know them.
const READ: [&str; 6] = [
    "text/uri-list",
    "text/html",
    "text/plain",
    "image/png",
    "image/jpeg",
    "image/gif",
];

/// What another program drags over a window of ours.
#[derive(Default)]
struct Coming {
    source: Window,
    types: Vec<String>,
    allowed: Allowed,
    /// The window it is over, and where.
    over: Window,
    at: (f64, f64),
    mods: Mods,
    /// It was dropped: the next answer is the last.
    dropped: bool,
    /// It waits for an answer.
    asks: bool,
}

/// What a page drags.
struct Going {
    /// The window it began in.
    from: Window,
    allowed: Allowed,
    image: Option<(Window, (i32, i32))>,
    target: Option<Target>,
    dropped: Option<Instant>,
}

/// The window of another program that is under the pointer.
struct Target {
    window: Window,
    /// The one its messages go to.
    to: Window,
    version: u32,
    /// It has not answered the last position yet.
    waits: bool,
    /// A newer one, for when it has.
    next: Option<(i32, i32, Mods)>,
    effect: Effect,
}

#[derive(Default)]
struct State {
    windows: HashMap<Window, WindowRef>,
    coming: Option<Coming>,
    going: Option<Going>,
}

pub struct Drags {
    conn: RustConnection,
    root: Window,
    depth: u8,
    atoms: Atoms,
    /// The proxy of our windows, and the source of our drags.
    window: Window,
    data: Clipboard,
    inbox: Arc<Inbox>,
    state: Mutex<State>,
}

fn mods_of(mask: KeyButMask) -> Mods {
    [
        (KeyButMask::SHIFT, MOD_SHIFT),
        (KeyButMask::CONTROL, MOD_CTRL),
        (KeyButMask::MOD1, MOD_ALT),
        (KeyButMask::MOD4, MOD_META),
    ]
    .iter()
    .filter(|(bit, _)| mask.contains(*bit))
    .map(|(_, bit)| bit)
    .sum()
}

impl Drags {
    pub fn connect(inbox: Arc<Inbox>) -> Result<Arc<Self>, String> {
        let failed = |e: &dyn std::fmt::Display| e.to_string();
        let (conn, screen) = x11rb::connect(None).map_err(|e| failed(&e))?;
        let screen = conn.setup().roots.get(screen).ok_or("no screen")?;
        let (root, depth) = (screen.root, screen.root_depth);
        let atoms = Atoms::new(&conn).map_err(|e| failed(&e))?;
        let atoms = atoms.reply().map_err(|e| failed(&e))?;
        let window = conn.generate_id().map_err(|e| failed(&e))?;
        let (kind, none) = (WindowClass::INPUT_ONLY, CreateWindowAux::new());
        conn.create_window(0, window, root, -1, -1, 1, 1, 0, kind, 0, &none)
            .map_err(|e| failed(&e))?;
        let this = Arc::new(Self {
            root,
            depth,
            atoms,
            window,
            data: Clipboard::connect("XdndSelection")?,
            inbox,
            state: Mutex::default(),
            conn,
        });
        // A proxy names itself, which shows that it is still there.
        this.set(window, atoms.XdndProxy, AtomEnum::WINDOW.into(), &[window]);
        this.set(window, atoms.XdndAware, AtomEnum::ATOM.into(), &[VERSION]);
        let _ = this.conn.flush();
        let serving = this.clone();
        std::thread::Builder::new()
            .name("krate-drags".into())
            .spawn(move || serving.serve())
            .map_err(|e| failed(&e))?;
        Ok(this)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, window: Window, name: Atom, kind: Atom, values: &[u32]) {
        let replace = PropMode::REPLACE;
        let _ = self
            .conn
            .change_property32(replace, window, name, kind, values);
    }

    fn values(&self, window: Window, name: Atom) -> Vec<u32> {
        let asked = self
            .conn
            .get_property(false, window, name, AtomEnum::ANY, 0, 1024);
        let reply = asked.ok().and_then(|c| c.reply().ok());
        reply
            .and_then(|r| Some(r.value32()?.collect()))
            .unwrap_or_default()
    }

    fn send(&self, to: Window, window: Window, kind: Atom, data: [u32; 5]) {
        let message = ClientMessageEvent::new(32, window, kind, data);
        let _ = self
            .conn
            .send_event(false, to, EventMask::NO_EVENT, message);
        let _ = self.conn.flush();
    }

    fn atom(&self, name: &str) -> Atom {
        let asked = self.conn.intern_atom(false, name.as_bytes());
        asked
            .ok()
            .and_then(|c| c.reply().ok())
            .map_or(x11rb::NONE, |r| r.atom)
    }

    fn name(&self, atom: Atom) -> String {
        let asked = self.conn.get_atom_name(atom);
        let name = asked.ok().and_then(|c| c.reply().ok()).map(|r| r.name);
        String::from_utf8_lossy(&name.unwrap_or_default()).into_owned()
    }

    fn effect_of(&self, action: Atom) -> Effect {
        let a = &self.atoms;
        match action {
            x if x == a.XdndActionCopy || x == a.XdndActionAsk => Effect::Copy,
            x if x == a.XdndActionMove => Effect::Move,
            x if x == a.XdndActionLink => Effect::Link,
            _ => Effect::None,
        }
    }

    fn action_of(&self, effect: Effect) -> Atom {
        match effect {
            Effect::None => x11rb::NONE,
            Effect::Copy => self.atoms.XdndActionCopy,
            Effect::Move => self.atoms.XdndActionMove,
            Effect::Link => self.atoms.XdndActionLink,
        }
    }

    /// Drags of other programs over a window of ours come here.
    pub fn adopt(&self, window: Window, id: WindowRef) {
        self.state().windows.insert(window, id);
        let (name, kind) = (self.atoms.XdndProxy, AtomEnum::WINDOW.into());
        self.set(window, name, kind, &[self.window]);
        let _ = self.conn.flush();
    }

    pub fn forget(&self, window: Window) {
        self.state().windows.remove(&window);
    }

    fn tell(&self, window: Window, event: WindowEvent) {
        let id = self.state().windows.get(&window).copied();
        if let Some(id) = id {
            self.inbox.tell(Told::Window(id, event));
        }
    }

    fn serve(&self) {
        while let Ok(event) = self.conn.wait_for_event() {
            let Event::ClientMessage(e) = event else {
                continue;
            };
            let data = e.data.as_data32();
            let a = &self.atoms;
            match e.type_ {
                t if t == a.XdndEnter => self.entered(data),
                t if t == a.XdndPosition => self.positioned(e.window, data),
                t if t == a.XdndLeave => self.left(data[0]),
                t if t == a.XdndDrop => self.dropped(data),
                t if t == a.XdndStatus => self.status(data),
                t if t == a.XdndFinished => self.finished(data),
                _ => {}
            }
        }
    }

    // What comes from other programs.

    fn entered(&self, data: [u32; 5]) {
        let source = data[0];
        let atoms = if data[1] & 1 != 0 {
            self.values(source, self.atoms.XdndTypeList)
        } else {
            data[2..].to_vec()
        };
        let mut types: Vec<String> = Vec::new();
        for atom in atoms.into_iter().filter(|a| *a != x11rb::NONE) {
            let name = self.name(atom);
            if let Some(format) = format_of(&name)
                && !types.iter().any(|t| t == format)
            {
                types.push(format.into());
            }
        }
        self.state().coming = Some(Coming {
            source,
            types,
            ..Coming::default()
        });
    }

    fn positioned(&self, window: Window, data: [u32; 5]) {
        let root = ((data[2] >> 16) as i16, (data[2] & 0xffff) as i16);
        let at = self
            .conn
            .translate_coordinates(self.root, window, root.0, root.1);
        let at = at.ok().and_then(|c| c.reply().ok());
        let at = at.map_or((0.0, 0.0), |r| (f64::from(r.dst_x), f64::from(r.dst_y)));
        let pointer = self.conn.query_pointer(self.root);
        let mods = pointer
            .ok()
            .and_then(|c| c.reply().ok())
            .map_or(0, |r| mods_of(r.mask));
        let wanted = self.effect_of(data[4]);
        let list = self.values(data[0], self.atoms.XdndActionList);
        let event = {
            let mut state = self.state();
            let Some(coming) = state.coming.as_mut().filter(|c| c.source == data[0]) else {
                return;
            };
            let listed: Vec<Effect> = list.into_iter().map(|a| self.effect_of(a)).collect();
            let has = |e: Effect| wanted == e || listed.contains(&e) || e == Effect::Copy;
            coming.allowed = Allowed {
                copy: has(Effect::Copy),
                link: has(Effect::Link),
                moves: has(Effect::Move),
                unset: false,
            };
            coming.over = window;
            coming.at = at;
            coming.mods = mods;
            coming.asks = true;
            WindowEvent::DragOver {
                x: at.0,
                y: at.1,
                mods,
                types: coming.types.clone(),
                allowed: coming.allowed,
            }
        };
        self.tell(window, event);
    }

    fn left(&self, source: Window) {
        let over = {
            let mut state = self.state();
            let gone = state.coming.take_if(|c| c.source == source && !c.dropped);
            gone.map(|c| c.over)
        };
        if let Some(over) = over {
            self.tell(over, WindowEvent::DragLeave);
        }
    }

    fn dropped(&self, data: [u32; 5]) {
        let found = {
            let mut state = self.state();
            let coming = state.coming.as_mut().filter(|c| c.source == data[0]);
            coming.map(|c| {
                c.dropped = true;
                c.asks = true;
                (c.over, c.at, c.mods, c.types.clone())
            })
        };
        let Some((over, at, mods, types)) = found else {
            return;
        };
        let wanted = types
            .iter()
            .filter(|t| READ.contains(&t.as_str()) || t.starts_with("application/x-krate"));
        let data = wanted
            .filter_map(|t| Some(Entry::new(t.clone(), self.data.read(t).ok()??)))
            .collect();
        self.tell(
            over,
            WindowEvent::DragDrop {
                x: at.0,
                y: at.1,
                mods,
                data,
            },
        );
    }

    /// What a drop would do, or has done.
    pub fn answer(&self, window: Window, effect: Effect) {
        let mut state = self.state();
        let Some(coming) = state.coming.as_mut().filter(|c| c.over == window && c.asks) else {
            return;
        };
        coming.asks = false;
        let (source, done) = (coming.source, coming.dropped);
        let action = self.action_of(effect);
        let yes = u32::from(effect != Effect::None);
        if done {
            state.coming = None;
            let kind = self.atoms.XdndFinished;
            self.send(source, source, kind, [window, yes, action, 0, 0]);
        } else {
            // Every step of the pointer is wanted.
            let kind = self.atoms.XdndStatus;
            self.send(source, source, kind, [window, yes | 2, 0, 0, action]);
        }
    }

    // What goes to other programs.

    pub fn start(&self, from: Window, source: DragSource) -> bool {
        self.stop();
        let mut names: Vec<&str> = Vec::new();
        for entry in &source.entries {
            names.extend(targets(&entry.format));
        }
        let types: Vec<u32> = names.iter().map(|n| self.atom(n)).collect();
        let atom = AtomEnum::ATOM.into();
        self.set(self.window, self.atoms.XdndTypeList, atom, &types);
        let actions = [
            (source.allowed.copy, Effect::Copy),
            (source.allowed.moves, Effect::Move),
            (source.allowed.link, Effect::Link),
        ];
        let actions = actions.iter().filter(|(on, _)| *on);
        let actions: Vec<u32> = actions.map(|(_, e)| self.action_of(*e)).collect();
        self.set(self.window, self.atoms.XdndActionList, atom, &actions);
        if let Err(e) = self.data.write(source.entries) {
            eprintln!("krate: a drag stays in the window: {e}");
            return false;
        }
        let image = source.image.as_ref().and_then(|i| self.show(i));
        self.state().going = Some(Going {
            from,
            allowed: source.allowed,
            image: image.map(|w| (w, source.hot)),
            target: None,
            dropped: None,
        });
        self.follow_pointer();
        true
    }

    /// Puts an image on the screen that goes with the pointer and takes no input.
    fn show(&self, image: &Image) -> Option<Window> {
        let row = image.width as usize * 4;
        if row == 0 || image.rgba.len() < row * image.height as usize || !matches!(self.depth, 24 | 32) {
            return None;
        }
        let id = self.conn.generate_id().ok()?;
        let how = CreateWindowAux::new()
            .override_redirect(1)
            .save_under(1)
            .background_pixel(0xffff_ffff);
        let (width, height) = (image.width as u16, image.height as u16);
        let (copy, both) = (x11rb::COPY_DEPTH_FROM_PARENT, WindowClass::INPUT_OUTPUT);
        self.conn
            .create_window(copy, id, self.root, -9999, -9999, width, height, 0, both, 0, &how)
            .ok()?;
        let a = &self.atoms;
        let kind = [a._NET_WM_WINDOW_TYPE_DND];
        self.set(id, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM.into(), &kind);
        // Without a compositor it is opaque.
        let opacity = [0xb000_0000];
        self.set(id, a._NET_WM_WINDOW_OPACITY, AtomEnum::CARDINAL.into(), &opacity);
        let (set, input, order) = (shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED);
        let _ = self.conn.shape_rectangles(set, input, order, id, 0, 0, &[]);
        let _ = self.conn.map_window(id);
        let gc = self.conn.generate_id().ok()?;
        let _ = self.conn.create_gc(gc, id, &CreateGCAux::new());
        // On white, as there is nothing under it.
        let over = |v: u8, alpha: u8| {
            let (v, alpha) = (u32::from(v), u32::from(alpha).max(178) * 255 / 178);
            ((v * alpha.min(255) + 255 * (255 - alpha.min(255))) / 255) as u8
        };
        let pixels = image.rgba.as_chunks::<4>().0.iter();
        let pixels: Vec<u8> = pixels
            .flat_map(|p| [over(p[2], p[3]), over(p[1], p[3]), over(p[0], p[3]), 255])
            .collect();
        let most = 200_000 / row;
        let mut y = 0;
        for strip in pixels.chunks(most.max(1) * row) {
            let rows = (strip.len() / row) as u16;
            let kind = ImageFormat::Z_PIXMAP;
            let _ = self
                .conn
                .put_image(kind, id, gc, width, rows, 0, y, 0, self.depth, strip);
            y += rows.cast_signed();
        }
        let _ = self.conn.free_gc(gc);
        let _ = self.conn.flush();
        Some(id)
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((reply.root_x.into(), reply.root_y.into()))
    }

    fn follow_pointer(&self) {
        let Some((x, y)) = self.pointer() else { return };
        let image = self.state().going.as_ref().and_then(|g| g.image);
        if let Some((window, hot)) = image {
            let to = ConfigureWindowAux::new()
                .x(x - hot.0)
                .y(y - hot.1)
                .stack_mode(StackMode::ABOVE);
            let _ = self.conn.configure_window(window, &to);
            let _ = self.conn.flush();
        }
    }

    /// The window under a point of the screen that takes drags. The outermost one that
    /// does, as the protocol wants.
    fn window_at(&self, (x, y): (i32, i32)) -> Option<Window> {
        let mut at = self.root;
        loop {
            let asked = self
                .conn
                .translate_coordinates(self.root, at, x as i16, y as i16);
            let child = asked.ok()?.reply().ok()?.child;
            if child == x11rb::NONE {
                return None;
            }
            if !self.values(child, self.atoms.XdndAware).is_empty() {
                return Some(child);
            }
            at = child;
        }
    }

    /// The pointer moved while a page drags something. True when it is over another window
    /// than the one the drag began in.
    pub fn over_another(&self, window: Window, _at: (f64, f64), mods: Mods) -> bool {
        if self.state().going.as_ref().is_none_or(|g| g.from != window) {
            return false;
        }
        self.follow_pointer();
        let Some(at) = self.pointer() else {
            return false;
        };
        let under = self.window_at(at);
        if under == Some(window) {
            self.leave_target();
            return false;
        }
        let same = {
            let state = self.state();
            let target = state.going.as_ref().and_then(|g| g.target.as_ref());
            target.map(|t| t.window) == under
        };
        if !same {
            self.leave_target();
            if let Some(under) = under {
                self.enter_target(under);
            }
        }
        self.position(at, mods);
        true
    }

    fn enter_target(&self, window: Window) {
        let proxy = self.values(window, self.atoms.XdndProxy).first().copied();
        // One that does not name itself is left over from a program that has ended.
        let to = proxy
            .filter(|p| self.values(*p, self.atoms.XdndProxy).first() == Some(p))
            .unwrap_or(window);
        let version = self.values(to, self.atoms.XdndAware).first().copied();
        let version = version.unwrap_or(0).min(VERSION);
        if version < 3 {
            return;
        }
        let types = self.values(self.window, self.atoms.XdndTypeList);
        let at = |i: usize| types.get(i).copied().unwrap_or(x11rb::NONE);
        let flags = version << 24 | u32::from(types.len() > 3);
        let data = [self.window, flags, at(0), at(1), at(2)];
        if let Some(going) = &mut self.state().going {
            going.target = Some(Target {
                window,
                to,
                version,
                waits: false,
                next: None,
                effect: Effect::None,
            });
        }
        self.send(to, window, self.atoms.XdndEnter, data);
    }

    fn position(&self, at: (i32, i32), mods: Mods) {
        let (to, window, data) = {
            let mut state = self.state();
            let Some(going) = &mut state.going else {
                return;
            };
            let allowed = going.allowed;
            let Some(target) = &mut going.target else {
                return;
            };
            if target.waits {
                target.next = Some((at.0, at.1, mods));
                return;
            }
            target.waits = true;
            let order = if mods & MOD_CTRL != 0 && mods & MOD_SHIFT != 0 {
                [Effect::Link, Effect::Copy, Effect::Move]
            } else if mods & MOD_SHIFT != 0 {
                [Effect::Move, Effect::Copy, Effect::Link]
            } else {
                [Effect::Copy, Effect::Move, Effect::Link]
            };
            let wanted = order.into_iter().find(|e| allowed.has(*e));
            let action = self.action_of(wanted.unwrap_or(Effect::None));
            let place = (at.0 as u32) << 16 | (at.1 as u32) & 0xffff;
            let data = [self.window, 0, place, x11rb::CURRENT_TIME, action];
            (target.to, target.window, data)
        };
        self.send(to, window, self.atoms.XdndPosition, data);
    }

    fn status(&self, data: [u32; 5]) {
        let next = {
            let mut state = self.state();
            let target = state.going.as_mut().and_then(|g| g.target.as_mut());
            let Some(target) = target.filter(|t| t.window == data[0]) else {
                return;
            };
            target.waits = false;
            target.effect = if data[1] & 1 != 0 {
                match self.effect_of(data[4]) {
                    Effect::None => Effect::Copy,
                    effect => effect,
                }
            } else {
                Effect::None
            };
            target.next.take()
        };
        if let Some((x, y, mods)) = next {
            self.position((x, y), mods);
        }
    }

    fn leave_target(&self) {
        let target = self.state().going.as_mut().and_then(|g| g.target.take());
        if let Some(t) = target {
            let data = [self.window, 0, 0, 0, 0];
            self.send(t.to, t.window, self.atoms.XdndLeave, data);
        }
    }

    /// The button went up. True when another program has got what was dragged, and will
    /// say what it did.
    pub fn drop_outside(self: &Arc<Self>, window: Window) -> bool {
        let Some(at) = self.pointer() else {
            return false;
        };
        if self.state().going.as_ref().is_none_or(|g| g.from != window) {
            return false;
        }
        self.position(at, 0);
        // The answer to the last position counts.
        let since = Instant::now();
        let waits = || {
            let state = self.state();
            let target = state.going.as_ref().and_then(|g| g.target.as_ref());
            target.is_some_and(|t| t.waits)
        };
        while waits() && since.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(2));
        }
        let found = {
            let mut state = self.state();
            let Some(going) = &mut state.going else {
                return false;
            };
            let target = going.target.as_ref().filter(|t| t.effect != Effect::None);
            let found = target.map(|t| (t.to, t.window, t.version));
            if found.is_some() {
                going.dropped = Some(since);
            }
            found
        };
        self.hide_image();
        let Some((to, over, _)) = found else {
            self.leave_target();
            return false;
        };
        let data = [self.window, 0, x11rb::CURRENT_TIME, 0, 0];
        self.send(to, over, self.atoms.XdndDrop, data);
        self.watch_drop(since);
        true
    }

    /// Gives a program up that never says that it is done.
    fn watch_drop(self: &Arc<Self>, since: Instant) {
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(PATIENCE);
            let mut state = this.state();
            let gone = state.going.take_if(|g| g.dropped == Some(since));
            drop(state);
            if let Some(going) = gone {
                this.tell(going.from, WindowEvent::DragDone(Effect::None));
            }
        });
    }

    fn finished(&self, data: [u32; 5]) {
        let (from, effect) = {
            let mut state = self.state();
            let Some(going) = state.going.take_if(|g| {
                g.dropped.is_some() && g.target.as_ref().is_some_and(|t| t.window == data[0])
            }) else {
                return;
            };
            let target = going.target.map(|t| (t.version, t.effect));
            let (version, last) = target.unwrap_or((VERSION, Effect::None));
            let effect = if version < 5 {
                last
            } else if data[1] & 1 != 0 {
                self.effect_of(data[2])
            } else {
                Effect::None
            };
            (going.from, effect)
        };
        self.tell(from, WindowEvent::DragDone(effect));
    }

    fn hide_image(&self) {
        let image = self.state().going.as_mut().and_then(|g| g.image.take());
        if let Some((window, _)) = image {
            let _ = self.conn.destroy_window(window);
            let _ = self.conn.flush();
        }
    }

    /// The drag ended in the page, or was given up.
    pub fn stop(&self) {
        self.hide_image();
        self.leave_target();
        if self.state().going.take().is_some() {
            let _ = self.data.write(Vec::new());
        }
    }
}
