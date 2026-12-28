//! Shows a build's progress on the terminal: a tree below everything the
//! build prints, redrawn in place and gone when it ends.
//!
//! One thread writes to the terminal while the tree is up. Lines the build
//! prints (krate_diag::console) wait for its next frame, which puts them
//! above the tree in the same write. Between frames the cursor stands at the
//! start of the tree, so clearing from there to the end of the screen
//! removes the tree whatever the terminal's size has become.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use krate_diag::console::{self, Stream};
use krate_diag::{progress, term};

use crate::tree::{Style, render};

/// Builds shorter than this show no tree.
const DELAY: Duration = Duration::from_millis(150);
const FRAME: Duration = Duration::from_millis(67);

/// Begins and ends what the terminal shows at once.
const SYNC: &str = "\x1b[?2026h";
const SHOW: &str = "\x1b[?2026l";
const HIDE_CURSOR: &str = "\x1b[?25l";
const CURSOR: &str = "\x1b[?25h";
const CLEAR: &str = "\x1b[J";

#[derive(Default)]
struct State {
    /// The tree is on the screen.
    drawn: bool,
    lines: Vec<String>,
    /// Lines printed since the last frame.
    pending: String,
    stop: bool,
}

struct Painter {
    state: Mutex<State>,
    wake: Condvar,
    style: Style,
}

/// The display in use, for the signal and panic handlers.
static ACTIVE: Mutex<Weak<Painter>> = Mutex::new(Weak::new());

/// A progress display. Dropping it removes the tree.
pub struct Display(Option<Running>);

struct Running {
    painter: Arc<Painter>,
    thread: Option<JoinHandle<()>>,
    // Dropped in this order once the thread is done.
    _lines: console::Redirect,
    _progress: progress::Listener,
    _console: krate_dev::devlog::Direct,
}

/// A display for one build; one that shows nothing with `--simple` or where
/// a tree cannot be drawn.
pub fn start(simple: bool) -> Display {
    if simple || !term::caps().live() {
        return Display(None);
    }
    // Lines reach the run log through this display, not through its pipes.
    let direct = krate_dev::devlog::direct();
    let painter = Arc::new(Painter {
        state: Mutex::default(),
        wake: Condvar::new(),
        style: Style {
            unicode: term::caps().err.unicode,
            color: term::caps().err.color,
        },
    });
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Arc::downgrade(&painter);
    }
    let progress = progress::listen();
    let to = painter.clone();
    let lines = console::redirect(move |stream, text| to.print(stream, text));
    let run = painter.clone();
    let thread = std::thread::Builder::new()
        .name("krate-progress".into())
        .spawn(move || run.paint())
        .ok();
    Display(Some(Running {
        painter,
        thread,
        _lines: lines,
        _progress: progress,
        _console: direct,
    }))
}

impl Drop for Running {
    fn drop(&mut self) {
        self.painter.lock().stop = true;
        self.painter.wake.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.painter.clear();
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        self.0 = None;
    }
}

impl Painter {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn paint(&self) {
        let state = self.lock();
        let (state, _) = self
            .wake
            .wait_timeout_while(state, DELAY, |s| !s.stop)
            .unwrap_or_else(|e| e.into_inner());
        if state.stop {
            return;
        }
        drop(state);
        restore_on_exit();
        loop {
            let (cols, rows) = term::size().unwrap_or((80, 24));
            let lines = render(&progress::snapshot(), cols, rows, self.style);
            let mut s = self.lock();
            if s.stop {
                return;
            }
            if !s.drawn || !s.pending.is_empty() || s.lines != lines {
                s.frame(lines);
            }
            drop(
                self.wake
                    .wait_timeout_while(s, FRAME, |s| !s.stop)
                    .unwrap_or_else(|e| e.into_inner()),
            );
        }
    }

    /// Prints text of the build: above the tree with the next frame, or
    /// right away when there is no tree.
    fn print(&self, stream: Stream, text: &str) {
        krate_dev::devlog::mirror(text);
        let mut s = self.lock();
        if s.drawn {
            s.pending.push_str(text);
        } else {
            // Not through the console: its text comes here, and waits for
            // this lock.
            console::raw(stream, text);
        }
    }

    fn clear(&self) {
        self.lock().clear();
    }
}

impl State {
    fn frame(&mut self, lines: Vec<String>) {
        let mut out = String::from(SYNC);
        if !self.drawn {
            out.push_str(HIDE_CURSOR);
        }
        out.push_str(CLEAR);
        let pending = std::mem::take(&mut self.pending);
        out.push_str(&pending);
        // The tree starts on a line of its own.
        if !pending.is_empty() && !pending.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&lines.join("\n"));
        out.push('\r');
        if lines.len() > 1 {
            out.push_str(&format!("\x1b[{}A", lines.len() - 1));
        }
        out.push_str(SHOW);
        put(&out);
        self.drawn = true;
        self.lines = lines;
    }

    /// Removes the tree, prints what waits and gives the cursor back.
    fn clear(&mut self) {
        if self.drawn {
            let pending = std::mem::take(&mut self.pending);
            put(&format!("{SYNC}{CLEAR}{pending}{CURSOR}{SHOW}"));
            self.drawn = false;
            self.lines.clear();
        }
    }
}

/// One write to the terminal. stderr has no buffer of its own.
fn put(text: &str) {
    console::raw(Stream::Err, text);
}

/// Ends the process now, with the terminal as it was found.
pub fn exit(code: i32) -> ! {
    // Held until the end: no frame comes after.
    let painter = active();
    let _state = painter.as_ref().map(|p| {
        let mut s = p.lock();
        s.clear();
        s
    });
    term::restore();
    std::process::exit(code)
}

/// Keeps the handler for Ctrl+C from ending the process: a server that shuts
/// down in its own way runs after the build.
pub fn leave_signals() {
    LEAVE.store(true, Ordering::SeqCst);
}

/// For a server that reads keys: Ctrl+Z, a closed terminal and a panic leave
/// the terminal as it was, and it handles Ctrl+C itself.
pub fn guard_terminal() {
    leave_signals();
    restore_on_exit();
}

static LEAVE: AtomicBool = AtomicBool::new(false);
/// Whether the signals come to the thread of [`restore_on_exit`].
static GUARDED: AtomicBool = AtomicBool::new(false);
/// Asked to end while [`LEAVE`] is set. It keeps one that nobody waits for yet:
/// a server is there before it listens, and one that restarts is not there.
static END: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Waits until the process is asked to end (Ctrl+C or SIGTERM), or was since
/// the last time, for a server that called [`leave_signals`].
pub async fn asked_to_end() {
    if GUARDED.load(Ordering::SeqCst) {
        END.notified().await;
    } else {
        krate_serve::shutdown_signal().await;
    }
}

/// Removes the tree and shows the cursor before a signal ends the process
/// and before a panic prints. Set up with the first tree, and by the time this
/// returns: a signal that comes before leaves the terminal as it is then.
fn restore_on_exit() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let (set_up, ready) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("krate-signals".into())
            .spawn(|| {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async {
                    let mut set_up = Some(set_up);
                    loop {
                        let mut next = std::pin::pin!(next_signal());
                        let signal = match set_up.take() {
                            // The first look at it sets up the handlers.
                            Some(set_up) => tokio::select! {
                                biased;
                                signal = &mut next => signal,
                                () = async {
                                    GUARDED.store(true, Ordering::SeqCst);
                                    let _ = set_up.send(());
                                } => next.await,
                            },
                            None => next.await,
                        };
                        let Some(signal) = signal else { return };
                        match signal {
                            Signal::Stop => suspend().await,
                            Signal::End(code) if !LEAVE.load(Ordering::SeqCst) => exit(code),
                            Signal::End(_) => END.notify_one(),
                            Signal::Gone(code) => exit(code),
                        }
                    }
                });
            });
        let _ = ready.recv();
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // The panic may come from the thread that draws.
            if let Some(p) = active()
                && let Ok(mut s) = p.state.try_lock()
            {
                s.clear();
            }
            before(info);
        }));
    });
}

fn active() -> Option<Arc<Painter>> {
    ACTIVE.lock().ok()?.upgrade()
}

enum Signal {
    /// Ends the process, with this exit code.
    End(i32),
    /// Ends it whatever a server does: its terminal was closed, or Ctrl+\\.
    #[cfg_attr(windows, allow(dead_code))]
    Gone(i32),
    /// Ctrl+Z.
    #[cfg_attr(windows, allow(dead_code))]
    Stop,
}

#[cfg(unix)]
async fn next_signal() -> Option<Signal> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut int = signal(SignalKind::interrupt()).ok()?;
    let mut term = signal(SignalKind::terminate()).ok()?;
    let mut hup = signal(SignalKind::hangup()).ok()?;
    let mut quit = signal(SignalKind::quit()).ok()?;
    let tstp = SignalKind::from_raw(rustix::process::Signal::TSTP.as_raw());
    let mut tstp = signal(tstp).ok()?;
    Some(tokio::select! {
        _ = int.recv() => Signal::End(130),
        _ = term.recv() => Signal::End(143),
        _ = hup.recv() => Signal::Gone(129),
        _ = quit.recv() => Signal::Gone(131),
        _ = tstp.recv() => Signal::Stop,
    })
}

#[cfg(windows)]
async fn next_signal() -> Option<Signal> {
    tokio::signal::ctrl_c().await.ok()?;
    Some(Signal::End(130))
}

/// Stops the process as Ctrl+Z does, without the tree and with the terminal
/// as the shell expects it. After `fg` the next frame draws the tree again.
#[cfg(unix)]
#[allow(clippy::await_holding_lock)] // no frame may come in between
async fn suspend() {
    use tokio::signal::unix::{SignalKind, signal};
    let go_on = SignalKind::from_raw(rustix::process::Signal::CONT.as_raw());
    let Ok(mut go_on) = signal(go_on) else { return };
    let painter = active();
    let _state = painter.as_ref().map(|p| {
        let mut s = p.lock();
        s.clear();
        s
    });
    term::pause();
    let me = rustix::process::getpid();
    if rustix::process::kill_process(me, rustix::process::Signal::STOP).is_ok() {
        // This thread may run on for a moment before the process stops.
        go_on.recv().await;
    }
    term::resume();
}

#[cfg(windows)]
async fn suspend() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn painter() -> Arc<Painter> {
        Arc::new(Painter {
            state: Mutex::default(),
            wake: Condvar::new(),
            style: Style {
                unicode: true,
                color: false,
            },
        })
    }

    #[test]
    fn a_line_before_the_first_frame_does_not_wait_for_itself() {
        let p = painter();
        let _lines = console::redirect(move |stream, text| p.print(stream, text));
        let (done, printed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            krate_diag::errln!("an early line");
            let _ = done.send(());
        });
        assert!(printed.recv_timeout(Duration::from_secs(120)).is_ok());
    }

    #[test]
    fn lines_above_the_tree_keep_their_ends() {
        let p = painter();
        p.lock().drawn = true;
        p.print(Stream::Err, "one\n");
        p.print(Stream::Out, "two\n");
        assert_eq!(p.lock().pending, "one\ntwo\n");
    }
}
