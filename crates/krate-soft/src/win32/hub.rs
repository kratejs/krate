//! What happened and whom to tell, and the loop.
//!
//! [`Hub::go`] is the only place that calls the app. It runs after the messages
//! that were waiting, from inside a loop of the system (moving and sizing, the
//! menu of the window, that of the tray), and at once when a window changes its
//! size, so that the picture is there before the frame. It never runs while the
//! app is running.
#![allow(unsafe_code)]

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use krate_native_platform::backend::win32::{Desk, Hears, wake};
use krate_native_platform::{Event, WindowRef};
use krate_native_renderer::window::{App, SurfaceEvent, WindowEvent};
use windows::Win32::Foundation::{HANDLE, HWND, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer,
    TIMER_ALL_ACCESS, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, KillTimer, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, SetTimer, TranslateMessage, WM_QUIT,
};

use super::math::{Next, clock_wait};
use super::surface::Shown;
use super::window::WinWindow;

/// Messages that are handled before the app gets its turn.
const BATCH: usize = 64;
/// How often the app gets its turn while a loop of the system runs. Windows
/// makes at least 10 of it.
const MODAL_TICK: u32 = 10;
/// A picture of the display, when the system does not say.
const FRAME: Duration = Duration::from_micros(16_667);

pub enum Told {
    Window(WindowRef, WindowEvent),
    Surface(u64, SurfaceEvent),
    System(Event),
}

/// Whether a wake-up is on its way.
static WOKEN: AtomicBool = AtomicBool::new(false);

/// Lets the app have its turn. Any thread may call it.
pub fn wake_up() {
    if !WOKEN.swap(true, Ordering::AcqRel) {
        wake();
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// What other threads have for the main one.
static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

/// Runs something in the next turn of the app. Any thread may call it.
pub fn later(job: impl FnOnce() + Send + 'static) {
    let mut jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    jobs.push_back(Box::new(job));
    drop(jobs);
    wake_up();
}

fn next_job() -> Option<Job> {
    let mut jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    jobs.pop_front()
}

/// Tells when the next picture of the display begins. A thread waits for it, so
/// that the main one can go on.
struct Clock {
    asked: Arc<(Mutex<bool>, Condvar)>,
    ticks: Arc<AtomicU64>,
    period_us: Arc<AtomicU64>,
    started: Cell<bool>,
}

impl Clock {
    fn new(period: Duration) -> Self {
        Self {
            asked: Arc::default(),
            ticks: Arc::default(),
            period_us: Arc::new(AtomicU64::new(duration_us(period))),
            started: Cell::new(false),
        }
    }

    fn set_period(&self, period: Duration) {
        self.period_us.store(duration_us(period), Ordering::Relaxed);
    }

    fn ticks(&self) -> u64 {
        self.ticks.load(Ordering::Acquire)
    }

    /// The app gets its turn when the display took a picture.
    fn ask(&self) {
        if !self.started.replace(true) {
            self.start();
        }
        *self.asked.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.asked.1.notify_one();
    }

    fn start(&self) {
        let (asked, ticks, period_us) = (
            self.asked.clone(),
            self.ticks.clone(),
            self.period_us.clone(),
        );
        let run = move || {
            let timer = exact_timer();
            let trace = std::env::var_os("KRATE_PRESENT_TRACE").as_deref() == Some("1".as_ref());
            let mut last_tick: Option<Instant> = None;
            loop {
                let guard = asked.0.lock().unwrap_or_else(PoisonError::into_inner);
                let guard = asked.1.wait_while(guard, |asked| !*asked);
                *guard.unwrap_or_else(PoisonError::into_inner) = false;
                let start = Instant::now();
                // SAFETY: waits until the desktop was put together once more.
                let done = unsafe { DwmFlush() };
                let now = Instant::now();
                let took = now.saturating_duration_since(start);
                if trace && took > Duration::from_millis(16) {
                    eprintln!("krate: display wait_us={}", took.as_micros());
                }
                let since = last_tick.map(|last| now.saturating_duration_since(last));
                let period = Duration::from_micros(period_us.load(Ordering::Relaxed));
                if let Some(wait) = clock_wait(done.is_ok(), took, since, period) {
                    sleep_exact(timer, wait);
                }
                last_tick = Some(Instant::now());
                ticks.fetch_add(1, Ordering::AcqRel);
                wake_up();
            }
        };
        let thread = std::thread::Builder::new().name("krate-frames".into());
        if let Err(e) = thread.spawn(run) {
            eprintln!("krate: no thread for the pictures of the display: {e}");
        }
    }
}

fn duration_us(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros())
        .unwrap_or(u64::MAX)
        .max(1)
}

/// Sleeps with a high-resolution waitable timer when available, avoiding the
/// 15.625 ms Windows scheduler tick quantization of `std::thread::sleep`.
fn sleep_exact(timer: Option<HANDLE>, wait: Duration) {
    if let Some(timer) = timer {
        // In steps of 100 nanoseconds; negative values count from now.
        let steps = wait.as_nanos().div_ceil(100).max(1);
        if let Ok(due) = i64::try_from(steps).map(|n| -n)
            // SAFETY: the timer belongs to this thread and stays open for its lifetime.
            && unsafe { SetWaitableTimer(timer, &raw const due, 0, None, None, false).is_ok() }
            // SAFETY: waiting on the same thread-owned waitable timer handle.
            && unsafe { WaitForSingleObject(timer, INFINITE) } == WAIT_OBJECT_0
        {
            return;
        }
    }
    std::thread::sleep(wait);
}

/// A timer that is exact to about half a millisecond. The limit of a wait ends
/// with a tick of the system, which comes 64 times a second. Nothing is there
/// before Windows 10 1803. It lives as long as the app.
fn exact_timer() -> Option<HANDLE> {
    // SAFETY: a timer without a name, for this process alone.
    let made = unsafe {
        CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
    };
    made.ok()
}

/// How long a picture of the display lasts.
fn frame() -> Duration {
    let mut info = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..DWM_TIMING_INFO::default()
    };
    let mut each_second = 0;
    // SAFETY: the structure has the size it says. Without a window it is about
    // the whole desktop.
    let known = unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &raw mut info).is_ok()
            && QueryPerformanceFrequency(&raw mut each_second).is_ok()
    };
    // The structure is packed.
    let period = info.qpcRefreshPeriod;
    if !known || period == 0 || each_second <= 0 {
        return FRAME;
    }
    let period = Duration::from_secs_f64(period as f64 / each_second as f64);
    period.clamp(Duration::from_millis(2), Duration::from_millis(50))
}

pub struct Hub {
    desk: OnceCell<Rc<Desk>>,
    app: RefCell<Option<Rc<dyn App>>>,
    told: RefCell<VecDeque<Told>>,
    /// The app is running.
    busy: Cell<bool>,
    /// Loops of the system that run now.
    modal: Cell<u32>,
    timer: Cell<usize>,
    /// The main loop hands a message out, and comes back to the app after it.
    handing_out: Cell<bool>,
    /// Those that are open. The renderer owns them.
    pub windows: RefCell<HashMap<isize, (WindowRef, Weak<WinWindow>)>>,
    pub surfaces: RefCell<HashMap<isize, Weak<Shown>>>,
    /// The surface that gets the input of all windows.
    pub grab: Cell<Option<isize>>,
    clock: Clock,
    exact: Option<HANDLE>,
    pub frame: Cell<Duration>,
    /// When to give the app its turn again.
    next: Cell<Option<Instant>>,
    pub ended: Cell<bool>,
    pub failure: Cell<Option<krate_native_platform::Error>>,
}

thread_local! {
    static HUB: OnceCell<Rc<Hub>> = const { OnceCell::new() };
}

/// Does something with the hub, if there is one. A panic must not unwind into
/// Windows, which called.
pub fn with<T: Default>(f: impl FnOnce(&Rc<Hub>) -> T) -> T {
    let Some(hub) = HUB.with(|h| h.get().cloned()) else {
        return T::default();
    };
    let f = std::panic::AssertUnwindSafe(|| f(&hub));
    std::panic::catch_unwind(f).unwrap_or_default()
}

/// What Windows tells the whole app.
pub struct Ears;

impl Hears for Ears {
    fn woken(&self) {
        with(|hub| hub.nudge());
    }

    fn event(&self, event: Event) {
        with(|hub| {
            if matches!(event, Event::DisplaysChanged) {
                let period = frame();
                hub.frame.set(period);
                hub.clock.set_period(period);
            }
            hub.told.borrow_mut().push_back(Told::System(event));
            hub.nudge();
        });
    }

    fn modal(&self, on: bool) {
        with(|hub| hub.set_modal(on));
    }
}

unsafe extern "system" fn on_timer(_: HWND, _: u32, _: usize, _: u32) {
    with(|hub| hub.go());
}

impl Hub {
    pub fn new() -> Rc<Self> {
        let period = frame();
        let hub = Rc::new(Self {
            desk: OnceCell::new(),
            app: RefCell::default(),
            told: RefCell::default(),
            busy: Cell::new(false),
            modal: Cell::new(0),
            timer: Cell::new(0),
            handing_out: Cell::new(false),
            windows: RefCell::default(),
            surfaces: RefCell::default(),
            grab: Cell::default(),
            clock: Clock::new(period),
            exact: exact_timer(),
            frame: Cell::new(period),
            next: Cell::default(),
            ended: Cell::new(false),
            failure: Cell::default(),
        });
        HUB.with(|h| h.get_or_init(|| hub).clone())
    }

    pub fn set_desk(&self, desk: Rc<Desk>) {
        let _ = self.desk.set(desk);
    }

    /// What the app has besides its pages. It is there before the first window.
    pub fn desk(&self) -> &Rc<Desk> {
        self.desk.get().expect("the desk comes first")
    }

    pub fn window(&self, w: HWND) -> Option<Rc<WinWindow>> {
        let all = self.windows.borrow();
        all.get(&(w.0 as isize)).and_then(|(_, w)| w.upgrade())
    }

    fn all_windows(&self) -> Vec<(WindowRef, Rc<WinWindow>)> {
        let all = self.windows.borrow();
        let there = |(id, w): &(WindowRef, Weak<WinWindow>)| Some((*id, w.upgrade()?));
        all.values().filter_map(there).collect()
    }

    pub fn surface(&self, w: HWND) -> Option<Rc<Shown>> {
        self.surfaces.borrow().get(&(w.0 as isize))?.upgrade()
    }

    /// The surface that has the input now.
    pub fn grabbing(&self) -> Option<Rc<Shown>> {
        self.surface(HWND(self.grab.get()? as *mut _))
    }

    /// Writes an event of a window down. Many changes of a size are one.
    pub fn note(&self, w: HWND, event: WindowEvent) {
        let id = self
            .windows
            .borrow()
            .get(&(w.0 as isize))
            .map(|(id, _)| *id);
        let Some(id) = id else { return };
        let mut told = self.told.borrow_mut();
        if let (WindowEvent::Resized, Some(Told::Window(last, WindowEvent::Resized))) =
            (&event, told.back())
            && *last == id
        {
            return;
        }
        told.push_back(Told::Window(id, event));
    }

    pub fn tell(&self, w: HWND, event: WindowEvent) {
        self.note(w, event);
        self.nudge();
    }

    /// The same when the caller has to get its answer first.
    pub fn tell_later(&self, w: HWND, event: WindowEvent) {
        self.note(w, event);
        wake_up();
    }

    /// The same without waiting for the end of the message.
    pub fn tell_now(&self, w: HWND, event: WindowEvent) {
        self.note(w, event);
        self.go();
    }

    pub fn tell_surface(&self, surface: u64, event: SurfaceEvent) {
        self.told
            .borrow_mut()
            .push_back(Told::Surface(surface, event));
        self.nudge();
    }

    /// Something was told. The main loop comes to it after the message, a loop of
    /// the system never does.
    pub fn nudge(&self) {
        if self.modal.get() > 0 || !self.handing_out.get() {
            self.go();
        }
    }

    /// A loop of the system begins or ends. While one runs a timer gives the app its
    /// turns.
    pub fn set_modal(&self, on: bool) {
        let depth = self.modal.get();
        let now = if on {
            depth + 1
        } else {
            depth.saturating_sub(1)
        };
        self.modal.set(now);
        // SAFETY: the timer has no window and calls on this thread.
        unsafe {
            if depth == 0 && now > 0 {
                self.timer
                    .set(SetTimer(None, 0, MODAL_TICK, Some(on_timer)));
            } else if depth > 0 && now == 0 {
                let _ = KillTimer(None, self.timer.take());
            }
        }
    }

    /// Tells what happened, gives the app its turn and draws.
    pub fn go(&self) {
        if self.busy.get() {
            return;
        }
        let Some(app) = self.app.borrow().clone() else {
            return;
        };
        let _busy = Busy::new(&self.busy);
        WOKEN.store(false, Ordering::Release);
        for (_, window) in self.all_windows() {
            window.tell_asked();
        }
        loop {
            let told = self.told.borrow_mut().pop_front();
            match told {
                Some(Told::Window(id, event)) => app.window(id, event),
                Some(Told::Surface(id, event)) => app.surface(id, event),
                Some(Told::System(Event::DisplaysChanged)) => app.displays_changed(),
                Some(Told::System(event)) => app.system(event),
                None => break,
            }
        }
        while let Some(job) = next_job() {
            job();
        }
        let due = app.turn();
        let paint = self.draw(&*app);
        let next = match (due, paint) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.next.set(next);
    }

    /// Draws the windows whose time has come. The result is when to look again.
    fn draw(&self, app: &dyn App) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        for (id, window) in self.all_windows() {
            let ticks = self.clock.ticks();
            if window.wants_paint(self.frame.get(), ticks) == Some(Next::Now) {
                window.painted(ticks);
                app.window(id, WindowEvent::Paint);
            }
            match window.wants_paint(self.frame.get(), self.clock.ticks()) {
                Some(Next::Now) => next = Some(Instant::now()),
                Some(Next::Frame) => self.clock.ask(),
                Some(Next::At(at)) => next = Some(next.map_or(at, |n| n.min(at))),
                None => {}
            }
        }
        next
    }

    fn has_more(&self) -> bool {
        WOKEN.load(Ordering::Acquire) || !self.told.borrow().is_empty()
    }

    /// Handles the messages that wait. False when there was none.
    fn hand_out(&self) -> bool {
        let mut m = MSG::default();
        for n in 0..BATCH {
            // SAFETY: the message is written before it is read.
            unsafe {
                if !PeekMessageW(&raw mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    return n > 0;
                }
                if m.message == WM_QUIT {
                    self.ended.set(true);
                    return true;
                }
                let before = self.handing_out.replace(true);
                let _ = TranslateMessage(&raw const m);
                DispatchMessageW(&raw const m);
                self.handing_out.set(before);
            }
        }
        true
    }

    /// Sleeps until a message comes or the time is over.
    fn sleep(&self, until: Option<Instant>) {
        let left = until.map(|at| at.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            return;
        }
        let timer = self.exact.filter(|timer| {
            // In steps of 100 nanoseconds; what is negative counts from now.
            let steps = left.map(|left| left.as_nanos().div_ceil(100).max(1));
            let due = steps.and_then(|n| i64::try_from(n).ok()).map(|n| -n);
            // SAFETY: the timer is never closed, and the time is read at once.
            due.is_some_and(|due| unsafe {
                SetWaitableTimer(*timer, &raw const due, 0, None, None, false).is_ok()
            })
        });
        let limit = match (left, timer) {
            (None, _) | (_, Some(_)) => INFINITE,
            // Rounded up, or the last part of a millisecond is spent turning.
            (Some(left), None) => {
                u32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(INFINITE - 1)
            }
        };
        // SAFETY: waits for the messages of this thread and for its timer.
        let woke = unsafe {
            MsgWaitForMultipleObjectsEx(
                timer.as_ref().map(std::slice::from_ref),
                limit,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if woke == WAIT_FAILED {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn run(&self, app: Rc<dyn App>) {
        self.app.replace(Some(app));
        while !self.ended.get() {
            self.hand_out();
            self.go();
            if !self.ended.get() && !self.has_more() {
                self.sleep(self.next.get());
            }
        }
        // Nobody is told of what the end of the windows brings.
        self.app.take();
        self.told.take();
    }

    /// For the app while it waits for a surface: hands messages out until one of
    /// the input of surfaces came, the app was woken or the time is over. The rest
    /// waits for [`Self::go`].
    pub fn wait(&self, limit: Duration) -> Vec<(u64, SurfaceEvent)> {
        let end = Instant::now() + limit;
        loop {
            self.hand_out();
            let mut found = Vec::new();
            let all = self.told.take();
            let mut rest = VecDeque::with_capacity(all.len());
            for told in all {
                match told {
                    Told::Surface(id, event) => found.push((id, event)),
                    told => rest.push_back(told),
                }
            }
            self.told.replace(rest);
            let woken = WOKEN.swap(false, Ordering::AcqRel);
            if !found.is_empty() || woken || self.ended.get() || Instant::now() >= end {
                return found;
            }
            self.sleep(Some(end));
        }
    }
}

/// Holds a flag, also when what runs meanwhile panics.
struct Busy<'a>(&'a Cell<bool>);

impl<'a> Busy<'a> {
    fn new(flag: &'a Cell<bool>) -> Self {
        flag.set(true);
        Self(flag)
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
