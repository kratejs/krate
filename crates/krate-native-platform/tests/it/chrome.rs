//! Windows without the title bar of the system. Ported from the chrome tests
//! of `platform/linux`, `platform/windows` and `platform/darwin`.

use krate_native_platform::chrome::{
    ActivationPolicy, ChromeChange as C, ChromeEventKind, ChromeState, Edge, Feature, JumpTask,
    ThumbButton, TitleBar,
};
use krate_native_platform::{
    Error, Event, Result, ViewRef, WindowCommand, WindowOptions, WindowRef,
};
use krate_native_proto::manifest::{ChromeSpec, PointSpec};

use crate::{Test, input};

/// Tells of presses, as the script of the shell does.
const PRESSES: &str = "addEventListener('mousedown', e => { e.preventDefault(); fetch('/report', {method: 'POST', body: JSON.stringify('pressed')}) }, true); window.listens = 1";

impl Test {
    async fn change(&self, w: WindowRef, change: C) -> Result<()> {
        self.app
            .call(move |d| d.change_chrome(w, change))
            .await
            .expect("running")
    }

    async fn chrome_of(&self, w: WindowRef) -> ChromeState {
        let state = self.app.call(move |d| d.chrome(w)).await;
        state.expect("running").expect("a window")
    }

    /// Presses the button in the page and starts what a drag region starts.
    async fn hold(&mut self, w: WindowRef, view: ViewRef, at: (i32, i32), change: C) {
        input::press(&self.app, "test /blank", at.0, at.1).await;
        assert_eq!(self.report(view).await, "pressed");
        self.change(w, change).await.expect("the pointer is down");
    }

    pub async fn chrome(&mut self) {
        let options = WindowOptions {
            chrome: ChromeSpec {
                title_bar: "none".into(),
                ..ChromeSpec::default()
            },
            ..WindowOptions::default()
        };
        let (w, view) = self.open_with("/blank", options).await;
        let state = self.chrome_of(w).await;
        println!("  {state:?}");
        assert_eq!(state.title_bar, TitleBar::None);
        self.until(w, "a bare window", |s| {
            !s.decorated && (s.width, s.height) == (640, 480)
        })
        .await;
        input::wait_for(&self.app, "test /blank").await;
        self.eval(view, PRESSES).await;
        self.until_page(view, "window.listens", 1).await;

        self.control(w, WindowCommand::SetPosition(100, 100)).await;
        self.until(w, "in its place", |s| (s.x, s.y) == (100, 100))
            .await;
        self.hold(w, view, (200, 20), C::StartDrag).await;
        input::drag(&self.app, 80, 60).await;
        input::release(&self.app).await;
        self.until(w, "dragged", |s| {
            (150..=190).contains(&s.x) && (130..=170).contains(&s.y)
        })
        .await;
        if state.features.contains(&Feature::Resize) {
            self.hold(w, view, (630, 470), C::StartResize(Edge::BottomRight))
                .await;
            input::drag(&self.app, 80, 60).await;
            input::release(&self.app).await;
            self.until(w, "resized", |s| s.width > 680 && s.height > 510)
                .await;
        }
        // Nothing sticks to a pointer whose button is up.
        let _ = self.change(w, C::StartDrag).await;
        self.change(w, C::ToggleMaximize).await.expect("maximized");
        self.until(w, "maximized", |s| s.maximized).await;
        self.change(w, C::ToggleMaximize).await.expect("restored");
        self.until(w, "restored", |s| !s.maximized).await;

        for (bar, decorated) in [
            (TitleBar::Hidden, false),
            (TitleBar::Native, true),
            (TitleBar::None, false),
        ] {
            self.change(w, C::TitleBar(bar)).await.expect("a title bar");
            self.until(w, "its title bar", |s| s.decorated == decorated)
                .await;
            assert_eq!(self.chrome_of(w).await.title_bar, bar);
        }
        self.system_chrome(w, &state.features).await;
        self.close(w).await;
    }

    /// What only some systems have: it works, or says that it is not there.
    async fn system_chrome(&mut self, w: WindowRef, features: &[Feature]) {
        let button = ThumbButton {
            id: "play".into(),
            ..ThumbButton::default()
        };
        let here = std::env::current_exe().expect("this program");
        let here = here.to_string_lossy().into_owned();
        let tabbing = |id: &str| C::Tabbing {
            id: id.into(),
            mode: "preferred".into(),
        };
        for (feature, change) in [
            (Feature::Backdrop, C::Backdrop("mica".into())),
            (Feature::Vibrancy, C::Vibrancy("sidebar".into())),
            (
                Feature::TrafficLights,
                C::TrafficLights(PointSpec { x: 20, y: 18 }),
            ),
            (Feature::Document, C::DocumentEdited(true)),
            (Feature::Document, C::RepresentedFile(here.clone())),
            (Feature::Tabs, tabbing("docs")),
            (Feature::ThumbButtons, C::ThumbButtons(vec![button])),
        ] {
            let done = self.change(w, change.clone()).await;
            if features.contains(&feature) {
                assert_eq!(done, Ok(()), "{change:?}");
            } else {
                assert!(
                    matches!(done, Err(Error::Unsupported(_))),
                    "{change:?}: {done:?}"
                );
            }
        }
        let has = |f| features.contains(&f);
        let state = self.chrome_of(w).await;
        println!("  {state:?}");
        assert_eq!(state.backdrop == "mica", has(Feature::Backdrop));
        assert_eq!(state.vibrancy == "sidebar", has(Feature::Vibrancy));
        assert_eq!(state.traffic_light.is_some(), has(Feature::TrafficLights));
        assert_eq!(state.document_edited, has(Feature::Document));
        assert_eq!(state.represented_file == here, has(Feature::Document));
        assert_eq!(state.tabbing_id == "docs", has(Feature::Tabs));
        assert_eq!(state.thumb_buttons == 1, has(Feature::ThumbButtons));

        if has(Feature::Sheets) {
            let (child, _) = self.open("/blank").await;
            self.change(w, C::AttachSheet(child))
                .await
                .expect("a sheet");
            assert!(self.chrome_of(child).await.sheet);
            self.until(child, "the sheet", |s| s.visible).await;
            self.change(child, C::EndSheet).await.expect("ended");
            self.wait(&Event::Chrome {
                window: w,
                kind: ChromeEventKind::SheetEnded,
                id: String::new(),
            })
            .await;
            self.until(child, "put away", |s| !s.visible).await;
            self.close(child).await;
        }
        let task = JumpTask {
            title: "New window".into(),
            args: vec!["--new".into()],
            ..JumpTask::default()
        };
        let lists = self.app.call(|d| {
            let all = [d.set_jump_list(vec![task]), d.set_jump_list(Vec::new())];
            (d.app_features(), all)
        });
        let (app_features, lists) = lists.await.expect("running");
        for done in lists {
            assert_eq!(done.is_ok(), app_features.contains(&Feature::JumpList));
        }
        if app_features.contains(&Feature::Dock) {
            for policy in [ActivationPolicy::Accessory, ActivationPolicy::Regular] {
                let set = self.app.call(move |d| d.set_activation_policy(policy));
                assert_eq!(set.await.expect("running"), Ok(()));
            }
        }
    }
}
