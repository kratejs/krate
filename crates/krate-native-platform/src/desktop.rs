use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, ThreadId};

use bytes::Bytes;
use krate_native_proto::manifest::{ChromeSpec, Features, MemoryProfile};
use serde::Serialize;
use tokio::sync::oneshot;

use crate::backend::Renderer;
use crate::badge::BadgeChange;
use crate::chrome::{
    ActivationPolicy, ChromeChange, ChromeEventKind, ChromeState, Feature, JumpTask, ShareItems,
};
use crate::clipboard::Entry;
use crate::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use crate::download::{ChooseDownload, Download};
use crate::engine::{DevTools, Endpoint, Extensions};
use crate::layout::{Layout, Placement, Rect};
use crate::memstat::WebProcess;
use crate::menu::{ContextClick, ContextOf, ContextPolicy, MenuItem, PageCommand};
use crate::page::{FindEvent, FindOptions, PdfOptions};
use crate::permission::DecidePermission;
use crate::power::{Awake, PowerEvent, Sample};
use crate::remote::{Judge, Policy, Remote, RemoteEvent};
use crate::screen::Display;
use crate::shortcut::Shortcut;
use crate::site::{Cookie, SiteData};
use crate::theme::{Appearance, Source};
use crate::tray::{TrayEvent, TrayIcon};
use crate::{Handler, Picture, ViewRef};

/// Names one window of this process. The platform never reuses one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowRef(pub u64);

/// What the platform could not do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The operating system or the engine lacks the feature.
    Unsupported(String),
    /// The window or view is gone.
    Closed,
    /// The user does not allow it. The message says how to change that.
    Denied(String),
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The answer to [`Desktop::query`].
pub type Queried = std::result::Result<String, String>;

impl Error {
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "{what} is not supported here"),
            Self::Closed => f.write_str("the window is closed"),
            Self::Denied(message) | Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowEventKind {
    /// The user wants to close a window that prevents it.
    CloseRequested,
    Closed,
    Focus,
    Blur,
    /// The window gave its webviews up.
    Released,
    /// It has them again.
    Restored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ViewEventKind {
    /// Never sent by the platform: who adds a view tells of it, once the view
    /// has a name.
    Added,
    /// Taken out with [`Desktop::remove_view`].
    Removed,
    /// A page finished loading.
    Navigated,
    /// Closed by its page or with its window.
    Closed,
}

/// What the platform tells the app. Delivered on the main thread, so the
/// receiver must not block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Window {
        window: WindowRef,
        kind: WindowEventKind,
    },
    /// The events of a window's views come before that it closed.
    View {
        view: ViewRef,
        kind: ViewEventKind,
        /// The route, without the origin, of a page that was loaded.
        path: String,
    },
    /// Files dropped on a view, at a position in it.
    FilesDropped {
        view: ViewRef,
        paths: Vec<PathBuf>,
        x: i32,
        y: i32,
    },
    /// The system asks a running app to open files, or addresses of the
    /// schemes it is registered for. Only macOS asks this way; elsewhere they
    /// are arguments of a second start.
    Opened {
        files: Vec<PathBuf>,
        urls: Vec<String>,
    },
    /// The user clicked the icon of an app that shows no window. macOS only.
    Reopened,
    /// A menu item was clicked.
    Menu {
        id: String,
        /// The window of the menu.
        window: Option<WindowRef>,
        /// The new state of a check or radio item.
        checked: bool,
    },
    Tray(TrayEvent),
    Download(Download),
    Find(FindEvent),
    /// The keys of a shortcut were pressed, in whatever program.
    Shortcut {
        id: String,
    },
    /// A right click in a view whose context menu is up to the app.
    ContextMenu {
        view: ViewRef,
        click: ContextClick,
    },
    Chrome {
        window: WindowRef,
        kind: ChromeEventKind,
        /// The button of a thumbnail that was clicked.
        id: String,
    },
    /// A display came, went or changed.
    DisplaysChanged,
    /// Sleep or the screen lock, on systems that tell the main thread.
    Power(PowerEvent),
    /// The system may be light or dark now, on systems that tell the main
    /// thread.
    ThemeChanged,
    /// The process that shows a view is gone, or hangs. The view is empty
    /// until it is loaded again.
    ViewCrashed {
        view: ViewRef,
        /// `crashed`, `killed`, `out-of-memory`, `unresponsive` or `unknown`.
        reason: &'static str,
    },
    /// A view with a page of the web, for which
    /// [`ViewEventKind::Navigated`] names the whole address.
    Remote {
        view: ViewRef,
        event: RemoteEvent,
    },
    /// A page tried to leave the app origin and was stopped.
    NavigationBlocked {
        view: ViewRef,
        url: String,
    },
}

pub struct Options {
    /// The reverse-DNS id of the app.
    pub app_id: String,
    pub handler: Arc<dyn Handler>,
    /// Runs the handler.
    pub runtime: tokio::runtime::Handle,
    pub on_event: Box<dyn Fn(&dyn Desktop, Event)>,
    /// Finds the place for a file a page downloads.
    pub choose_download: ChooseDownload,
    /// Decides whether a page may use the camera and the like.
    pub decide_permission: DecidePermission,
    /// Decides about certificates and logins of pages of the web.
    pub judge: Judge,
    /// Turns the webview's developer tools on.
    pub debug: bool,
    pub memory: MemoryProfile,
    pub features: Features,
    /// Lets tools of developers attach at this port of the machine.
    pub remote_port: Option<u16>,
    /// The app has extensions of the browser.
    pub extensions: bool,
    /// Keeps the app running without a window.
    pub keep_alive: bool,
    /// Starts without a dock icon and a menu bar. macOS only.
    pub agent: bool,
    /// The PNG image of the app: on its windows, and in the dock when the
    /// program is in no bundle.
    pub icon: Option<Vec<u8>>,
    pub renderer: Renderer,
}

#[derive(Debug, Clone, Default)]
pub struct WindowOptions {
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub resizable: bool,
    /// The route to open.
    pub path: String,
    pub chrome: ChromeSpec,
    /// Out of the user's sight, for pictures of its page.
    pub offscreen: bool,
    /// Shows a page of the web and nothing of the app. The path does not
    /// count then.
    pub remote: Option<Policy>,
}

#[derive(Debug, Clone)]
pub struct ViewOptions {
    /// The route to open.
    pub path: String,
    /// The view whose space it shares.
    pub beside: ViewRef,
    pub at: Placement,
    /// As for a window.
    pub remote: Option<Policy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub minimized: bool,
    pub fullscreen: bool,
    pub always_on_top: bool,
    pub decorated: bool,
    pub visible: bool,
    pub focused: bool,
    pub title: String,
}

/// What a window can be told to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowCommand {
    /// Closes the window even when it prevents closing.
    Close,
    SetTitle(String),
    SetSize(i32, i32),
    SetPosition(i32, i32),
    SetAlwaysOnTop(bool),
    SetFullscreen(bool),
    /// Another way to say `TitleBar::Native` or `TitleBar::None`.
    SetDecorated(bool),
    /// Turns the close button into [`WindowEventKind::CloseRequested`].
    SetPreventClose(bool),
    Minimize,
    Maximize,
    /// Undoes minimize, maximize and fullscreen.
    Restore,
    /// Raises the window and gives it the keyboard.
    Focus,
    Show,
    Hide,
    /// Hides the window and frees its webviews. `Show` and `Focus` bring the
    /// pages back where they were.
    Release,
}

/// The desktop as the main thread sees it.
pub trait Desktop {
    /// Opens a window with one webview on the app origin, or on the web.
    fn open_window(&self, options: WindowOptions) -> Result<(WindowRef, ViewRef)>;
    fn control(&self, window: WindowRef, command: WindowCommand) -> Result<()>;
    fn window_state(&self, window: WindowRef) -> Result<WindowState>;
    /// The window with its title bar, in the units of [`Self::displays`].
    fn window_frame(&self, window: WindowRef) -> Result<Rect>;
    /// The displays, the primary one first. There is always one.
    fn displays(&self) -> Result<Vec<Display>>;
    /// Splits the space of a view to show another one.
    fn add_view(&self, window: WindowRef, options: ViewOptions) -> Result<ViewRef>;
    /// Any view but the first of a window.
    fn remove_view(&self, view: ViewRef) -> Result<()>;
    fn focus_view(&self, view: ViewRef) -> Result<()>;
    /// The route a view shows, or the address of a page of the web.
    fn view_path(&self, view: ViewRef) -> Result<String>;
    /// Rearranges a window. The layout names each of its views once.
    fn set_layout(&self, window: WindowRef, layout: Layout<ViewRef>) -> Result<()>;
    /// Answers once every page of the app in the window has the size of its
    /// view, at once when that is so or when the window cannot be seen. A page
    /// that hangs is left behind after a second. The events of views that come
    /// and go keep their place among the answers.
    fn when_settled(&self, _window: WindowRef, answer: Answer<()>) {
        answer(());
    }
    /// The layout with the dividers where the user has them.
    fn layout(&self, window: WindowRef) -> Result<Layout<ViewRef>>;
    /// Shows another page. For one of the web `path` is an address that the
    /// policy of the view has to allow.
    fn navigate(&self, view: ViewRef, path: &str) -> Result<()>;
    /// Loads the page of a view again, in a new process when it has none.
    fn reload(&self, view: ViewRef) -> Result<()> {
        let path = self.view_path(view)?;
        self.navigate(view, &path)
    }
    /// Runs JavaScript in a page of the app without waiting for a result. A
    /// page of the web refuses it.
    fn eval(&self, view: ViewRef, js: &str) -> Result<()>;

    /// Evaluates a JavaScript expression in a page of the app, awaits it when it
    /// is a promise, and gives the value as JSON or what went wrong. For the
    /// tests of an app. A webview refuses: the shell sends its page a script
    /// that brings the value back.
    fn query(&self, view: ViewRef, expression: &str, answer: Answer<Queried>) -> Result<()> {
        let _ = (view, expression, answer);
        Err(Error::Unsupported("a direct query".into()))
    }
    /// Shows a dialog that chooses files. The answer comes when the user
    /// gives it.
    fn file_dialog(
        &self,
        parent: Option<WindowRef>,
        dialog: FileDialog,
        answer: Answer<Chosen>,
    ) -> Result<()>;
    fn message_dialog(
        &self,
        parent: Option<WindowRef>,
        dialog: MessageDialog,
        answer: Answer<Pressed>,
    ) -> Result<()>;

    /// Gives every window, open or not yet, this menu bar.
    fn set_app_menu(&self, items: Vec<MenuItem>) -> Result<()>;
    /// Shows a menu at a position in a window, or at the pointer.
    fn popup_menu(
        &self,
        window: WindowRef,
        items: Vec<MenuItem>,
        at: Option<(i32, i32)>,
    ) -> Result<()>;
    fn set_context_menu(&self, of: ContextOf, policy: ContextPolicy) -> Result<()>;
    /// Runs a command in the view of a window that showed the last context
    /// menu, or in its first one.
    fn page_command(&self, window: WindowRef, command: PageCommand) -> Result<()>;

    /// Reads one format; see [`crate::clipboard`]. The program that owns the
    /// clipboard may take its time to answer.
    fn read_clipboard(&self, format: &str, answer: Answer<Option<Bytes>>) -> Result<()>;
    fn clipboard_formats(&self, answer: Answer<Vec<String>>) -> Result<()>;
    /// Replaces the clipboard with all of these formats at once; none empties
    /// it.
    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()>;

    fn chrome(&self, window: WindowRef) -> Result<ChromeState>;
    fn change_chrome(&self, window: WindowRef, change: ChromeChange) -> Result<()>;
    /// The windows in the tab group of a window, in the order of the tabs.
    fn tabs(&self, window: WindowRef) -> Result<Vec<WindowRef>> {
        let _ = window;
        Err(Feature::Tabs.missing())
    }
    /// Which of [`Feature::JumpList`], [`Feature::Share`] and
    /// [`Feature::Dock`] there are.
    fn app_features(&self) -> &'static [Feature] {
        &[]
    }
    /// Replaces the tasks in the jump list; none empties it.
    fn set_jump_list(&self, tasks: Vec<JumpTask>) -> Result<()> {
        let _ = tasks;
        Err(Feature::JumpList.missing())
    }
    /// Shows the share menu on a window and does not wait for the choice.
    fn share(&self, window: WindowRef, items: ShareItems) -> Result<()> {
        let _ = (window, items);
        Err(Feature::Share.missing())
    }
    /// Shows or changes the tray icon; `None` takes it away. See
    /// [`crate::tray::Tray`].
    fn set_tray(&self, icon: Option<TrayIcon>) -> Result<()> {
        let _ = icon;
        Err(Error::Unsupported("a tray icon".into()))
    }
    /// Changes the icon of the app in the dock or taskbar. See
    /// [`crate::badge::Badge`].
    fn change_badge(&self, change: BadgeChange) -> Result<()> {
        let _ = change;
        Err(Error::Unsupported("a badge on the app icon".into()))
    }
    /// Takes keys in every program. See [`crate::shortcut::Shortcuts`].
    fn register_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        let _ = (name, keys);
        Err(Error::Unsupported("a global shortcut".into()))
    }
    fn unregister_shortcut(&self, name: &str) -> Result<()> {
        let _ = name;
        Ok(())
    }
    fn zoom(&self, view: ViewRef) -> Result<f64>;
    /// Sets the zoom, which the view keeps when it is released and shown again.
    fn set_zoom(&self, view: ViewRef, zoom: f64) -> Result<()>;
    /// Highlights a match. [`Event::Find`] tells how many there are.
    fn find(&self, view: ViewRef, text: &str, options: FindOptions) -> Result<()>;
    fn stop_find(&self, view: ViewRef) -> Result<()>;
    /// Makes a picture of what a view shows, or of the `whole` page where the
    /// engine can.
    fn capture(&self, view: ViewRef, whole: bool, answer: Answer<Result<Picture>>) -> Result<()>;
    /// Prints a page to a PDF file.
    fn print_pdf(
        &self,
        view: ViewRef,
        options: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()>;
    /// Asks for the print dialog of the system and does not wait for the user.
    fn print(&self, view: ViewRef) -> Result<()>;
    /// Whether there was such a download.
    fn cancel_download(&self, id: u64) -> bool;
    /// The cookies that are sent to an address.
    fn cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()>;
    fn set_cookie(&self, url: &str, cookie: &Cookie, answer: Answer<Result<()>>) -> Result<()>;
    /// Removes the cookies of this name that are sent to an address.
    fn delete_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()>;
    fn clear_site_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()>;
    /// See [`crate::theme::Theme`].
    fn appearance(&self) -> Result<Appearance> {
        Err(Error::Unsupported("the theme of the system".into()))
    }
    /// Dresses title bars, menus and dialogs. `dark` is what the choice comes
    /// to with the system as it is.
    fn set_theme(&self, source: Source, dark: bool) -> Result<()>;
    /// See [`crate::power::Power`].
    fn power(&self) -> Result<Sample> {
        Err(Error::Unsupported("power information".into()))
    }
    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        let _ = (reason, display);
        Err(Error::Unsupported("keeping the machine awake".into()))
    }
    fn set_activation_policy(&self, policy: ActivationPolicy) -> Result<()> {
        let _ = policy;
        Err(Feature::Dock.missing())
    }

    /// The processes of the engine, and what keeps some of them unknown.
    fn web_processes(&self) -> (Vec<(u32, WebProcess)>, Vec<String>);
    /// Where remote tools can attach, if the options ask for it.
    fn endpoint(&self) -> Option<Endpoint> {
        None
    }
    fn devtools(&self) -> Option<&dyn DevTools> {
        None
    }
    /// `None` also when the options say that the app has none.
    fn extensions(&self) -> Option<&dyn Extensions> {
        None
    }

    /// Pages of the web, where the engine can keep them apart.
    fn remote(&self) -> Option<&dyn Remote> {
        None
    }

    /// Ends the event loop.
    fn quit(&self);
}

/// The event loop has ended, so nothing runs on the main thread any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the app is quitting")
    }
}

impl std::error::Error for Stopped {}

impl From<Stopped> for Error {
    fn from(s: Stopped) -> Self {
        Self::Failed(s.to_string())
    }
}

pub type Job = Box<dyn FnOnce(&dyn Desktop) + Send>;

/// Puts work on the main thread's queue. An implementation drops the job when
/// the loop has ended.
pub trait Post: Send + Sync {
    fn post(&self, job: Job);
}

/// Reaches the main thread from any other.
#[derive(Clone)]
pub struct AppHandle {
    queue: Arc<dyn Post>,
    main: ThreadId,
}

impl AppHandle {
    /// Must be called on the main thread.
    pub fn new(queue: Arc<dyn Post>) -> Self {
        Self {
            queue,
            main: thread::current().id(),
        }
    }

    pub fn is_main_thread(&self) -> bool {
        thread::current().id() == self.main
    }

    /// Runs `job` on the main thread and does not wait for it.
    pub fn post(&self, job: impl FnOnce(&dyn Desktop) + Send + 'static) {
        self.queue.post(Box::new(job));
    }

    /// Runs `job` on the main thread and returns its result.
    pub async fn call<T: Send + 'static>(
        &self,
        job: impl FnOnce(&dyn Desktop) -> T + Send + 'static,
    ) -> std::result::Result<T, Stopped> {
        let (tx, rx) = oneshot::channel();
        self.post(move |desktop| {
            // The caller may have been canceled.
            let _ = tx.send(job(desktop));
        });
        rx.await.map_err(|_| Stopped)
    }

    pub fn quit(&self) {
        self.post(|desktop| desktop.quit());
    }
}
