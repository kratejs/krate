//! One window.

use std::cell::{Cell, OnceCell, RefCell};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use krate_doc::editing::transfer::Effect;
use krate_doc::{Button, CursorIcon, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT, profile};
use krate_native_platform::chrome::Edge;
use krate_native_platform::layout::Rect;
use krate_native_platform::{Error, Result, WindowCommand, WindowRef, WindowState};
use krate_native_renderer::window::{Access, DragSource, Ime, Mods, OsWindow, Scene, WindowEvent, WindowSpec};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{
    ElementState, Ime as RawIme, MouseButton, MouseScrollDelta, WindowEvent as Raw,
};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::x11::WindowAttributesExtX11;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, ResizeDirection, Window, WindowId};

use super::access::Speech;
use super::drag::Drags;
use super::inbox::Inbox;
use super::server::Server;
use crate::blit::Painter;

/// The time between two pictures. X11 tells nobody when the display wants one.
const FRAME: Duration = Duration::from_millis(16);
/// The same for a window nobody sees, whose page may still wait for a frame.
const HIDDEN_FRAME: Duration = Duration::from_millis(250);

/// How long a window that was just shown may take to appear.
const APPEARING: Duration = Duration::from_secs(1);

/// The time between two pictures of a window that is seen or not, and was first
/// shown this long ago. One that is about to appear is drawn like one that is
/// seen: its first document may come before the window manager has shown it.
fn pause(seen: bool, opened: Option<Duration>) -> Duration {
    if seen || opened.is_some_and(|ago| ago < APPEARING) {
        FRAME
    } else {
        HIDDEN_FRAME
    }
}

type Pixels = softbuffer::Surface<Rc<Window>, Rc<Window>>;

pub struct SoftWindow {
    window: Rc<Window>,
    xid: u32,
    server: Arc<Server>,
    pixels: RefCell<Pixels>,
    painter: RefCell<Painter>,
    mods: Cell<Mods>,
    /// The window manager shows it.
    pub seen: Cell<bool>,
    offscreen: bool,
    shown: Cell<bool>,
    /// When it was shown first.
    opened: Cell<Option<Instant>>,
    redraw: Cell<bool>,
    /// The server does not show what was drawn last any more.
    lost: Cell<bool>,
    /// The size the server told last.
    told: Cell<Option<(u32, u32)>>,
    painted: Cell<Option<Instant>>,
    drags: Arc<Drags>,
    /// Files of a program that knows no proxies, which `winit` hears of.
    dropped: RefCell<Vec<PathBuf>>,
    takes_text: Cell<bool>,
    /// The input method took back what it composed. Whether that is all or comes
    /// before the result is known with its next word.
    ended: Cell<bool>,
    composing: Cell<bool>,
    /// A dead key was pressed, and its accent is shown.
    dead: Cell<Option<char>>,
    waits: Cell<bool>,
    id: WindowRef,
    inbox: Arc<Inbox>,
    /// From the first picture on, so that it does not hold that up.
    speech: OnceCell<Speech>,
}

/// An image of 8 bits for each color. One of another kind is left out.
fn icon(image: &[u8]) -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(image));
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::GrayscaleAlpha => {
            let pairs = pixels.as_chunks::<2>().0;
            pairs.iter().flat_map(|[v, a]| [*v, *v, *v, *a]).collect()
        }
        _ => return None,
    };
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

fn key_name(key: &Key) -> Option<String> {
    match key {
        Key::Character(c) => Some(c.to_string()),
        Key::Named(NamedKey::Space) => Some(" ".into()),
        Key::Dead(_) => Some("Dead".into()),
        // The names are those of the DOM.
        Key::Named(named) => Some(format!("{named:?}")),
        _ => None,
    }
}

fn mods_of(state: ModifiersState) -> Mods {
    [
        (state.shift_key(), MOD_SHIFT),
        (state.control_key(), MOD_CTRL),
        (state.alt_key(), MOD_ALT),
        (state.super_key(), MOD_META),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, bit)| bit)
    .sum()
}

fn damage(r: &Rect) -> Option<softbuffer::Rect> {
    let of = |v: i32| u32::try_from(v).ok();
    Some(softbuffer::Rect {
        x: of(r.x)?,
        y: of(r.y)?,
        width: NonZeroU32::new(of(r.width)?)?,
        height: NonZeroU32::new(of(r.height)?)?,
    })
}

impl SoftWindow {
    pub fn open(
        on: &ActiveEventLoop,
        (server, drags): (&Arc<Server>, &Arc<Drags>),
        inbox: &Arc<Inbox>,
        app_id: &str,
        id: WindowRef,
        spec: &WindowSpec<'_>,
    ) -> Result<Self> {
        let failed = |e: String| Error::failed(format!("opening a window: {e}"));
        let attributes = Window::default_attributes()
            .with_title(spec.title)
            .with_inner_size(LogicalSize::new(spec.width, spec.height))
            .with_resizable(spec.resizable)
            .with_decorations(spec.decorated)
            .with_visible(false)
            .with_window_icon(spec.icon.and_then(icon))
            .with_name(app_id, app_id);
        let window = on
            .create_window(attributes)
            .map_err(|e| failed(e.to_string()))?;
        let window = Rc::new(window);
        let xid = match window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => u32::try_from(h.window).unwrap_or(0),
            Ok(RawWindowHandle::Xcb(h)) => h.window.get(),
            _ => return Err(failed("it is not one of X11".into())),
        };
        let pixels = softbuffer::Context::new(window.clone())
            .and_then(|context| softbuffer::Surface::new(&context, window.clone()))
            .map_err(|e| failed(e.to_string()))?;
        let size = window.inner_size();
        let fixed = (!spec.resizable).then_some((size.width, size.height));
        server.adopt(xid, id, window.scale_factor(), fixed);
        drags.adopt(xid, id);
        Ok(Self {
            window,
            xid,
            server: server.clone(),
            pixels: RefCell::new(pixels),
            painter: RefCell::default(),
            mods: Cell::new(0),
            seen: Cell::new(false),
            offscreen: spec.offscreen,
            shown: Cell::new(false),
            opened: Cell::default(),
            redraw: Cell::new(true),
            lost: Cell::new(true),
            told: Cell::default(),
            painted: Cell::default(),
            drags: drags.clone(),
            dropped: RefCell::default(),
            takes_text: Cell::default(),
            ended: Cell::new(false),
            composing: Cell::new(false),
            dead: Cell::default(),
            waits: Cell::new(false),
            id,
            inbox: inbox.clone(),
            speech: OnceCell::new(),
        })
    }

    pub fn key(&self) -> WindowId {
        self.window.id()
    }

    /// When the window wants its next picture.
    pub fn wants_paint(&self) -> Option<Instant> {
        if !self.redraw.get() {
            return None;
        }
        let opened = self.opened.get().map(|at| at.elapsed());
        let pause = pause(self.seen.get() || self.offscreen, opened);
        let last = self.painted.get();
        Some(last.map_or_else(Instant::now, |at| at + pause))
    }

    pub fn painted(&self) {
        self.redraw.set(false);
        self.painted.set(Some(Instant::now()));
    }

    pub fn take_dropped(&self) -> Option<Vec<PathBuf>> {
        let paths = self.dropped.take();
        (!paths.is_empty()).then_some(paths)
    }

    pub fn hears(&self, event: &WindowEvent) {
        match event {
            WindowEvent::Visible(on) => self.seen.set(*on),
            WindowEvent::Access(true) => {
                if let Some(speech) = self.speech.get() {
                    speech.told();
                    self.placed();
                }
            }
            _ => {}
        }
    }

    /// Tells a screen reader where the window is.
    fn placed(&self) {
        let Some(speech) = self.speech.get().filter(|s| s.listens()) else {
            return;
        };
        let outer = self.server.outer(self.xid, 1.0);
        let (x, y) = self.origin().unwrap_or_default();
        let (width, height) = self.size();
        let inner = Rect::new(x, y, width.cast_signed(), height.cast_signed());
        speech.moved(outer, inner);
    }

    /// The accent of a dead key, shown until the next key tells what becomes of it.
    pub fn take_dead(&self) -> Option<WindowEvent> {
        let mark = self.dead.take()?;
        self.ended.set(false);
        self.waits.set(true);
        self.composing.set(true);
        let end = mark.len_utf8();
        let mark = Ime::Preedit(mark.into(), Some((end, end)));
        Some(WindowEvent::Ime(mark))
    }

    /// The composition that the input method ended without a result.
    pub fn take_ended(&self) -> Option<WindowEvent> {
        let ended = self.ended.replace(false) && self.composing.replace(false);
        ended.then(|| WindowEvent::Ime(Ime::Preedit(String::new(), None)))
    }

    fn composed(&self, ime: RawIme) -> Option<WindowEvent> {
        Some(WindowEvent::Ime(match ime {
            RawIme::Preedit(text, _) if text.is_empty() => {
                self.ended.set(true);
                return None;
            }
            RawIme::Preedit(text, at) => {
                self.ended.set(false);
                self.composing.set(true);
                Ime::Preedit(text, at)
            }
            RawIme::Commit(text) => {
                self.waits.set(false);
                self.ended.set(false);
                self.composing.set(false);
                Ime::Commit(text)
            }
            RawIme::Disabled => {
                self.ended.set(true);
                return None;
            }
            RawIme::Enabled => return None,
        }))
    }

    /// An event of `winit` in the words of the renderer.
    pub fn translate(&self, event: Raw) -> Option<WindowEvent> {
        let mods = self.mods.get();
        Some(match event {
            Raw::CloseRequested => WindowEvent::CloseRequested,
            Raw::Destroyed => WindowEvent::Gone,
            Raw::RedrawRequested => {
                // The server keeps nothing of a window that was covered.
                self.lost.set(true);
                self.redraw.set(true);
                return None;
            }
            Raw::Resized(size) => {
                self.told.set(Some((size.width, size.height)));
                self.placed();
                WindowEvent::Resized
            }
            Raw::Moved(_) => {
                self.placed();
                return None;
            }
            Raw::Ime(ime) => return self.composed(ime),
            Raw::ScaleFactorChanged { scale_factor, .. } => {
                self.told.set(None);
                self.server.set_scale(self.xid, scale_factor);
                WindowEvent::Resized
            }
            Raw::ModifiersChanged(state) => {
                self.mods.set(mods_of(state.state()));
                return None;
            }
            Raw::CursorMoved { position, .. } => {
                let at = (position.x, position.y);
                let (x, y) = if self.drags.over_another(self.xid, at, mods) {
                    // Outside, whatever is under the other program there.
                    (-1.0, -1.0)
                } else {
                    at
                };
                WindowEvent::Move { x, y, mods }
            }
            Raw::CursorLeft { .. } => WindowEvent::Leave,
            // They come one by one.
            Raw::DroppedFile(path) => {
                self.dropped.borrow_mut().push(path);
                return None;
            }
            Raw::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                if !down && button == MouseButton::Left && self.drags.drop_outside(self.xid) {
                    // The other program says what became of it.
                    return None;
                }
                let button = match button {
                    MouseButton::Left => Button::Main,
                    MouseButton::Right => Button::Secondary,
                    MouseButton::Middle => Button::Auxiliary,
                    MouseButton::Back if down => return Some(WindowEvent::History(-1)),
                    MouseButton::Forward if down => return Some(WindowEvent::History(1)),
                    _ => return None,
                };
                if down {
                    WindowEvent::Down { button, mods }
                } else {
                    WindowEvent::Up { button, mods }
                }
            }
            Raw::MouseWheel { delta, .. } => {
                let (dx, dy, lines) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (-f64::from(x), -f64::from(y), true),
                    MouseScrollDelta::PixelDelta(d) => (-d.x, -d.y, false),
                };
                WindowEvent::Wheel {
                    dx,
                    dy,
                    lines,
                    mods,
                }
            }
            // The input method has it, and a dead key waits for the next one.
            Raw::KeyboardInput {
                event,
                is_synthetic: true,
                ..
            } if matches!(
                event.logical_key,
                Key::Dead(_) | Key::Named(NamedKey::Process)
            ) =>
            {
                // Whatever waited is done with, unless the result follows at once.
                if self.waits.replace(false) {
                    self.ended.set(true);
                }
                if let Key::Dead(mark) = event.logical_key {
                    self.dead.set(mark);
                }
                WindowEvent::KeyDown {
                    key: "Process".into(),
                    mods,
                    repeat: false,
                }
            }
            // The keys that are down when the window gets the focus were pressed
            // elsewhere, such as the one that closed a dialog.
            Raw::KeyboardInput {
                event,
                is_synthetic: true,
                ..
            } if event.state == ElementState::Pressed => return None,
            Raw::KeyboardInput { event, .. } => {
                let key = key_name(&event.logical_key)?;
                match event.state {
                    ElementState::Pressed => WindowEvent::KeyDown {
                        key,
                        mods,
                        repeat: event.repeat,
                    },
                    ElementState::Released => WindowEvent::KeyUp { key, mods },
                }
            }
            // The second connection tells of the focus: it knows the grab of a
            // menu from a change.
            _ => return None,
        })
    }
}

impl Drop for SoftWindow {
    fn drop(&mut self) {
        self.drags.forget(self.xid);
        self.server.forget(self.xid);
    }
}

impl OsWindow for SoftWindow {
    fn handle(&self) -> u64 {
        self.xid.into()
    }

    fn size(&self) -> (u32, u32) {
        // The server is only asked, and waited for, until it told the size.
        self.told.get().unwrap_or_else(|| {
            let size = self.window.inner_size();
            (size.width, size.height)
        })
    }

    fn scale(&self) -> f64 {
        self.window.scale_factor()
    }

    fn show(&self) {
        if self.shown.replace(true) {
            self.server.command(self.xid, &WindowCommand::Show);
        } else {
            self.opened.set(Some(Instant::now()));
            self.window.set_visible(true);
        }
        self.redraw();
    }

    fn command(&self, command: &WindowCommand) {
        match command {
            WindowCommand::Show => self.show(),
            WindowCommand::Focus => {
                self.show();
                self.server.command(self.xid, command);
            }
            _ => self.server.command(self.xid, command),
        }
    }

    fn set_decorated(&self, on: bool) {
        self.server.set_decorated(self.xid, on);
    }

    fn state(&self) -> WindowState {
        self.server.state(self.xid, self.scale())
    }

    fn outer(&self) -> Rect {
        self.server.outer(self.xid, self.scale())
    }

    fn origin(&self) -> Option<(i32, i32)> {
        self.server.origin(self.xid).map(|(at, _)| at)
    }

    fn set_cursor(&self, icon: CursorIcon) {
        self.window.set_cursor(icon);
    }

    fn text_input(&self, caret: Option<[f64; 4]>) {
        // The first call opens the input method.
        if self.takes_text.replace(caret.is_some()) != caret.is_some() {
            self.window.set_ime_allowed(caret.is_some());
        }
        if let Some([x, y, width, height]) = caret {
            // Input methods put their candidates under this place.
            let at = PhysicalPosition::new(x, y + height);
            let size = PhysicalSize::new(width, height);
            self.window.set_ime_cursor_area(at, size);
        }
    }

    fn start_drag(&self, source: DragSource) -> bool {
        self.drags.start(self.xid, source)
    }

    fn stop_drag(&self) {
        self.drags.stop();
    }

    fn drag_answer(&self, effect: Effect) {
        self.drags.answer(self.xid, effect);
    }

    fn access(&self, access: Access) {
        if let Some(speech) = self.speech.get() {
            speech.tell(access);
        }
    }

    fn rest(&self) {
        self.painter.borrow_mut().rest();
    }

    fn redraw(&self) {
        self.redraw.set(true);
    }

    fn present(&self, scene: &Scene) {
        let (width, height) = self.size();
        let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) else {
            return;
        };
        let mut pixels = self.pixels.borrow_mut();
        let shown = pixels.resize(w, h).and_then(|()| {
            let mut buffer = pixels.buffer_mut()?;
            let mut painter = self.painter.borrow_mut();
            let lost = self.lost.replace(false) || buffer.age() != 1;
            let changed = painter.draw(scene, &mut buffer, (width, height), lost);
            let damage: Vec<_> = changed.iter().filter_map(damage).collect();
            if damage.is_empty() {
                return Ok(());
            }
            let _span = profile::logged(profile::Phase::Present);
            buffer.present_with_damage(&damage)
        });
        profile::log_frame();
        if !self.offscreen {
            let speech = || Speech::new(self.inbox.clone(), self.id);
            self.speech.get_or_init(speech);
        }
        if let Err(e) = shown {
            eprintln!("krate: a window could not be drawn: {e}");
        }
    }

    fn drag(&self, edge: Option<Edge>) -> Result<()> {
        use ResizeDirection as D;
        let taken = match edge {
            None => self.window.drag_window(),
            Some(edge) => self.window.drag_resize_window(match edge {
                Edge::TopLeft => D::NorthWest,
                Edge::Top => D::North,
                Edge::TopRight => D::NorthEast,
                Edge::Left => D::West,
                Edge::Right => D::East,
                Edge::BottomLeft => D::SouthWest,
                Edge::Bottom => D::South,
                Edge::BottomRight => D::SouthEast,
            }),
        };
        taken.map_err(|e| Error::failed(format!("the window manager did not take the window: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_about_to_appear_is_drawn_without_a_pause() {
        let ms = Duration::from_millis;
        assert_eq!(pause(true, Some(ms(5000))), FRAME);
        assert_eq!(pause(false, Some(ms(20))), FRAME);
        assert_eq!(pause(false, Some(ms(5000))), HIDDEN_FRAME);
        assert_eq!(pause(false, None), HIDDEN_FRAME);
    }
}
