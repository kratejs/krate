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

use accesskit::{ActionRequest, TreeUpdate};
use bytes::Bytes;
use krate_doc::picker::SystemDate;
use krate_doc::editing::transfer::{Allowed, Effect};
use krate_doc::tiles::Frame;
use krate_doc::{Around, Button, Contact, CursorIcon, Image, KeyPress, Swipe};
use krate_native_platform::badge::BadgeChange;
use krate_native_platform::chrome::{
    ActivationPolicy, ChromeChange, ChromeState, Edge, Feature, JumpTask, Look, ShareItems,
    ThumbButton,
};
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::{ListEntry, MenuItem, PageCommand};
use krate_native_platform::page::ZoomKey;
use krate_native_platform::power::{Awake, Sample};
use krate_native_platform::screen::Display;
use krate_native_platform::shortcut::Shortcut;
use krate_native_platform::theme::{Appearance, Source};
use krate_native_platform::tray::TrayIcon;
use krate_native_platform::{
    Error, Event, Options, Result, WindowCommand, WindowRef, WindowState, probe,
};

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
    /// What the system tells of the machine or the app, and not of a window.
    fn system(&self, _: Event) {}
    /// Shows a key to the page with the keyboard before the menus of the system
    /// get it. True when a listener of the page took it.
    fn key_first(&self, _: WindowRef, _: &KeyPress) -> bool {
        false
    }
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
    /// Scrolling by a system that knows of fingers, in pixels of the device.
    Swipe(Swipe, Mods),
    /// Two fingers on a trackpad moved apart by this part of their distance.
    Pinch(f64, Mods),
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
    /// A key went down, from a system that tells more of it than its name.
    Press(KeyPress),
    Release(KeyPress),
    /// What the system does for a key that a page has seen already: commands of
    /// its key bindings, such as `moveWordLeft:`.
    Commands(Vec<String>),
    /// An item of a menu of the system, for what has the keyboard.
    Edit(PageCommand),
    Zoom(ZoomKey),
    /// A finger or a pen, at a place in the window. The mouse is told as before.
    Contact {
        x: f64,
        y: f64,
        contact: Contact,
        mods: Mods,
    },
    /// The system took the pointer while buttons were down. They will not go up.
    PressLost,
    /// The button in this slot of the taskbar thumbnail was clicked.
    Thumb(usize),
    /// The sheet of the window has gone.
    SheetEnded,
    /// The button for a new tab.
    NewTab,
    /// Files of another program. The place is not always known.
    Drop {
        paths: Vec<PathBuf>,
        at: Option<(f64, f64)>,
    },
    /// Another program drags something over the window, or this app does, on a system
    /// that tells of its own drags like that. The window answers it with what
    /// [`OsWindow::drag_answer`] was told.
    DragOver {
        x: f64,
        y: f64,
        mods: Mods,
        /// The formats there are, by their MIME names.
        types: Vec<String>,
        allowed: Allowed,
    },
    /// It left the window, or was given up.
    DragLeave,
    /// It was dropped, where the last [`WindowEvent::DragOver`] was.
    DragDrop {
        x: f64,
        y: f64,
        mods: Mods,
        data: Vec<Entry>,
    },
    /// The drag that [`OsWindow::start_drag`] took has ended elsewhere with this.
    DragDone(Effect),
    /// What an input method does to the text field that has the focus. The window
    /// tells nothing of the kind while [`OsWindow::text_input`] said there is none.
    Ime(Ime),
    /// An assistive technology began to listen to the window, or none does any
    /// more. After `true` the renderer calls [`OsWindow::access`], first with all
    /// of the tree and then with what changed.
    Access(bool),
    /// What an assistive technology asks for.
    AccessAction(ActionRequest),
}

/// An input method at work.
#[derive(Debug, Clone, PartialEq)]
pub enum Ime {
    /// The text that is composed now, and what of it the input method marks or
    /// where its caret is, in bytes. An empty text ends the composition without
    /// a result.
    Preedit(String, Option<(usize, usize)>),
    /// The result, which takes the place of what was composed.
    Commit(String),
    /// Selects these bytes of the text last told with [`OsWindow::text_around`],
    /// which what comes next takes the place of: an accent for a letter, or
    /// words that are converted again.
    Select(std::ops::Range<usize>),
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

/// For the adapter of AccessKit that the window has.
#[derive(Debug, Clone)]
pub struct Access {
    /// The positions are pixels of the device from the corner of the content.
    pub update: TreeUpdate,
    /// Whether the keyboard is in the window or in a menu or dialog of it, whose
    /// parts are in the tree of the window. The adapter is told this instead of
    /// the focus the system reports.
    pub focused: bool,
}

/// What a page drags, for other programs.
#[derive(Debug, Clone)]
pub struct DragSource {
    pub entries: Vec<Entry>,
    pub allowed: Allowed,
    /// What goes with the pointer, and where in it the pointer is, in pixels of the
    /// device.
    pub image: Option<Image>,
    pub hot: (i32, i32),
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
    /// A tooltip: it takes neither the pointer nor the keyboard.
    Tip,
}

/// What a window shows, bottom to top. The parts do not overlap.
pub struct Scene {
    /// The color where no part is, as `0x00RRGGBB`.
    pub empty: u32,
    pub parts: Vec<Part>,
    /// The window shows what is behind it where nothing is painted. The pixels
    /// then have premultiplied alpha, `0xAARRGGBB`.
    pub clear: bool,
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
    /// Tells `app` the input of surfaces that has come, and [`WindowEvent::Access`]
    /// and [`WindowEvent::AccessAction`]. Without any it waits for some, for a
    /// wake-up or for the end of `limit`. The input of windows may wait: this runs
    /// while a page shows a dialog.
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

    // What only some systems have, or do through their windows. The methods are
    // those of `Native`.

    /// Menus of the system. Without them the renderer draws its own.
    fn menus(&self) -> Option<&dyn SystemMenus> {
        None
    }
    /// Messages of the system. Without them the renderer draws its own.
    fn dialogs(&self) -> Option<&dyn SystemDialogs> {
        None
    }
    fn app_features(&self) -> &'static [Feature] {
        &[]
    }
    /// Whether the user asked the system for less motion.
    fn reduced_motion(&self) -> bool {
        reduced_motion_of_system()
    }
    fn appearance(&self) -> Result<Appearance> {
        Err(Error::Unsupported("the theme of the system".into()))
    }
    /// Whether scrollbars are always there and take room, rather than showing
    /// over the content while it scrolls.
    fn classic_scrollbars(&self) -> bool {
        classic_scrollbars_of_system()
    }
    /// Dresses every window, also those that come later.
    fn set_theme(&self, _source: Source, _dark: bool) {}
    fn set_tray(&self, _: Option<&TrayIcon>) -> Result<()> {
        Err(Error::Unsupported("a tray icon".into()))
    }
    fn change_badge(&self, _: &BadgeChange) -> Result<()> {
        Err(Error::Unsupported("a badge on the app icon".into()))
    }
    fn set_activation_policy(&self, _: ActivationPolicy) -> Result<()> {
        Err(Feature::Dock.missing())
    }
    fn take_shortcut(&self, _name: &str, _: &Shortcut) -> Result<()> {
        Err(Error::Unsupported("a global shortcut".into()))
    }
    fn give_shortcut(&self, _name: &str) {}
    fn set_jump_list(&self, _: &[JumpTask]) -> Result<()> {
        Err(Feature::JumpList.missing())
    }
    /// The family of `system-ui`, where the language of the system decides it.
    fn ui_font(&self) -> Option<String> {
        None
    }
    fn power(&self) -> Result<Sample> {
        Err(Error::Unsupported("power information".into()))
    }
    fn stay_awake(&self, _reason: &str, _display: bool) -> Result<Awake> {
        Err(Error::Unsupported("keeping the machine awake".into()))
    }

    /// Ends the loop soon.
    fn quit(&self);
}

/// Hears which item of a menu was chosen, by its number in the order of the tree
/// without separators and items that open a menu, and the mark it has now. It
/// may hear it after the call that shows the menu has returned.
pub type Picked = Box<dyn Fn(usize, bool)>;

/// Windows has classic bars, as Chromium and so WebView2 draw them. Linux has
/// the overlay bars of GTK, as WebKitGTK, the webview shell's engine, does,
/// unless GTK is told otherwise. macOS answers in its own toolkit.
pub fn classic_scrollbars_of_system() -> bool {
    match std::env::var("KRATE_SCROLLBARS").as_deref() {
        Ok("classic") => return true,
        Ok("overlay") => return false,
        _ => {}
    }
    if cfg!(windows) {
        return true;
    }
    if cfg!(target_os = "macos") {
        return false;
    }
    if std::env::var("GTK_OVERLAY_SCROLLING").is_ok_and(|v| v == "0") {
        return true;
    }
    gtk_settings().is_some_and(|ini| gtk_off(&ini, "gtk-overlay-scrolling"))
}

/// Linux has the setting of GTK, as WebKitGTK follows it. Windows and macOS
/// answer in their own toolkits.
pub fn reduced_motion_of_system() -> bool {
    !cfg!(any(windows, target_os = "macos"))
        && gtk_settings().is_some_and(|ini| gtk_off(&ini, "gtk-enable-animations"))
}

fn gtk_settings() -> Option<String> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")));
    config.and_then(|dir| std::fs::read_to_string(dir.join("gtk-3.0/settings.ini")).ok())
}

fn gtk_off(ini: &str, name: &str) -> bool {
    ini.lines().any(|line| {
        line.split_once('=').is_some_and(|(key, value)| {
            key.trim() == name && matches!(value.trim(), "0" | "false")
        })
    })
}

/// Menus the system shows. The keys of the bar come as [`App::system`] with
/// `Event::Menu`, like its clicks.
pub trait SystemMenus {
    /// Shows the menus of the app, in the one bar there is.
    fn set_bar(&self, items: &[MenuItem]) -> Result<()>;
    /// Pops a menu up at a place in a window, in pixels of a page from the corner
    /// of the content, or at the pointer. It may run an event loop meanwhile.
    fn popup(
        &self,
        window: &dyn OsWindow,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
        picked: Picked,
    );
    /// The list of a select, over that. The number is that of the entry.
    fn list(&self, window: &dyn OsWindow, entries: &[ListEntry], over: Rect, picked: Picked);
}

/// Messages the system shows.
pub trait SystemDialogs {
    fn message(&self, over: Option<&dyn OsWindow>, _: &MessageDialog, _: Answer<Pressed>);
    /// Whether [`Self::ask`] is there. Without it the renderer draws what a page
    /// asks.
    fn asks(&self) -> bool {
        true
    }
    /// The same for a page that waits: this runs an event loop until the user is
    /// done. With a text it has a field for one, and gives what is in that.
    fn ask(&self, _: &MessageDialog, text: Option<&str>) -> (Pressed, String);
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
    /// Makes a window that looks like `old` look like `new`.
    fn set_look(&self, old: &Look, new: &Look) -> Result<()> {
        if old.title_bar.is_custom() != new.title_bar.is_custom() {
            self.set_decorated(!new.title_bar.is_custom());
        }
        Ok(())
    }
    /// Changes what this system does in another way.
    fn read_chrome(&self, _state: &mut ChromeState) {}
    /// The smallest content, in the pixels of a page. Called when it changed.
    fn set_min_size(&self, _width: i32, _height: i32) {}
    fn state(&self) -> WindowState;
    /// The outer edges, in the units of the position in [`Self::state`].
    fn outer(&self) -> Rect;
    /// Where the content is on the screen.
    fn origin(&self) -> Option<(i32, i32)>;
    fn set_cursor(&self, icon: CursorIcon);
    /// The tooltip of what the pointer is over, told as it moves. True when the
    /// system shows it; otherwise the renderer draws one in a [`Toolkit::surface`].
    fn tooltip(&self, _text: Option<&str>) -> bool {
        false
    }
    /// Shows the date picker of the system at a place in the content, in the
    /// units positions of windows have, and tells what is chosen. False where
    /// there is none; the renderer then draws one in a [`Toolkit::surface`].
    fn date_picker(&self, _date: &SystemDate, _over: Rect, _picked: Box<dyn Fn(f64)>) -> bool {
        false
    }
    /// Whether keys go to a text field now, and where its caret is: x, y, width
    /// and height from the corner of the content. What only text needs, such as an
    /// input method, may be made ready at the first call; it works only while there
    /// is a caret, and puts its candidates there. Called when it changed.
    fn text_input(&self, caret: Option<[f64; 4]>);
    /// The text about the caret, for an input method that asks. Told when it
    /// changed, and not while something is composed.
    fn text_around(&self, _around: Option<&Around>) {}
    /// The keyboard is in a field for a password of a window that is in front, or
    /// is not any more: a system that can keeps other programs from reading keys.
    fn secure_input(&self, _on: bool) {}
    /// A page came to rest after it was loaded, or the window after it showed many
    /// pictures: what was kept of the earlier ones can go.
    fn rest(&self) {}
    /// Asks for [`WindowEvent::Paint`]. Many of them come to one.
    fn redraw(&self);
    fn present(&self, scene: &Scene);
    /// The accessibility tree of the window, or changes of it. Only called after
    /// [`WindowEvent::Access`] said that somebody listens.
    fn access(&self, _access: Access) {}
    /// Hands the pointer, whose button is down, to the system to move the window,
    /// or to resize it at an edge.
    fn drag(&self, edge: Option<Edge>) -> Result<()>;

    /// Moves the window by device pixels, for a finger on a drag region: the loop of
    /// the system follows only a mouse. False when the window cannot be moved so.
    fn move_by(&self, _dx: i32, _dy: i32) -> bool {
        false
    }

    /// A page has begun to drag something with the button that is down. The window goes on
    /// telling where the pointer is, and takes what is dragged to other programs; when it
    /// is dropped there, [`WindowEvent::DragDone`] says so. False when it cannot.
    fn start_drag(&self, _: DragSource) -> bool {
        false
    }
    /// The drag that began here is over: it was dropped in a page, or given up.
    fn stop_drag(&self) {}
    /// What a drop would do where the last [`WindowEvent::DragOver`] was.
    fn drag_answer(&self, _: Effect) {}

    // Chrome of the system. The methods are those of `Native`.

    /// Any change that has no method here.
    fn change_chrome(&self, change: &ChromeChange) -> Result<()> {
        Err(Error::Unsupported(format!("{change:?}")))
    }
    fn set_thumbs(&self, _: &[ThumbButton]) -> Result<()> {
        Err(Feature::ThumbButtons.missing())
    }
    fn title_bar_double_click(&self) -> bool {
        false
    }
    fn set_tabbing(&self, _id: &str, _mode: &str) {}
    fn tabs(&self) -> Vec<WindowRef> {
        Vec::new()
    }
    fn begin_sheet(&self, _child: WindowRef) {}
    fn end_sheet(&self, _child: WindowRef) {}
    fn share(&self, _: &ShareItems) {}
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

#[cfg(test)]
mod tests {
    use super::gtk_off;

    #[test]
    fn a_setting_of_gtk_that_is_off() {
        let ini = "[Settings]\ngtk-enable-animations = 0\ngtk-overlay-scrolling=true\n";
        assert!(gtk_off(ini, "gtk-enable-animations"));
        assert!(!gtk_off(ini, "gtk-overlay-scrolling"));
    }
}
