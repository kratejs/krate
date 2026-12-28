//! What pages ask for, with devices the engine makes up.

use std::sync::{Arc, Mutex, PoisonError};

use krate_native_platform::permission::{
    Consent, DecidePermission, Kind, PermissionRequest, SourceKind, consent, sources,
};
use krate_native_platform::{Error, ORIGIN, ViewRef};

use crate::{Test, input};

/// What was asked, and the answers.
static ASKED: Mutex<(Vec<PermissionRequest>, bool)> = Mutex::new((Vec::new(), false));

/// Must run before there is a second thread.
pub fn made_up_devices() {
    for (name, value) in [
        ("KRATE_NATIVE_MOCK_CAPTURE", "1"),
        (
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--use-fake-device-for-media-stream",
        ),
    ] {
        // SAFETY: the caller guarantees it.
        unsafe { std::env::set_var(name, value) };
    }
}

pub fn decider() -> DecidePermission {
    Arc::new(|request| {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        asked.0.push(request);
        let allow = asked.1;
        Box::pin(async move { allow })
    })
}

fn answer(allow: bool) {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = (Vec::new(), allow);
}

/// What was asked since the last answer.
fn asked(view: ViewRef) -> Vec<Kind> {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let all = std::mem::take(&mut asked.0);
    for r in &all {
        assert_eq!((r.view, &*r.origin), (view, ORIGIN));
    }
    let mut kinds: Vec<Kind> = all.into_iter().flat_map(|r| r.kinds).collect();
    kinds.sort();
    kinds
}

/// Tells the kinds of the tracks a page gets, or why it gets none.
fn capture(how: &str) -> String {
    format!(
        "(async () => {{ let out; try {{ \
           const s = await navigator.mediaDevices.{how}; \
           out = s.getTracks().map((t) => t.kind).sort().join(); \
           s.getTracks().forEach((t) => t.stop()); \
         }} catch (e) {{ out = e.name; }} \
         fetch('/report', {{method: 'POST', body: JSON.stringify(out)}}); }})()"
    )
}

impl Test {
    pub async fn permissions(&mut self) {
        let (window, view) = self.open("/blank").await;
        // An engine may not ask again about what a page has.
        let cases: [(&str, bool, &[Kind], &str); 3] = [
            ("{video: true}", false, &[Kind::Camera], "NotAllowedError"),
            (
                "{audio: true}",
                false,
                &[Kind::Microphone],
                "NotAllowedError",
            ),
            (
                "{audio: true, video: true}",
                true,
                &[Kind::Camera, Kind::Microphone],
                "audio,video",
            ),
        ];
        for (wants, allow, kinds, gets) in cases {
            answer(allow);
            self.eval(view, &capture(&format!("getUserMedia({wants})")))
                .await;
            assert_eq!(self.report(view).await, gets, "{wants} {allow}");
            assert_eq!(asked(view), kinds, "{wants} {allow}");
        }

        answer(false);
        self.eval(
            view,
            "navigator.geolocation.getCurrentPosition(() => {}, (e) => \
             fetch('/report', {method: 'POST', body: JSON.stringify(e.code)}))",
        )
        .await;
        assert_eq!(self.report(view).await, 1, "the place is denied");
        assert_eq!(asked(view), [Kind::Location]);

        // The screen needs a click. Only the made-up one of WebKitGTK comes
        // without a picker.
        let allowed: &[bool] = if cfg!(target_os = "linux") {
            &[false, true]
        } else {
            &[false]
        };
        for allow in allowed {
            answer(*allow);
            let js = capture("getDisplayMedia({video: true})");
            let js = format!("onmousedown = () => {{ onmousedown = null; {js} }}; 0");
            self.eval(view, &js).await;
            self.until_page(view, "typeof onmousedown", "function")
                .await;
            input::press(&self.app, "test /blank", 60, 60).await;
            input::release(&self.app).await;
            let gets = if *allow { "video" } else { "NotAllowedError" };
            assert_eq!(self.report(view).await, gets, "the screen, {allow}");
            assert_eq!(asked(view), [Kind::Screen]);
        }
        self.close(window).await;

        if cfg!(target_os = "linux") {
            assert_eq!(consent(Kind::Camera).await, Ok(Consent::Unknown));
            assert!(matches!(sources(0), Err(Error::Unsupported(_))));
            return;
        }
        println!(
            "the switch of the camera: {:?}",
            consent(Kind::Camera).await
        );
        assert!(consent(Kind::ClipboardRead).await.is_err());
        let all = sources(64).expect("a list");
        let screen = all.first().expect("a screen");
        assert_eq!(screen.kind, SourceKind::Screen);
        assert!(screen.width > 0 && screen.height > 0, "{screen:?}");
        let png = screen.thumbnail.as_deref().unwrap_or(b"none");
        // macOS gives no picture without the permission.
        assert!(cfg!(target_os = "macos") || png.starts_with(b"\x89PNG"));
    }
}
