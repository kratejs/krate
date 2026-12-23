//! What the renderer needs of the windows of a system.
//!
//! This is the seam between the pages and the system they are shown on: nothing
//! outside an implementation of these traits knows a window library, and an
//! implementation knows neither documents nor scripts. It shows pictures and
//! tells about input.
//!
//! Positions and sizes are pixels of the device unless they say otherwise. A
//! position in a window starts at its content, one on the screen at the corner of
//! the desktop.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use krate_doc::tiles::Frame;
use krate_doc::{Button, CursorIcon, Image};
use krate_native_platform::chrome::{Edge, Feature};
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog};
use krate_native_platform::layout::Rect;
use krate_native_platform::screen::Display;
use krate_native_platform::{Options, Result, WindowCommand, WindowRef, WindowState, probe};

/// Makes [`Toolkit::wait`] return and the loop call [`App::turn`]. Any thread
/// may call it.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// One kind of window: the value of `native.rendererWindow` that names it, and
/// how to start its event loop.
pub trait WindowSystem: Sync {
    fn name(&self) -> &'static str;

    /// Whether there is a display to open windows on.
    fn probe(&self) -> probe::Display;

    /// Called once, on the main thread.
    fn start(&self, options: &Options) -> Result<Box<dyn Loop>>;
}

/// An event loop that does not run yet.
pub trait Loop {
    fn toolkit(&self) -> Rc<dyn Toolkit>;

    /// Runs until [`Toolkit::quit`]. It calls `app` for every event, and
    /// [`App::turn`] after events, after a wake-up and when the time it gave has
    /// come.
    fn run(self: Box<Self>, app: Rc<dyn App>) -> Result<()>;
}

/// What the event loop tells. Always on the main thread.
pub trait App {
    /// Does the work that waits. The result is when to call again even if nothing
    /// happens.
    fn turn(&self) -> Option<Instant>;
    fn window(&self, window: WindowRef, event: WindowEvent);
    /// Input for a surface, by its number.
    fn surface(&self, surface: u64, event: SurfaceEvent);
    fn displays_changed(&self);
}

/// Modifier keys, as the `MOD_` bits of `krate_doc`.
pub type Mods = u32;

#[derive(Debug, Clone, PartialEq)]
pub enum WindowEvent {
    /// The window has to be drawn: [`OsWindow::redraw`] asked for it, or the
    /// system lost its content.
    Paint,
    /// The size or the scale changed.
    Resized,
    CloseRequested,
    /// The system destroyed the window.
    Gone,
    Focus(bool),
    /// It was hidden or minimized, or can be seen again.
    Visible(bool),
    Move {
        x: f64,
        y: f64,
        mods: Mods,
    },
    Leave,
    Down {
        button: Button,
        mods: Mods,
    },
    Up {
        button: Button,
        mods: Mods,
    },
    /// A button of the mouse that goes through the history.
    History(i32),
    /// How far the content moves, in lines or in pixels.
    Wheel {
        dx: f64,
        dy: f64,
        lines: bool,
        mods: Mods,
    },
    /// The name of the key is that of the DOM.
    KeyDown {
        key: String,
        mods: Mods,
        repeat: bool,
    },
    KeyUp {
        key: String,
        mods: Mods,
    },
    /// Files of another program. The place is not always known.
    Drop {
        paths: Vec<PathBuf>,
        at: Option<(f64, f64)>,
    },
}

/// Input for a surface. Positions are those on the screen, because the pointer
/// is grabbed while a menu is open.
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceEvent {
    Paint,
    Move(i32, i32),
    /// The button: 1 main, 2 middle, 3 secondary.
    Down(i32, i32, u8),
    Up(i32, i32, u8),
    /// Steps of the wheel, down when positive.
    Wheel(i32, i32, i32),
    Key(String, Mods),
    /// The close button of a dialog.
    Close,
}

/// How a new window is.
#[derive(Debug, Clone)]
pub struct WindowSpec<'a> {
    pub title: &'a str,
    /// In the pixels of a page.
    pub width: i32,
    pub height: i32,
    pub resizable: bool,
    pub decorated: bool,
    /// Never shown: its pages are only for pictures.
    pub offscreen: bool,
    /// The image of the app as PNG.
    pub icon: Option<&'a [u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    Menu,
    /// The list of a select.
    List,
    /// It belongs to a window that takes no input meanwhile.
    Dialog,
}

/// What a window shows, bottom to top. The parts do not overlap.
pub struct Scene {
    /// The color where no part is, as `0x00RRGGBB`.
    pub empty: u32,
    pub parts: Vec<Part>,
}

/// A document in a window.
pub struct Part {
    /// Names the document as long as it is in the window, so that what was drawn
    /// of it can be kept.
    pub key: u64,
    pub area: Rect,
    pub frame: Rc<Frame>,
}

pub trait Toolkit {
    fn waker(&self) -> Waker;
    /// Opens a window that is not shown yet.
    fn open(&self, id: WindowRef, spec: &WindowSpec<'_>) -> Result<Rc<dyn OsWindow>>;
    /// Opens and shows a surface at a place on the screen.
    fn surface(
        &self,
        kind: SurfaceKind,
        owner: Option<&dyn OsWindow>,
        at: Rect,
        title: &str,
    ) -> Option<Rc<dyn Surface>>;
    /// Tells `app` the input of surfaces that has come. Without any it waits for
    /// some, for a wake-up or for the end of `limit`. The input of windows may
    /// wait: this runs while a page shows a dialog.
    fn wait(&self, app: &dyn App, limit: Duration);
    /// The primary one first, in the units positions of windows have.
    fn displays(&self) -> Result<Vec<Display>>;
    /// What docks and panels leave free of the display at a point.
    fn work_area(&self, x: i32, y: i32) -> Rect;
    /// Where the pointer is on the screen.
    fn pointer(&self) -> Option<(i32, i32)>;
    /// Which parts of window chrome there are.
    fn features(&self) -> Vec<Feature>;

    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>>;
    fn clipboard_formats(&self) -> Result<Vec<String>>;
    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()>;

    /// An error when this system has no dialog that chooses files.
    fn can_choose_files(&self) -> Result<()>;
    fn choose_files(
        &self,
        parent: Option<&dyn OsWindow>,
        dialog: &FileDialog,
        answer: Answer<Chosen>,
    );

    /// Ends the loop soon.
    fn quit(&self);
}

/// A window. Dropping the last reference destroys it.
pub trait OsWindow {
    /// The number the system knows it by, 0 without one.
    fn handle(&self) -> u64;
    fn size(&self) -> (u32, u32);
    /// Pixels of the device for each pixel of a page.
    fn scale(&self) -> f64;
    fn show(&self);
    /// Any command but `Close`, `SetDecorated`, `SetPreventClose` and `Release`.
    fn command(&self, command: &WindowCommand);
    fn set_decorated(&self, on: bool);
    fn state(&self) -> WindowState;
    /// The outer edges, in the units of the position in [`Self::state`].
    fn outer(&self) -> Rect;
    /// Where the content is on the screen.
    fn origin(&self) -> Option<(i32, i32)>;
    fn set_cursor(&self, icon: CursorIcon);
    /// A text field of the window got the focus. What only text needs, such as an
    /// input method, may be made ready now.
    fn text_input(&self);
    /// Asks for [`WindowEvent::Paint`]. Many of them come to one.
    fn redraw(&self);
    fn present(&self, scene: &Scene);
    /// Hands the pointer, whose button is down, to the system to move the window,
    /// or to resize it at an edge.
    fn drag(&self, edge: Option<Edge>) -> Result<()>;
}

/// A menu, a list or a dialog. Dropping it takes it away.
pub trait Surface {
    /// Its number in [`App::surface`].
    fn id(&self) -> u64;
    fn put(&self, image: &Image);
    /// Where its content is on the screen.
    fn origin(&self) -> Option<(i32, i32)>;
    /// Takes the pointer and the keyboard, so that a press anywhere reaches it.
    /// False when that is not possible yet, as while a button is down.
    fn grab(&self) -> bool;
    fn ungrab(&self);
    fn focus(&self);
}
