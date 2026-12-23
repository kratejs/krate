//! Window controls, views and layouts, and released windows. Ported from
//! `gui_test.go` and `gui_views_test.go` of `platform/linux`.

use krate_native_platform::layout::{Axis, Layout, Pane, Placement};
use krate_native_platform::{
    Desktop, Event, Result, ViewEventKind, ViewOptions, ViewRef, WindowCommand as C,
    WindowEventKind, WindowOptions, WindowRef, WindowState,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::time::{Instant, sleep};

use crate::remote::Web;
use crate::{PATIENCE, Test, input};

/// How long the last change took on the main thread, in microseconds.
static CALL: AtomicU64 = AtomicU64::new(0);

const TALL: &str = "document.body.style.height = '5000px'; scrollTo(0, 700); sessionStorage.setItem('__krate_win', 'w7'); fetch('/report', {method: 'POST', body: '1'})";
const WHERE: &str = "[location.pathname + location.search, scrollY]";

impl Test {
    pub async fn on_main<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Desktop) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.app.call(f).await.expect("running")
    }

    pub async fn control(&self, w: WindowRef, command: C) {
        self.on_main(move |d| d.control(w, command))
            .await
            .expect("a live window");
    }

    /// Waits for the window manager.
    pub async fn until(&self, w: WindowRef, what: &str, wanted: impl Fn(&WindowState) -> bool) {
        let end = Instant::now() + PATIENCE;
        loop {
            let state = self.on_main(move |d| d.window_state(w)).await;
            let state = state.expect("a live window");
            if wanted(&state) {
                return;
            }
            assert!(Instant::now() < end, "never {what}: {state:?}");
            sleep(Duration::from_millis(30)).await;
        }
    }

    async fn add(&mut self, w: WindowRef, beside: ViewRef, at: Placement) -> ViewRef {
        let options = ViewOptions {
            path: "/blank".into(),
            beside,
            at,
            remote: None,
        };
        let view = self.settled(w, move |d| d.add_view(w, options)).await;
        let view = view.expect("a view");
        self.loaded(view, "/blank").await;
        view
    }

    async fn layout(&self, w: WindowRef) -> Layout<ViewRef> {
        self.on_main(move |d| d.layout(w)).await.expect("a layout")
    }

    pub async fn window_event(&mut self, window: WindowRef, kind: WindowEventKind) {
        self.wait(&Event::Window { window, kind }).await;
    }

    pub async fn controls(&mut self) {
        let (w, _) = self.open("/blank").await;
        self.control(w, C::SetTitle("new \0title".into())).await;
        self.control(w, C::SetSize(500, 400)).await;
        self.until(w, "resized", |s| {
            s.title == "new title" && (s.width, s.height) == (500, 400) && s.visible && s.decorated
        })
        .await;
        self.control(w, C::Maximize).await;
        self.until(w, "maximized", |s| s.maximized && s.width > 600)
            .await;
        self.control(w, C::Restore).await;
        self.until(w, "restored", |s| !s.maximized && s.width == 500)
            .await;
        self.control(w, C::SetPosition(120, 90)).await;
        // The frame of the window manager is part of the position.
        self.until(w, "moved", |s| {
            (100..160).contains(&s.x) && (70..140).contains(&s.y)
        })
        .await;
        self.control(w, C::SetAlwaysOnTop(true)).await;
        self.control(w, C::SetDecorated(false)).await;
        self.until(w, "on top without a frame", |s| {
            s.always_on_top && !s.decorated
        })
        .await;
        self.control(w, C::Minimize).await;
        self.until(w, "minimized", |s| s.minimized).await;
        self.control(w, C::Focus).await;
        self.until(w, "focused", |s| !s.minimized && s.focused)
            .await;
        self.control(w, C::Hide).await;
        self.until(w, "hidden", |s| !s.visible).await;
        self.control(w, C::Show).await;
        self.until(w, "shown", |s| s.visible).await;
        // In a window of its own: macOS ignores it for one that is always on top.
        let (last, w) = (w, self.open("/blank").await.0);
        self.close(last).await;
        let entered = input::tell_full_screen(&self.app).await;
        self.control(w, C::SetFullscreen(true)).await;
        self.until(w, "full screen", |s| s.fullscreen).await;
        if !entered.within(Duration::from_secs(40)).await {
            // The runners of macOS in CI begin the change and never end it, and
            // a window takes no other order before that.
            println!("skipped: the system does not finish entering full screen");
            return;
        }
        self.control(w, C::SetFullscreen(false)).await;
        self.until(w, "back from full screen", |s| !s.fullscreen)
            .await;
        self.close(w).await;
    }

    pub async fn views(&mut self) {
        let (w, first) = self.open("/blank").await;
        let right = Placement {
            share: 0.25,
            ..Placement::default()
        };
        let side = self.add(w, first, right).await;
        let below = Placement {
            axis: Axis::Vertical,
            min_height: 200,
            ..Placement::default()
        };
        let third = self.add(w, side, below).await;
        for view in [first, side, third] {
            let near = |got: i64, want: i64| (got - want).abs() <= 8;
            let want = if view == first {
                (480, 480)
            } else {
                (160, 240)
            };
            let (width, height) = (
                self.measure(view, "innerWidth").await,
                self.measure(view, "innerHeight").await,
            );
            assert!(
                near(width, want.0) && near(height, want.1),
                "{view:?}: {width} by {height}, not {want:?}"
            );
        }
        let Layout::Split(split) = self.layout(w).await else {
            panic!("the window is split")
        };
        assert!((split.ratio - 0.75).abs() < 0.02, "{}", split.ratio);

        self.many_layouts(w, [first, side, third]).await;

        // A minimum wins over the ratio, and reading the layout says so.
        let narrow = Layout::split(
            Axis::Horizontal,
            0.1,
            Layout::Pane(Pane {
                min_width: 200,
                ..Pane::new(first)
            }),
            Layout::split(
                Axis::Vertical,
                0.5,
                Layout::Pane(Pane {
                    height: 40,
                    ..Pane::new(side)
                }),
                Layout::pane(third),
            ),
        );
        self.settled(w, move |d| d.set_layout(w, narrow))
            .await
            .expect("valid");
        assert_eq!(self.measure(first, "innerWidth").await, 200);
        assert_eq!(self.measure(side, "innerHeight").await, 40);
        let Layout::Split(split) = self.layout(w).await else {
            panic!("the window is split")
        };
        let ratio = split.ratio;
        assert!((0.29..0.34).contains(&ratio), "{ratio}");
        let refused = self
            .on_main(move |d| d.set_layout(w, Layout::pane(first)))
            .await;
        assert!(refused.is_err(), "the other views are missing");

        self.on_main(move |d| d.focus_view(third))
            .await
            .expect("alive");
        self.on_main(move |d| d.remove_view(side))
            .await
            .expect("alive");
        self.wait(&Event::View {
            view: side,
            kind: ViewEventKind::Removed,
            path: String::new(),
        })
        .await;
        assert_eq!(self.layout(w).await.panes().len(), 2);
        let primary = self.on_main(move |d| d.remove_view(first)).await;
        assert!(primary.is_err(), "the first view stays");
        // A page may close its own view.
        self.eval(third, "window.close()").await;
        self.wait(&Event::View {
            view: third,
            kind: ViewEventKind::Closed,
            path: String::new(),
        })
        .await;
        let alone = Layout::Pane(Pane {
            min_width: 200,
            ..Pane::new(first)
        });
        assert_eq!(self.layout(w).await, alone);
        self.until_page(first, "innerWidth", 640).await;
        self.close(w).await;
    }

    /// A layout replaces the one before it. Nothing of that stays behind and
    /// makes the next one slower, as constraints on a webview would.
    async fn many_layouts(&mut self, w: WindowRef, [first, side, third]: [ViewRef; 3]) {
        let layout = |ratio: f64| {
            let fixed = Layout::Pane(Pane {
                height: 40,
                ..Pane::new(side)
            });
            let below = Layout::split(
                Axis::Vertical,
                ratio,
                Layout::pane(first),
                Layout::pane(third),
            );
            Layout::split(Axis::Vertical, 0.0, fixed, below)
        };
        let first_one = layout(0.6);
        let set = self.on_main(move |d| d.set_layout(w, first_one)).await;
        set.expect("valid");
        let mut counts = Vec::new();
        let mut fastest = Vec::new();
        let end = Instant::now() + PATIENCE;
        loop {
            let mut best = Duration::MAX;
            for n in 0..60 {
                let next = layout(if n % 2 == 0 { 0.4 } else { 0.6 });
                let begun = Instant::now();
                let set = self.on_main(move |d| d.set_layout(w, next)).await;
                set.expect("valid");
                best = best.min(begun.elapsed());
            }
            fastest.push(best);
            counts.push(input::constraints(&self.app).await);
            // What stays behind makes every round slower than the one before,
            // a busy machine only some of them.
            let limit = fastest[0] * 3 + Duration::from_millis(3);
            if fastest.len() > 2 && best < limit {
                break;
            }
            assert!(Instant::now() < end, "each layout is slower: {fastest:?}");
        }
        println!("  a layout takes {fastest:?}, constraints {counts:?}");
        // The system adds some of its own when it first lays the views out.
        assert!(counts[1..].iter().all(|n| *n == counts[1]), "{counts:?}");
        self.until_page(side, "innerHeight", 40).await;
    }

    /// Opens and closes a page of the web beside the main page, and changes
    /// the layout. Whenever the answer is there, the main page has its size.
    pub async fn sizes_at_the_answer(&mut self) {
        const WIDTH: i64 = 1024;
        const ROUNDS: usize = 50;
        let options = WindowOptions {
            width: WIDTH as i32,
            height: 640,
            path: "/blank".into(),
            ..WindowOptions::default()
        };
        let open = self.on_main(move |d| d.open_window(options)).await;
        let (w, main) = open.expect("a window");
        self.loaded(main, "/blank").await;
        let web = Web::start();
        let near = |got: i64, want: f64| (got as f64 - want * WIDTH as f64).abs() <= 8.0;
        let mut wrong = Vec::new();
        let mut took: [Vec<(Duration, u64)>; 3] = Default::default();
        let mut check = |what: &str, round: usize, got: i64, want: f64| {
            if !near(got, want) {
                wrong.push(format!("{what} {round}: {got}"));
            }
        };
        for round in 0..ROUNDS {
            let options = ViewOptions {
                path: String::new(),
                beside: main,
                at: Placement {
                    share: 0.3,
                    ..Placement::default()
                },
                remote: web.policy(),
            };
            let begun = Instant::now();
            let side = self.settled(w, move |d| d.add_view(w, options)).await;
            took[0].push((begun.elapsed(), CALL.load(Ordering::Relaxed)));
            let side = side.expect("a view");
            check("open", round, self.measure(main, "innerWidth").await, 0.7);

            let layout = Layout::split(
                Axis::Horizontal,
                0.4,
                Layout::pane(main),
                Layout::pane(side),
            );
            let begun = Instant::now();
            let set = self.settled(w, move |d| d.set_layout(w, layout)).await;
            took[1].push((begun.elapsed(), CALL.load(Ordering::Relaxed)));
            set.expect("valid");
            check("layout", round, self.measure(main, "innerWidth").await, 0.4);

            let begun = Instant::now();
            let closed = self.settled(w, move |d| d.remove_view(side)).await;
            took[2].push((begun.elapsed(), CALL.load(Ordering::Relaxed)));
            closed.expect("alive");
            check("close", round, self.measure(main, "innerWidth").await, 1.0);
        }
        for (what, took) in ["open", "layout", "close"].iter().zip(&mut took) {
            took.sort_unstable();
            println!(
                "  {what}: median {:?}, of that {} us on the main thread, slowest {:?}",
                took[ROUNDS / 2].0,
                took[ROUNDS / 2].1,
                took[ROUNDS - 1].0
            );
        }
        assert!(
            wrong.is_empty(),
            "{} of {}: {wrong:?}",
            wrong.len(),
            3 * ROUNDS
        );
        self.close(w).await;
    }

    /// Does something and waits until the pages have their size, as the shell
    /// does before it answers.
    async fn settled<T: Send + 'static>(
        &self,
        w: WindowRef,
        f: impl FnOnce(&dyn Desktop) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let done = self.on_main(move |d| {
            let begun = Instant::now();
            let done = f(d)?;
            CALL.store(begun.elapsed().as_micros() as u64, Ordering::Relaxed);
            d.when_settled(w, Box::new(move |()| tx.send(()).unwrap_or_default()));
            Ok(done)
        });
        let done = done.await?;
        rx.await.expect("running");
        Ok(done)
    }

    /// What a page measures now.
    async fn measure(&mut self, view: ViewRef, what: &str) -> i64 {
        let js = format!("fetch('/report', {{method: 'POST', body: {what}}})");
        self.eval(view, &js).await;
        self.report(view).await.as_i64().expect("a number")
    }

    pub async fn release_and_restore(&mut self) {
        let (w, first) = self.open("/grows?a=1").await;
        let side = self.add(w, first, Placement::default()).await;
        self.eval(first, TALL).await;
        self.report(first).await;
        self.control(w, C::Release).await;
        self.window_event(w, WindowEventKind::Released).await;
        let gone = self.on_main(move |d| d.eval(first, "1")).await;
        assert!(gone.is_err(), "a released view runs nothing");
        let path = self.on_main(move |d| d.view_path(first)).await;
        assert_eq!(path.as_deref(), Ok("/grows?a=1&__krate_win=w7"));
        // What is asked at once reaches the page that comes, and not the empty
        // one that a new webview starts with.
        let early = self.on_main(move |d| {
            d.control(w, C::Show)?;
            d.eval(
                first,
                "fetch('/report', {method: 'POST', body: '\"early\"'})",
            )
        });
        early.await.expect("a live window");
        self.window_event(w, WindowEventKind::Restored).await;
        assert_eq!(self.report(first).await, "early");
        self.loaded(side, "/blank").await;
        assert_eq!(self.layout(w).await.panes().len(), 2);
        // The page comes back as short as it was served, and the scroll script
        // waits until it has grown.
        let want = serde_json::json!(["/grows?a=1&__krate_win=w7", 700]);
        self.until_page(first, WHERE, want).await;

        // The last window of an app that stays is released, not closed.
        self.control(w, C::Close).await;
        self.window_event(w, WindowEventKind::Released).await;
        // Shown before the pages answered: it stays as it is.
        self.control(w, C::Show).await;
        self.window_event(w, WindowEventKind::Restored).await;
        self.loaded(side, "/blank").await;
        self.eval(side, "window.stayed = 1").await;
        self.until_page(side, "window.stayed", 1).await;
        // In one go, so that no page answers in between.
        let both = self.on_main(move |d| {
            d.control(w, C::Release)?;
            d.control(w, C::Show)
        });
        both.await.expect("a live window");
        // What a page says now comes behind its answer to the release.
        for view in [first, side] {
            self.until_page(view, "2", 2).await;
        }
        let page = "[window.stayed]";
        self.eval(
            side,
            &format!("fetch('/report', {{method: 'POST', body: JSON.stringify({page})}})"),
        )
        .await;
        let stayed = self.report(side).await;
        assert_eq!(stayed, serde_json::json!([1]), "the release was called off");
        self.close(w).await;
    }
}
