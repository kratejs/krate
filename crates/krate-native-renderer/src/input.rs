//! A window: its views, its menu bar, and which of them gets the input.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::editing::transfer::{Allowed, Effect, Format};
use krate_doc::{Button, CursorIcon, KeyPress};
use krate_native_platform::backend::Client;
use krate_native_platform::clipboard::{Entry, FILES, decode_text, local_paths, uri_list};
use krate_native_platform::layout::{Axis, Rect};
use krate_native_platform::{Error, Event, Result, ViewRef, WindowRef};

use crate::tooltip::Tip;
use crate::access::Speaker;
use crate::dialog;
use crate::native::{self, core};
use crate::page::Dragged;
use crate::popup::{self, Bar};
use crate::view::View;
use crate::window::{DragSource, Mods, OsWindow, Part, Scene, WindowEvent};

/// A press is too old to move a window after this time.
const FRESH: Duration = Duration::from_secs(3);

/// The divider between views.
const DIVIDER_LIGHT: u32 = 0x00d4_d4d8;
const DIVIDER_DARK: u32 = 0x003f_3f46;

pub struct Win {
    pub id: WindowRef,
    pub os: Rc<dyn OsWindow>,
    pub offscreen: bool,
    pub resizable: bool,
    pub views: RefCell<Vec<Rc<View>>>,
    pub bar: RefCell<Option<Bar>>,
    /// The view with the keyboard.
    pub focus: Cell<Option<ViewRef>>,
    /// The view under the pointer.
    hover: Cell<Option<ViewRef>>,
    /// The view a button went down in, and how many are down.
    held: Cell<Option<(ViewRef, u32)>>,
    pressed: Cell<Option<Instant>>,
    over_divider: Cell<Option<Axis>>,
    dragging: Cell<bool>,
    /// In the pixels of the device.
    pub(crate) pointer: Cell<(f64, f64)>,
    pub title: RefCell<String>,
    /// The caret the window was told last.
    caret: Cell<Option<[f64; 4]>>,
    /// It has the focus of the system.
    pub active: Cell<bool>,
    /// The view that drags something, and the one that something is dragged over.
    drags: Cell<Option<ViewRef>>,
    over: Cell<Option<ViewRef>>,
    /// While an assistive technology listens.
    pub speaker: RefCell<Option<Speaker>>,
    /// When it was drawn last, how often since it was at rest, and whether somebody
    /// looks after that (`native::rest_soon`).
    pub drawn: Cell<Option<Instant>>,
    pub pictures: Cell<u32>,
    pub watched: Cell<bool>,
    /// Somebody waits for it to stand still (`native::still_soon`).
    pub paused: Cell<bool>,
    pub tip: RefCell<Tip>,
    secret: Cell<bool>,
    /// What the window was last told of the text about the caret.
    around: RefCell<Option<krate_doc::Around>>,
    pub(crate) contacts: RefCell<Vec<crate::touch::Down>>,
    /// The finger or pen that moves the window, and where on the window it holds it.
    pub(crate) carried: Cell<Option<(u32, f64, f64)>>,
}

pub(crate) enum Target {
    Bar,
    Divider(Axis),
    /// With the place in the view, in the pixels of the window.
    View(Rc<View>, f32, f32),
    Nothing,
}

impl Win {
    pub fn new(id: WindowRef, os: Rc<dyn OsWindow>, offscreen: bool, resizable: bool) -> Rc<Self> {
        Rc::new(Self {
            id,
            os,
            offscreen,
            resizable,
            views: RefCell::default(),
            bar: RefCell::default(),
            focus: Cell::default(),
            hover: Cell::default(),
            held: Cell::default(),
            pressed: Cell::default(),
            over_divider: Cell::default(),
            dragging: Cell::new(false),
            pointer: Cell::default(),
            title: RefCell::default(),
            caret: Cell::default(),
            active: Cell::new(false),
            drags: Cell::default(),
            over: Cell::default(),
            speaker: RefCell::default(),
            drawn: Cell::default(),
            pictures: Cell::default(),
            watched: Cell::default(),
            paused: Cell::default(),
            tip: RefCell::default(),
            secret: Cell::default(),
            around: RefCell::default(),
            contacts: RefCell::default(),
            carried: Cell::default(),
        })
    }

    /// The height of the menu bar.
    pub fn top(&self) -> i32 {
        let bar = self.bar.borrow();
        bar.as_ref().map_or(0, Bar::height)
    }

    /// Tells the system how small the window may be: its views and its menu bar.
    pub fn tell_min_size(&self) {
        let Some(core) = core() else { return };
        let (width, height) = core.min_size(self.id);
        let bar = f64::from(self.top()) / self.os.scale();
        self.os.set_min_size(width, height + bar.ceil() as i32);
    }

    /// The space of the views.
    pub fn client(&self) -> Client {
        let (width, height) = self.os.size();
        Client {
            width: width.cast_signed(),
            height: (height.cast_signed() - self.top()).max(0),
            scale: self.os.scale(),
        }
    }

    pub(crate) fn view(&self, id: ViewRef) -> Option<Rc<View>> {
        self.views.borrow().iter().find(|v| v.id == id).cloned()
    }

    pub fn add(&self, view: Rc<View>) {
        self.views.borrow_mut().push(view);
    }

    pub fn remove(&self, view: ViewRef) {
        self.views.borrow_mut().retain(|v| v.id != view);
        for at in [&self.focus, &self.hover] {
            if at.get() == Some(view) {
                at.set(None);
            }
        }
        if self.held.get().is_some_and(|(v, _)| v == view) {
            self.held.set(None);
        }
        self.os.redraw();
    }

    /// The page that gets the keys: the one that has them, or the first.
    pub fn focused(&self) -> Option<Rc<View>> {
        let has = self.focus.get().and_then(|id| self.view(id));
        has.or_else(|| self.views.borrow().first().cloned())
    }

    pub(crate) fn place_in(&self, view: Rc<View>, x: f64, y: f64) -> Target {
        let (area, scale) = (view.area.get(), self.os.scale());
        let at = |v: f64, from: i32| ((v - f64::from(from)) / scale) as f32;
        let y = at(y, area.y + self.top());
        Target::View(view, at(x, area.x), y)
    }

    pub(crate) fn target(&self, x: f64, y: f64) -> Target {
        if let Some(view) = self.held.get().and_then(|(v, _)| self.view(v)) {
            return self.place_in(view, x, y);
        }
        let top = f64::from(self.top());
        if y < top && y >= 0.0 {
            return Target::Bar;
        }
        let (px, py) = (x.floor() as i32, (y - top).floor() as i32);
        if let Some(divider) = core().and_then(|c| c.divider_at(self.id, px, py)) {
            return Target::Divider(divider.axis);
        }
        let under = |v: &&Rc<View>| {
            let a = v.area.get();
            px >= a.x && py >= a.y && px < a.x + a.width && py < a.y + a.height
        };
        let view = self.views.borrow().iter().find(under).cloned();
        view.map_or(Target::Nothing, |v| self.place_in(v, x, y))
    }

    pub fn show_cursor(&self) {
        let icon = match self.over_divider.get() {
            Some(Axis::Horizontal) => CursorIcon::ColResize,
            Some(Axis::Vertical) => CursorIcon::RowResize,
            None => {
                let view = self.hover.get().and_then(|v| self.view(v));
                view.map_or(CursorIcon::Default, |v| v.cursor.get())
            }
        };
        self.os.set_cursor(icon);
    }

    fn set_hover(&self, view: Option<ViewRef>, divider: Option<Axis>) {
        let old = self.hover.replace(view);
        if old == view && self.over_divider.replace(divider) == divider {
            return;
        }
        self.over_divider.set(divider);
        if old != view
            && let Some(old) = old.and_then(|v| self.view(v))
        {
            old.with(|p| p.pointer_leave());
        }
        self.show_cursor();
    }

    pub(crate) fn moved(&self, mods: Mods) {
        let (x, y) = self.pointer.get();
        if self.dragging.get() {
            if let Some(core) = core() {
                let y = y.round() as i32 - self.top();
                core.drag_divider(self.id, x.round() as i32, y);
            }
            return;
        }
        match self.target(x, y) {
            Target::Divider(axis) => {
                self.tip_over(None);
                self.set_hover(None, Some(axis));
            }
            Target::View(view, x, y) => {
                self.set_hover(Some(view.id), None);
                let held = self.held.get().is_some();
                view.with(move |p| p.pointer_move(x, y, mods));
                // A page that is busy keeps the tooltip it has.
                if let Some(title) = view.now(|p| p.title_tip()) {
                    self.tip_over(title.filter(|_| !held));
                }
            }
            Target::Bar | Target::Nothing => {
                self.tip_over(None);
                self.set_hover(None, None);
            }
        }
    }

    pub(crate) fn down(self: &Rc<Self>, button: Button, mods: Mods) {
        let (x, y) = self.pointer.get();
        match self.target(x, y) {
            Target::Bar if button == Button::Main => popup::bar_pressed(self, x, y),
            Target::Divider(_) if button == Button::Main => {
                let y = y.floor() as i32 - self.top();
                let taken = core().is_some_and(|c| c.grab_divider(self.id, x.floor() as i32, y));
                self.dragging.set(taken);
            }
            Target::View(view, x, y) => {
                self.focus.set(Some(view.id));
                let more = self.held.get().map_or(0, |(_, n)| n);
                self.held.set(Some((view.id, more + 1)));
                self.pressed.set(Some(Instant::now()));
                view.with(move |p| p.pointer_down(x, y, button, mods));
            }
            _ => {}
        }
    }

    pub(crate) fn up(&self, button: Button, mods: Mods) {
        if self.dragging.get() {
            if button == Button::Main {
                self.dragging.set(false);
                if let Some(core) = core() {
                    core.drop_divider(self.id);
                }
                self.moved(mods);
            }
            return;
        }
        // The press was that of a menu, or the system took the pointer.
        let Some((held, count)) = self.held.get() else {
            return;
        };
        let (x, y) = self.pointer.get();
        if let Some(view) = self.view(held)
            && let Target::View(view, x, y) = self.place_in(view, x, y)
        {
            view.with(move |p| p.pointer_up(x, y, button, mods));
        }
        self.held.set((count > 1).then_some((held, count - 1)));
        if count <= 1 {
            // It may be over another view by now.
            self.moved(mods);
        }
    }

    /// The buttons that are down will not go up here.
    pub(crate) fn press_lost(&self) {
        if self.dragging.replace(false)
            && let Some(core) = core()
        {
            core.drop_divider(self.id);
        }
        if let Some(view) = self.held.take().and_then(|(v, _)| self.view(v)) {
            view.with(|p| p.pointer_cancel());
        }
    }

    /// The press in a page that is going on. `None` when the button is up again:
    /// the window would stick to the pointer. An error when there was none.
    pub fn take_press(&self) -> Result<Option<()>> {
        let fresh = self.pressed.get().is_some_and(|p| p.elapsed() < FRESH);
        if !fresh {
            return Err(Error::failed("no pointer button was pressed in the page"));
        }
        let Some((view, _)) = self.held.take() else {
            return Ok(None);
        };
        // The release goes to the system now.
        if let Some(view) = self.view(view) {
            view.with(|p| p.pointer_cancel());
        }
        Ok(Some(()))
    }

    /// Files of another program were dropped, by a system that tells no more than that.
    fn dropped(&self, paths: Vec<std::path::PathBuf>, at: Option<(f64, f64)>) {
        let (x, y) = at.unwrap_or(self.pointer.get());
        let list = Entry::new(FILES, uri_list(&paths));
        self.drag_drop((x, y), 0, vec![list]);
    }

    /// The page at a point of a drag, with the place in it.
    fn drag_target(&self, (x, y): (f64, f64)) -> Option<(Rc<View>, f32, f32)> {
        match self.target(x, y) {
            Target::View(view, x, y) => Some((view, x, y)),
            _ => {
                let first = self.views.borrow().first().cloned()?;
                Some((first, 0.0, 0.0))
            }
        }
    }

    fn drag_over(&self, at: (f64, f64), mods: Mods, types: Vec<String>, allowed: Allowed) {
        // A press is not held here while something of another program is over it.
        if self.drags.get().is_none() {
            self.held.set(None);
        }
        let found = self.drag_target(at);
        let now = found.as_ref().map(|(v, ..)| v.id);
        let old = self.over.replace(now);
        if old != now
            && let Some(old) = old.and_then(|v| self.view(v))
        {
            old.with(|p| p.drag_leave());
        }
        let Some((view, x, y)) = found else {
            self.os.drag_answer(Effect::None);
            return;
        };
        let os = self.os.clone();
        view.with(move |p| os.drag_answer(p.drag_over(x, y, mods, &types, allowed)));
    }

    fn drag_leave(&self) {
        if let Some(over) = self.over.take().and_then(|v| self.view(v)) {
            over.with(|p| p.drag_leave());
        }
    }

    fn drag_drop(&self, at: (f64, f64), mods: Mods, data: Vec<Entry>) {
        self.over.set(None);
        let Some((view, x, y)) = self.drag_target(at) else { return };
        let list = data.iter().find(|e| e.format == FILES);
        let paths = list.map(|e| local_paths(&decode_text(&e.data))).unwrap_or_default();
        let paths: Vec<_> = paths.into_iter().filter(|p| p.is_absolute()).collect();
        let formats = data.into_iter().map(|e| Format::new(&e.format, Vec::from(e.data)));
        let (formats, os) = (formats.collect(), self.os.clone());
        view.with(move |p| os.drag_answer(p.drag_drop(x, y, mods, formats)));
        // The app hears of files as well, on every system.
        if let Some(core) = core().filter(|_| !paths.is_empty()) {
            let zoom = view.zoom.get() as f32;
            core.emit(Event::FilesDropped {
                view: view.id,
                paths,
                x: (x / zoom).round() as i32,
                y: (y / zoom).round() as i32,
            });
        }
    }

    /// A page began to drag something with the button that is down.
    pub fn start_drag(&self, view: ViewRef, dragged: Dragged) {
        self.drags.set(Some(view));
        let entry = |f: Format| Entry::new(f.name, f.data);
        self.os.start_drag(DragSource {
            entries: dragged.formats.into_iter().map(entry).collect(),
            allowed: dragged.allowed,
            image: dragged.image,
            hot: dragged.hot,
        });
    }

    /// What it dragged was dropped here, or given up.
    pub fn stop_drag(&self) {
        if self.drags.take().is_some() {
            self.os.stop_drag();
        }
    }

    /// Shows a key to the page with the keyboard. True when that took it. A page
    /// that is busy hears it later, and has not taken it.
    pub fn key_first(&self, press: &KeyPress) -> bool {
        if dialog::blocks(self.id) {
            return false;
        }
        let taken = Rc::new(Cell::new(false));
        if let Some(view) = self.focused() {
            let (press, taken) = (press.clone(), taken.clone());
            view.with(move |p| taken.set(p.key_heard(&press)));
        }
        taken.get()
    }

    pub fn event(self: &Rc<Self>, event: WindowEvent) {
        let Some(core) = core() else { return };
        // A dialog of the window has all of the input.
        let blocked = dialog::blocks(self.id);
        match event {
            WindowEvent::Paint => self.paint(),
            WindowEvent::Resized => {
                popup::dismiss_in(self.id);
                popup::lay_bar_out(self);
                core.resized(self.id);
                self.tell_min_size();
                self.os.redraw();
            }
            WindowEvent::CloseRequested => core.close_requested(self.id),
            WindowEvent::Gone => core.native.forget_window(self.id),
            WindowEvent::Focus(on) => {
                self.active.set(on);
                // A setting may have changed while the user was away.
                if on {
                    core.native.follow_preferences();
                }
                if !on {
                    self.tip_away();
                    if self.secret.replace(false) {
                        self.os.secure_input(false);
                    }
                    popup::dismiss_in(self.id);
                }
                core.focus_changed(self.id, on);
            }
            WindowEvent::Visible(on) => core.visible_changed(self.id, on),
            WindowEvent::Move { x, y, mods } => {
                self.pointer.set((x, y));
                if !blocked {
                    self.moved(mods);
                }
            }
            WindowEvent::Leave => {
                self.tip_over(None);
                if self.held.get().is_none() && !self.dragging.get() {
                    self.set_hover(None, None);
                }
            }
            WindowEvent::Up { button, mods } => self.up(button, mods),
            WindowEvent::KeyUp { key, mods } => {
                if let Some(view) = self.focused() {
                    view.with(move |p| p.key_up(&key, mods));
                }
            }
            WindowEvent::Release(press) => {
                if let Some(view) = self.focused() {
                    view.with(move |p| p.key_release(&press));
                }
            }
            WindowEvent::PressLost => self.press_lost(),
            WindowEvent::DragLeave => self.drag_leave(),
            WindowEvent::DragDone(effect) => {
                self.held.set(None);
                if let Some(view) = self.drags.take().and_then(|v| self.view(v)) {
                    view.with(move |p| p.drag_done(effect));
                }
            }
            WindowEvent::Thumb(slot) => core.thumb_clicked(self.id, slot),
            WindowEvent::SheetEnded => core.sheet_ended(self.id),
            WindowEvent::NewTab => core.new_tab(self.id),
            WindowEvent::Access(on) => {
                self.speaker.replace(on.then(Speaker::new));
                self.speak();
            }
            WindowEvent::AccessAction(request) => {
                let asked = self
                    .speaker
                    .borrow()
                    .as_ref()
                    .and_then(|s| s.asked(&request));
                if let Some(asked) = asked {
                    asked.act(self);
                }
            }
            _ if blocked => {}
            WindowEvent::Contact {
                x,
                y,
                contact,
                mods,
            } => {
                self.tip_away();
                self.contact(x, y, contact, mods);
            }
            WindowEvent::Down { button, mods } => {
                self.tip_away();
                self.down(button, mods);
            }
            WindowEvent::History(by) => {
                let (x, y) = self.pointer.get();
                if let Target::View(view, ..) = self.target(x, y) {
                    view.with(move |p| p.go(by));
                }
            }
            WindowEvent::Wheel {
                dx,
                dy,
                lines,
                mods,
            } => {
                self.tip_away();
                let (x, y) = self.pointer.get();
                if let Target::View(view, x, y) = self.target(x, y) {
                    let k = if lines { 1.0 } else { self.os.scale() };
                    view.with(move |p| p.wheel((x, y), (dx / k, dy / k), lines, mods));
                }
            }
            WindowEvent::Swipe(mut swipe, mods) => {
                let (x, y) = self.pointer.get();
                if let Target::View(view, x, y) = self.target(x, y) {
                    let scale = self.os.scale();
                    swipe.dx /= scale;
                    swipe.dy /= scale;
                    view.with(move |p| p.swipe((x, y), swipe, mods));
                }
            }
            WindowEvent::Pinch(by, mods) => {
                let (x, y) = self.pointer.get();
                if let Target::View(view, x, y) = self.target(x, y) {
                    view.with(move |p| p.pinch((x, y), by, mods));
                }
            }
            WindowEvent::KeyDown { key, mods, repeat } => {
                // The keys of the menu bar come before the page.
                if !repeat && popup::bar_key(self, &key, mods) {
                    return;
                }
                if let Some(view) = self.focused() {
                    view.with(move |p| p.key_down(&key, mods, repeat));
                }
            }
            WindowEvent::Press(press) => {
                self.tip_away();
                if !press.repeat && popup::bar_key(self, &press.key, press.mods) {
                    return;
                }
                if let Some(view) = self.focused() {
                    view.with(move |p| p.key_press(&press));
                }
            }
            WindowEvent::Commands(commands) => {
                if let Some(view) = self.focused() {
                    view.with(move |p| p.key_commands(&commands));
                }
            }
            WindowEvent::Edit(command) => {
                if let Some(view) = self.focused() {
                    view.with(move |p| p.command(&command));
                }
            }
            WindowEvent::Zoom(key) => {
                let focus = self.focused().map(|v| v.id);
                core.zoom_key(self.id, key, |_, v| Some(v.id) == focus);
            }
            WindowEvent::Drop { paths, at } => self.dropped(paths, at),
            WindowEvent::DragOver { x, y, mods, types, allowed } => self.drag_over((x, y), mods, types, allowed),
            WindowEvent::DragDrop { x, y, mods, data } => self.drag_drop((x, y), mods, data),
            WindowEvent::Ime(ime) => {
                if let Some(view) = self.focused() {
                    view.with(move |p| p.ime(&ime));
                }
            }
        }
    }

    /// Makes the input method forget what it composed.
    pub fn recompose(&self) {
        if self.caret.take().is_some() {
            self.around.take();
            self.os.text_around(None);
            self.os.text_input(None);
            self.os.redraw();
        }
    }

    /// Tells the window where the caret is, when that changed.
    fn place_caret(&self) {
        let view = self.focused().filter(|_| !dialog::blocks(self.id));
        let mut around = None;
        let caret = view.and_then(|view| {
            let (area, scale) = (view.area.get(), self.os.scale());
            // A page that is busy keeps its caret.
            let Some((at, told)) = view.now(|p| (p.caret(), p.text_around())) else {
                around = self.around.borrow().clone();
                return self.caret.get();
            };
            around = told.unwrap_or_else(|| self.around.borrow().clone());
            let [x, y, width, height] = at?.map(f64::from);
            Some([
                f64::from(area.x) + x * scale,
                f64::from(area.y + self.top()) + y * scale,
                width * scale,
                height * scale,
            ])
        });
        let active = self.active.get() && !dialog::blocks(self.id);
        let secret = active.then(|| self.focused()).flatten();
        // A page that is busy keeps its field.
        let secret = secret.map(|view| view.now(|p| p.secret_focus()));
        let secret = secret.map_or(Some(false), |s| s);
        if let Some(secret) = secret
            && self.secret.replace(secret) != secret
        {
            self.os.secure_input(secret);
        }
        if *self.around.borrow() != around {
            self.os.text_around(around.as_ref());
            self.around.replace(around);
        }
        if self.caret.replace(caret) != caret {
            self.os.text_input(caret);
        }
    }

    /// Tells an assistive technology what changed. The result is when to do so
    /// again, when that is known.
    pub fn speak(&self) -> Option<Instant> {
        let mut speaker = self.speaker.try_borrow_mut().ok()?;
        let speaker = speaker.as_mut()?;
        if let Some(later) = speaker.wait() {
            return Some(later);
        }
        speaker.speak(self);
        speaker.due()
    }

    fn paint(&self) {
        let top = self.top();
        let mut parts = Vec::new();
        if let Some(bar) = &mut *self.bar.borrow_mut() {
            parts.push(Part {
                key: 0,
                area: Rect::new(0, 0, self.os.size().0.cast_signed(), top),
                frame: bar.frame(),
            });
        }
        let views = self.views.borrow().clone();
        for view in views {
            let area = view.area.get();
            if let Some(frame) = view.frame().filter(|_| area.width > 0 && area.height > 0) {
                parts.push(Part {
                    key: view.id.0,
                    area: Rect::new(area.x, area.y + top, area.width, area.height),
                    frame,
                });
            }
        }
        let dark = core().is_some_and(|c| c.native.dark.get());
        let divided = self.views.borrow().len() > 1;
        let empty = match (dark, divided) {
            (true, true) => DIVIDER_DARK,
            (false, true) => DIVIDER_LIGHT,
            // Before the first page.
            (true, false) => 0x001e_1e1e,
            (false, false) => 0x00ff_ffff,
        };
        let clear = self.views.borrow().iter().any(|v| v.clear.get());
        self.os.present(&Scene {
            empty,
            parts,
            clear,
        });
        self.drawn.set(Some(Instant::now()));
        self.pictures.set(self.pictures.get().saturating_add(1));
        native::rest_soon(self);
        native::still_soon(self);
        self.place_caret();
    }
}
