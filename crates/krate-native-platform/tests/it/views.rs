//! Window controls, views and layouts, and released windows. Ported from
//! `gui_test.go` and `gui_views_test.go` of `platform/linux`.

use krate_native_platform::layout::{Axis, Layout, Pane, Placement};
use krate_native_platform::{
    Desktop, Event, Result, ViewEventKind, ViewOptions, ViewRef, WindowCommand as C,
    WindowEventKind, WindowRef, WindowState,
};
use std::time::Duration;
use tokio::time::{Instant, sleep};

use crate::{Test, input};

const TALL: &str = "document.body.style.height = '5000px'; scrollTo(0, 700); sessionStorage.setItem('__krate_win', 'w7'); fetch('/report', {method: 'POST', body: '1'})";
const WHERE: &str = "fetch('/report', {method: 'POST', body: JSON.stringify([location.pathname + location.search, scrollY])})";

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
        // macOS animates full screen, which takes its time without a graphics
        // card.
        let long = cfg!(target_os = "macos") && what.contains("full screen");
        let limit = Duration::from_secs(if long { 40 } else { 10 });
        let end = Instant::now() + limit;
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
        let view = self.on_main(move |d| d.add_view(w, options)).await;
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
            let (mut size, mut width, mut height) = Default::default();
            // The toolkit lays out in steps, and a page is told of each.
            for _ in 0..50 {
                self.eval(view, "fetch('/report', {method: 'POST', body: JSON.stringify([innerWidth, innerHeight])})")
                    .await;
                size = self.report(view).await;
                (width, height) = (size[0].as_i64().unwrap_or(0), size[1].as_i64().unwrap_or(0));
                if near(width, want.0) && near(height, want.1) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(
                near(width, want.0) && near(height, want.1),
                "{view:?}: {size}, not {want:?}"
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
        self.on_main(move |d| d.set_layout(w, narrow))
            .await
            .expect("valid");
        self.size(first, "innerWidth", 200).await;
        self.size(side, "innerHeight", 40).await;
        // The toolkit may still be about to move the divider that the page has
        // seen move.
        let mut ratio = 0.0;
        for _ in 0..100 {
            let Layout::Split(split) = self.layout(w).await else {
                panic!("the window is split")
            };
            ratio = split.ratio;
            if (0.29..0.34).contains(&ratio) {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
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
        self.size(first, "innerWidth", 640).await;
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
        let mut medians = Vec::new();
        for _ in 0..3 {
            let mut took = Vec::new();
            for n in 0..60 {
                let next = layout(if n % 2 == 0 { 0.4 } else { 0.6 });
                let begun = Instant::now();
                let set = self.on_main(move |d| d.set_layout(w, next)).await;
                set.expect("valid");
                took.push(begun.elapsed());
            }
            took.sort_unstable();
            medians.push(took[took.len() / 2]);
            counts.push(input::constraints(&self.app).await);
        }
        println!("  a layout takes {medians:?}, constraints {counts:?}");
        // The system adds some of its own when it first lays the views out.
        assert_eq!(counts[2], counts[1]);
        let limit = medians[0] * 3 + Duration::from_millis(3);
        assert!(medians[2] < limit, "each layout is slower: {medians:?}");
        self.size(side, "innerHeight", 40).await;
    }

    /// Waits until a page measures itself as `want` pixels.
    async fn size(&mut self, view: ViewRef, what: &str, want: i64) {
        let js = format!("fetch('/report', {{method: 'POST', body: JSON.stringify({what})}})");
        for _ in 0..100 {
            self.eval(view, &js).await;
            if self.report(view).await == want {
                return;
            }
            sleep(Duration::from_millis(30)).await;
        }
        panic!("{what} of {view:?} never became {want}");
    }

    pub async fn release_and_restore(&mut self) {
        let (w, first) = self.open("/blank?a=1").await;
        let side = self.add(w, first, Placement::default()).await;
        self.eval(first, TALL).await;
        self.report(first).await;
        self.control(w, C::Release).await;
        self.window_event(w, WindowEventKind::Released).await;
        let gone = self.on_main(move |d| d.eval(first, "1")).await;
        assert!(gone.is_err(), "a released view runs nothing");
        let path = self.on_main(move |d| d.view_path(first)).await;
        assert_eq!(path.as_deref(), Ok("/blank?a=1&__krate_win=w7"));
        self.control(w, C::Show).await;
        self.window_event(w, WindowEventKind::Restored).await;
        self.loaded(side, "/blank").await;
        assert_eq!(self.layout(w).await.panes().len(), 2);
        // The page comes back as short as it was served, so give it its
        // height again; the scroll script waits for a page that grows.
        self.eval(first, "document.body.style.height = '5000px'")
            .await;
        let want = serde_json::json!(["/blank?a=1&__krate_win=w7", 700]);
        let mut last = serde_json::Value::Null;
        for _ in 0..50 {
            self.eval(first, WHERE).await;
            last = self.report(first).await;
            if last == want {
                break;
            }
            sleep(Duration::from_millis(40)).await;
        }
        assert_eq!(last, want);

        // The last window of an app that stays is released, not closed.
        self.control(w, C::Close).await;
        self.window_event(w, WindowEventKind::Released).await;
        // Shown before the pages answered: it stays as it is.
        self.control(w, C::Show).await;
        self.window_event(w, WindowEventKind::Restored).await;
        self.loaded(side, "/blank").await;
        self.control(w, C::Release).await;
        self.control(w, C::Show).await;
        sleep(Duration::from_millis(300)).await;
        self.eval(side, "fetch('/report', {method: 'POST', body: '2'})")
            .await;
        assert_eq!(self.report(side).await, 2, "the release was called off");
        self.close(w).await;
    }
}
