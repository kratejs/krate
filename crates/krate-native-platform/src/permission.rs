//! What pages ask the user for: camera, microphone, screen, location,
//! notifications and the clipboard. The engine asks this crate, which asks the
//! app. The system may have a switch of its own on top.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::{AppHandle, Error, Options, Result, ViewRef, os};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Camera,
    Microphone,
    Screen,
    Location,
    Notifications,
    ClipboardRead,
    /// Something this crate has no name for.
    Other,
}

impl Kind {
    /// All that an app can decide about.
    pub const ALL: [Self; 6] = [
        Self::Camera,
        Self::Microphone,
        Self::Screen,
        Self::Location,
        Self::Notifications,
        Self::ClipboardRead,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Screen => "screen",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::ClipboardRead => "clipboardRead",
            Self::Other => "other",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// Whether a system can have a switch for it.
    pub fn has_switch(self) -> bool {
        matches!(
            self,
            Self::Camera | Self::Microphone | Self::Screen | Self::Location
        )
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One question of a page. Camera and microphone can come together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    pub id: u64,
    pub view: ViewRef,
    /// The origin of the page or frame that asks.
    pub origin: String,
    pub kinds: Vec<Kind>,
}

/// Decides whether a page may.
pub type DecidePermission =
    Arc<dyn Fn(PermissionRequest) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// Asks the app and tells `answer` on some thread. No kinds and an app that
/// panics are a no.
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn decide(
    options: &Options,
    view: ViewRef,
    origin: String,
    kinds: Vec<Kind>,
    answer: impl FnOnce(bool) + Send + 'static,
) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if kinds.is_empty() {
        answer(false);
        return;
    }
    let request = PermissionRequest {
        id: LAST.fetch_add(1, Ordering::Relaxed) + 1,
        view,
        origin,
        kinds,
    };
    let decide = options.decide_permission.clone();
    let runtime = options.runtime.clone();
    options.runtime.spawn(async move {
        let decided = runtime.spawn(async move { decide(request).await });
        answer(decided.await.unwrap_or(false));
    });
}

/// The switch of the system for the camera and the like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Consent {
    Granted,
    Denied,
    NotDetermined,
    /// The user cannot change it either.
    Restricted,
    /// There is no switch the app can read.
    Unknown,
}

/// Reads the switch without asking anybody.
pub async fn consent(kind: Kind) -> Result<Consent> {
    if !kind.has_switch() {
        return Err(Error::Unsupported(format!("a system switch for {kind}")));
    }
    os::media::consent(kind).await
}

/// Lets the system ask the user if it has not yet, and waits for the answer.
pub async fn ask_consent(app: &AppHandle, kind: Kind) -> Result<Consent> {
    match consent(kind).await? {
        Consent::NotDetermined => os::media::ask_consent(app, kind).await,
        known => Ok(known),
    }
}

/// A screen or window that can be captured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Source {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    /// The program a window belongs to, if that is known.
    pub app: String,
    pub width: i32,
    pub height: i32,
    /// A PNG.
    pub thumbnail: Option<Bytes>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Screen,
    Window,
}

/// Lists the screens and windows, with pictures `thumbnail` pixels wide unless
/// that is 0. It blocks its thread.
pub fn sources(thumbnail: u32) -> Result<Vec<Source>> {
    os::media::sources(thumbnail)
}

/// What macOS says in numbers.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod mac {
    use super::{Consent, Kind, Source, SourceKind};
    use crate::ORIGIN;

    /// `WKPermissionDecision`.
    pub const GRANT: isize = 1;
    pub const DENY: isize = 2;
    /// `WKDisplayCapturePermissionDecision`: shows the picker of the system.
    pub const SCREEN_PROMPT: isize = 1;
    pub const SCREEN_DENY: isize = 0;

    /// The kinds of a `WKMediaCaptureType`.
    pub fn capture_kinds(capture: isize) -> Vec<Kind> {
        match capture {
            0 => vec![Kind::Camera],
            1 => vec![Kind::Microphone],
            2 => vec![Kind::Camera, Kind::Microphone],
            _ => Vec::new(),
        }
    }

    pub fn origin(protocol: &str, host: &str, port: isize) -> String {
        if protocol.is_empty() && host.is_empty() {
            return ORIGIN.into();
        }
        let port = if port > 0 {
            format!(":{port}")
        } else {
            String::new()
        };
        format!("{protocol}://{host}{port}")
    }

    /// `AVAuthorizationStatus`.
    pub fn of_capture(status: isize) -> Consent {
        match status {
            0 => Consent::NotDetermined,
            1 => Consent::Restricted,
            2 => Consent::Denied,
            3 => Consent::Granted,
            _ => Consent::Unknown,
        }
    }

    /// `CLAuthorizationStatus`: always, or while the app is used.
    pub fn of_location(status: i32) -> Consent {
        match status {
            4 => Consent::Granted,
            other => of_capture(isize::try_from(other).unwrap_or(-1)),
        }
    }

    /// The system does not say whether the user has answered. Asking again
    /// does nothing then.
    pub fn of_screen(allowed: bool) -> Consent {
        if allowed {
            Consent::Granted
        } else {
            Consent::NotDetermined
        }
    }

    /// A row of `CGWindowListCopyWindowInfo`.
    #[derive(Default)]
    pub struct Row {
        pub number: u32,
        pub layer: i64,
        pub name: String,
        pub owner: String,
        pub width: f64,
        pub height: f64,
    }

    /// The window as a source, unless it is a menu, an icon or the like.
    pub fn window(row: Row) -> Option<Source> {
        if row.layer != 0 || row.width < 40.0 || row.height < 40.0 {
            return None;
        }
        let name = if row.name.is_empty() {
            row.owner.clone()
        } else {
            row.name
        };
        (!name.is_empty()).then(|| Source {
            id: format!("window:{}", row.number),
            kind: SourceKind::Window,
            name,
            app: row.owner,
            width: row.width as i32,
            height: row.height as i32,
            thumbnail: None,
        })
    }
}

/// What Windows and WebView2 say in numbers and words.
#[cfg(any(windows, test))]
pub(crate) mod win {
    use super::{Consent, Kind, Source, SourceKind};
    use crate::ORIGIN;

    /// The kind of a `COREWEBVIEW2_PERMISSION_KIND`; `None` stays with
    /// WebView2.
    pub fn kind(kind: i32) -> Option<Kind> {
        Some(match kind {
            1 => Kind::Microphone,
            2 => Kind::Camera,
            3 => Kind::Location,
            4 => Kind::Notifications,
            6 => Kind::ClipboardRead,
            _ => return None,
        })
    }

    /// The origin of the address that asks. Without one it is the app.
    pub fn origin(url: &str) -> String {
        let found = url.split_once("://").and_then(|(scheme, rest)| {
            let host = rest.split(['/', '?', '#']).next()?;
            let host = host.rsplit('@').next()?;
            (!scheme.is_empty() && !host.is_empty()).then(|| format!("{scheme}://{host}"))
        });
        found.unwrap_or_else(|| ORIGIN.into())
    }

    /// The name of a kind in the settings of Windows.
    pub fn setting(kind: Kind) -> Option<&'static str> {
        match kind {
            Kind::Camera => Some("webcam"),
            Kind::Microphone => Some("microphone"),
            Kind::Location => Some("location"),
            _ => None,
        }
    }

    /// The values of the machine, of the user and of the user's desktop
    /// programs: one no is enough.
    pub fn consent(values: &[String]) -> Consent {
        let any = |v: &str| values.iter().any(|x| x == v);
        if any("Deny") {
            Consent::Denied
        } else if any("Allow") {
            Consent::Granted
        } else {
            Consent::Unknown
        }
    }

    #[derive(Default)]
    pub struct Row {
        pub handle: usize,
        pub title: String,
        pub app: String,
        pub width: i32,
        pub height: i32,
        pub visible: bool,
        /// On another desktop, or a hidden shell of an app.
        pub cloaked: bool,
        pub tool: bool,
    }

    /// The window as a source, if a user would look for it in a list.
    pub fn window(row: Row) -> Option<Source> {
        let shown = row.visible && !row.cloaked && !row.tool;
        (shown && !row.title.is_empty() && row.width >= 40 && row.height >= 40).then(|| Source {
            id: format!("window:{}", row.handle),
            kind: SourceKind::Window,
            name: row.title,
            app: row.app,
            width: row.width,
            height: row.height,
            thumbnail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_have_the_names_of_the_manifest() {
        let names = Kind::ALL.map(Kind::name);
        assert_eq!(names, krate_native_proto::manifest::MEDIA_KINDS);
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.name()), Some(kind));
            let json = serde_json::to_string(&kind).expect("json");
            assert_eq!(json, format!("{:?}", kind.name()));
        }
        assert_eq!(Kind::parse("other"), None);
    }

    #[test]
    fn numbers_of_macos() {
        assert_eq!(mac::capture_kinds(2), [Kind::Camera, Kind::Microphone]);
        assert!(mac::capture_kinds(9).is_empty());
        assert_eq!(mac::origin("", "", 0), crate::ORIGIN);
        assert_eq!(mac::origin("https", "a.b", 8443), "https://a.b:8443");
        assert_eq!(mac::origin("krate", "app", 0), "krate://app");
        let states = [0, 1, 2, 3, 4].map(mac::of_capture);
        let location = [0, 1, 2, 3, 4].map(mac::of_location);
        use Consent::*;
        assert_eq!(
            states,
            [NotDetermined, Restricted, Denied, Granted, Unknown]
        );
        assert_eq!(
            location,
            [NotDetermined, Restricted, Denied, Granted, Granted]
        );
        assert_eq!(mac::of_screen(false), NotDetermined);
    }

    #[test]
    fn numbers_of_windows() {
        let kinds: Vec<_> = (0..12).filter_map(win::kind).collect();
        assert_eq!(kinds.len(), 5, "{kinds:?}");
        for (url, want) in [
            ("https://app.localhost/a?b", "https://app.localhost"),
            ("https://u:p@a.b:81#x", "https://a.b:81"),
            ("about:blank", crate::ORIGIN),
            ("", crate::ORIGIN),
        ] {
            assert_eq!(win::origin(url), want);
        }
        let state = |v: [&str; 3]| win::consent(&v.map(str::to_owned));
        assert_eq!(state(["Allow", "", "Deny"]), Consent::Denied);
        assert_eq!(state(["", "Allow", ""]), Consent::Granted);
        assert_eq!(state(["", "Prompt", ""]), Consent::Unknown);
        assert_eq!(win::setting(Kind::Screen), None);
    }

    #[test]
    fn windows_a_user_would_pick() {
        let mac_row = |layer, name: &str, owner: &str, width| mac::Row {
            number: 7,
            layer,
            name: name.into(),
            owner: owner.into(),
            width,
            height: 100.0,
        };
        let named = mac::window(mac_row(0, "", "Editor", 300.0)).expect("a window");
        assert_eq!((&*named.id, &*named.name), ("window:7", "Editor"));
        for row in [
            mac_row(25, "Clock", "Menu bar", 300.0),
            mac_row(0, "a", "b", 39.0),
            mac_row(0, "", "", 300.0),
        ] {
            assert_eq!(mac::window(row), None);
        }
        let row = |title: &str, visible, cloaked, tool, width| win::Row {
            handle: 42,
            title: title.into(),
            app: "editor".into(),
            width,
            height: 100,
            visible,
            cloaked,
            tool,
        };
        let found = win::window(row("Notes", true, false, false, 300)).expect("a window");
        assert_eq!((&*found.id, &*found.app), ("window:42", "editor"));
        for row in [
            row("Notes", false, false, false, 300),
            row("Notes", true, true, false, 300),
            row("Notes", true, false, true, 300),
            row("", true, false, false, 300),
            row("Notes", true, false, false, 39),
        ] {
            assert_eq!(win::window(row), None);
        }
    }
}
