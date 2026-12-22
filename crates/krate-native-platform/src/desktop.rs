use std::fmt;
use std::sync::Arc;
use std::thread::{self, ThreadId};

use krate_native_proto::manifest::{ChromeSpec, Features, MemoryProfile};
use tokio::sync::oneshot;

use crate::{Handler, ViewRef};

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
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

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
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// What the platform tells the app. Delivered on the main thread, so the
/// receiver must not block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    WindowClosed(WindowRef),
    /// A page finished loading.
    Loaded {
        window: WindowRef,
        view: ViewRef,
        /// The route, without the origin.
        path: String,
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
    /// Turns the webview's developer tools on.
    pub debug: bool,
    pub memory: MemoryProfile,
    pub features: Features,
    /// Keeps the app running without a window.
    pub keep_alive: bool,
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
}

/// The desktop as the main thread sees it.
pub trait Desktop {
    /// Opens a window with one webview on the app origin.
    fn open_window(&self, options: WindowOptions) -> Result<(WindowRef, ViewRef)>;
    fn close_window(&self, window: WindowRef) -> Result<()>;
    fn set_title(&self, window: WindowRef, title: &str) -> Result<()>;
    fn set_size(&self, window: WindowRef, width: i32, height: i32) -> Result<()>;
    fn navigate(&self, view: ViewRef, path: &str) -> Result<()>;
    /// Runs JavaScript in a page without waiting for a result.
    fn eval(&self, view: ViewRef, js: &str) -> Result<()>;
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

pub(crate) type Job = Box<dyn FnOnce(&dyn Desktop) + Send>;

/// Puts work on the main thread's queue. An implementation drops the job when
/// the loop has ended.
pub(crate) trait Post: Send + Sync {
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
    pub(crate) fn new(queue: Arc<dyn Post>) -> Self {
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
