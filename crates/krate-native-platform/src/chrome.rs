//! What surrounds a page: title bars, backdrops, drag regions, tabs, sheets,
//! the taskbar and the dock.
//!
//! No system has all of it. A [`Feature`] names a part, and what a system
//! lacks answers [`Error::Unsupported`].

use std::path::PathBuf;

use bytes::Bytes;
use krate_native_proto::chrome::DEFAULT_OVERLAY_HEIGHT;
use krate_native_proto::manifest::{ChromeSpec, OverlaySpec, PointSpec};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, WindowRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleBar {
    #[default]
    Native,
    /// No bar, but the system's window buttons stay where it has them: the
    /// traffic lights of macOS.
    Hidden,
    /// Neither bar nor buttons.
    None,
}

impl TitleBar {
    /// The empty name is the native one. `None` for a name that is no style.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "" | "native" => Some(Self::Native),
            "hidden" => Some(Self::Hidden),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn is_custom(self) -> bool {
        self != Self::Native
    }
}

/// The names `app.supports` knows as `chrome:<name>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Feature {
    TitleBar,
    Transparent,
    Backdrop,
    Vibrancy,
    TitleBarOverlay,
    TrafficLights,
    Drag,
    Resize,
    Document,
    Sheets,
    Tabs,
    ThumbButtons,
    JumpList,
    Share,
    Dock,
}

impl Feature {
    /// The error of a system without it.
    pub(crate) fn missing(self) -> Error {
        Error::Unsupported(
            match self {
                Self::TitleBar => "changing the title bar",
                Self::Transparent => "a transparent window",
                Self::Backdrop => "a window backdrop (Mica, Acrylic: Windows 11 22H2 and later)",
                Self::Vibrancy => "vibrancy (a macOS feature)",
                Self::TitleBarOverlay => {
                    "a title bar overlay (it belongs to a hidden title bar on Windows)"
                }
                Self::TrafficLights => "moving the traffic lights (a macOS feature)",
                Self::Drag => "dragging the window",
                Self::Resize => "resizing the window from the page",
                Self::Document => "the document state of a window (a macOS feature)",
                Self::Sheets => "a sheet (a macOS feature)",
                Self::Tabs => "native window tabs (a macOS feature)",
                Self::ThumbButtons => "taskbar thumbnail buttons (a Windows feature)",
                Self::JumpList => "a jump list (a Windows feature)",
                Self::Share => "the system share menu (a macOS feature)",
                Self::Dock => "the dock icon (a macOS feature)",
            }
            .into(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Edge {
    // In the order of `GdkWindowEdge`.
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// The caption buttons over a hidden title bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlay {
    /// Empty for the colors of the system.
    pub color: String,
    pub symbol_color: String,
    pub height: i64,
}

impl Default for Overlay {
    fn default() -> Self {
        Self::from(&OverlaySpec::default())
    }
}

impl From<&OverlaySpec> for Overlay {
    fn from(o: &OverlaySpec) -> Self {
        Self {
            color: o.color.clone(),
            symbol_color: o.symbol_color.clone(),
            height: if o.height > 0 {
                o.height
            } else {
                DEFAULT_OVERLAY_HEIGHT
            },
        }
    }
}

/// How a window looks, as far as the app decides it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Look {
    pub title_bar: TitleBar,
    pub transparent: bool,
    /// A name of `chrome::BACKDROPS`, never "none".
    pub backdrop: Option<String>,
    /// A name of `chrome::VIBRANCIES`.
    pub vibrancy: Option<String>,
    pub overlay: Option<Overlay>,
    pub traffic_light: Option<PointSpec>,
}

fn named(name: &str) -> Option<String> {
    (!name.is_empty() && name != "none").then(|| name.to_owned())
}

impl Look {
    /// What a new window looks like. A setting for another system is ignored,
    /// so one configuration serves them all.
    pub fn new(spec: &ChromeSpec, features: &[Feature], overlays: bool) -> Self {
        let has = |f| features.contains(&f);
        let mut look = Self {
            title_bar: TitleBar::named(&spec.title_bar).unwrap_or_default(),
            transparent: spec.transparent && has(Feature::Transparent),
            backdrop: named(&spec.backdrop).filter(|_| has(Feature::Backdrop)),
            vibrancy: named(&spec.vibrancy).filter(|_| has(Feature::Vibrancy)),
            overlay: spec.title_bar_overlay.as_ref().map(Overlay::from),
            traffic_light: spec
                .traffic_light_position
                .clone()
                .filter(|_| has(Feature::TrafficLights)),
        };
        look.settle(overlays);
        look
    }

    /// Only a hidden title bar has an overlay, and always one where the
    /// system draws it.
    fn settle(&mut self, overlays: bool) {
        if !overlays || self.title_bar != TitleBar::Hidden {
            self.overlay = None;
        } else if self.overlay.is_none() {
            self.overlay = Some(Overlay::default());
        }
    }

    /// Whether what is behind the window or its material shows through the
    /// page.
    pub fn glass(&self) -> bool {
        self.transparent || self.backdrop.is_some() || self.vibrancy.is_some()
    }

    /// The look after a change. `None` when the change is not about looks.
    /// Taking away what a system never has is fine everywhere.
    pub fn with(
        &self,
        change: &ChromeChange,
        features: &[Feature],
        overlays: bool,
    ) -> Option<Result<Self>> {
        let need = |wanted: bool, f: Feature| {
            if !wanted || features.contains(&f) {
                Ok(())
            } else {
                Err(f.missing())
            }
        };
        let mut look = self.clone();
        let allowed = match change {
            ChromeChange::TitleBar(bar) => {
                look.title_bar = *bar;
                need(true, Feature::TitleBar)
            }
            ChromeChange::Backdrop(name) => {
                look.backdrop = named(name);
                need(look.backdrop.is_some(), Feature::Backdrop)
            }
            ChromeChange::Vibrancy(name) => {
                look.vibrancy = named(name);
                need(look.vibrancy.is_some(), Feature::Vibrancy)
            }
            ChromeChange::Overlay(overlay) => {
                look.overlay.clone_from(overlay);
                if overlay.is_some() && !(overlays && self.title_bar == TitleBar::Hidden) {
                    Err(Feature::TitleBarOverlay.missing())
                } else {
                    Ok(())
                }
            }
            ChromeChange::TrafficLights(at) => {
                look.traffic_light = Some(at.clone());
                need(true, Feature::TrafficLights)
            }
            _ => return None,
        };
        look.settle(overlays);
        Some(allowed.map(|()| look))
    }

    /// The part of a window's state that the look decides.
    pub fn state(&self, features: Vec<Feature>) -> ChromeState {
        ChromeState {
            title_bar: self.title_bar,
            transparent: self.glass(),
            backdrop: self.backdrop.clone().unwrap_or_default(),
            vibrancy: self.vibrancy.clone().unwrap_or_default(),
            overlay: self.overlay.clone(),
            traffic_light: self.traffic_light.clone(),
            tabs: 1,
            features,
            ..ChromeState::default()
        }
    }
}

/// The chrome of a window, as the SDK tells it.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeState {
    pub title_bar: TitleBar,
    pub transparent: bool,
    pub backdrop: String,
    pub vibrancy: String,
    pub overlay: Option<Overlay>,
    pub traffic_light: Option<PointSpec>,
    pub document_edited: bool,
    pub represented_file: String,
    pub tabbing_id: String,
    pub tabbing_mode: String,
    /// The windows in its tab group, itself included.
    pub tabs: usize,
    /// It is shown as a sheet of another window.
    pub sheet: bool,
    pub thumb_buttons: usize,
    /// The engine itself honors the CSS property `app-region`.
    pub native_regions: bool,
    pub features: Vec<Feature>,
    #[serde(skip)]
    pub resizable: bool,
    /// The system gives a window without a title bar no edges to resize it,
    /// so the page draws them.
    #[serde(skip)]
    pub page_edges: bool,
}

/// What can be asked of the chrome of a window.
#[derive(Debug, Clone, PartialEq)]
pub enum ChromeChange {
    TitleBar(TitleBar),
    /// A name of `chrome::BACKDROPS`; empty is "none".
    Backdrop(String),
    /// A name of `chrome::VIBRANCIES`; empty takes it away.
    Vibrancy(String),
    /// `None` is the overlay of the system.
    Overlay(Option<Overlay>),
    TrafficLights(PointSpec),
    /// Moves the window with the pointer, whose button is down.
    StartDrag,
    StartResize(Edge),
    ToggleMaximize,
    /// What a double click on a title bar does. On macOS the user chooses.
    DoubleClick,
    DocumentEdited(bool),
    /// The file whose icon the title bar shows; empty for none.
    RepresentedFile(String),
    /// Shows another window as a sheet of this one.
    AttachSheet(WindowRef),
    /// Ends the sheet this window is.
    EndSheet,
    /// Windows with the same identifier tab together. The mode is one of
    /// `chrome::TABBING_MODES`; empty is "auto".
    Tabbing {
        id: String,
        mode: String,
    },
    MergeWindows,
    MoveTabToNewWindow,
    /// Replaces the buttons in the taskbar thumbnail.
    ThumbButtons(Vec<ThumbButton>),
}

impl ChromeChange {
    /// What a system must have for it. Looks are checked by [`Look::with`].
    pub(crate) fn feature(&self) -> Feature {
        match self {
            Self::TitleBar(_) | Self::ToggleMaximize | Self::DoubleClick => Feature::TitleBar,
            Self::Backdrop(_) => Feature::Backdrop,
            Self::Vibrancy(_) => Feature::Vibrancy,
            Self::Overlay(_) => Feature::TitleBarOverlay,
            Self::TrafficLights(_) => Feature::TrafficLights,
            Self::StartDrag => Feature::Drag,
            Self::StartResize(_) => Feature::Resize,
            Self::DocumentEdited(_) | Self::RepresentedFile(_) => Feature::Document,
            Self::AttachSheet(_) | Self::EndSheet => Feature::Sheets,
            Self::Tabbing { .. } | Self::MergeWindows | Self::MoveTabToNewWindow => Feature::Tabs,
            Self::ThumbButtons(_) => Feature::ThumbButtons,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChromeEventKind {
    /// The user asked for a new tab.
    NewTab,
    TabsChanged,
    /// A button in the taskbar thumbnail was clicked.
    ThumbClick,
    /// The window's sheet closed.
    SheetEnded,
}

/// A button in the taskbar thumbnail of a window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThumbButton {
    pub id: String,
    pub tooltip: String,
    /// A PNG image; empty for none.
    pub icon: Bytes,
    pub disabled: bool,
    pub hidden: bool,
    pub dismiss_on_click: bool,
}

/// The slots of a taskbar thumbnail.
pub const MAX_THUMB_BUTTONS: usize = 7;
const MAX_THUMB_ICON: usize = 1 << 20;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

impl ThumbButton {
    pub fn validate(list: &[Self]) -> std::result::Result<(), String> {
        if list.len() > MAX_THUMB_BUTTONS {
            return Err(format!(
                "a taskbar thumbnail holds at most {MAX_THUMB_BUTTONS} buttons, got {}",
                list.len()
            ));
        }
        for (i, b) in list.iter().enumerate() {
            let id = &b.id;
            if id.is_empty() {
                return Err(format!("thumbnail button {i} has no id"));
            }
            if list[..i].iter().any(|other| other.id == *id) {
                return Err(format!("thumbnail button id {id:?} is used twice"));
            }
            if utf16_len(&b.tooltip) > 259 {
                return Err(format!(
                    "thumbnail button {id:?}: tooltip is longer than 259 characters"
                ));
            }
            if b.icon.len() > MAX_THUMB_ICON {
                return Err(format!(
                    "thumbnail button {id:?}: icon is larger than 1 MiB"
                ));
            }
        }
        Ok(())
    }

    /// What a screen reader says: a button has only its icon otherwise.
    pub fn name(&self) -> &str {
        if self.tooltip.trim().is_empty() {
            &self.id
        } else {
            &self.tooltip
        }
    }
}

/// A task in the jump list of the taskbar. Choosing it starts the app with
/// its arguments.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JumpTask {
    pub title: String,
    pub args: Vec<String>,
    pub description: String,
    /// An .exe or .ico file, and which icon in it.
    pub icon_path: String,
    pub icon_index: i32,
}

const MAX_JUMP_TASKS: usize = 20;

/// Whether a path is absolute on Windows or on Unix, whatever runs here.
fn is_absolute_anywhere(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || p.starts_with(r"\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

impl JumpTask {
    pub fn validate(list: &[Self]) -> std::result::Result<(), String> {
        if list.len() > MAX_JUMP_TASKS {
            return Err(format!(
                "a jump list holds at most {MAX_JUMP_TASKS} tasks, got {}",
                list.len()
            ));
        }
        for (i, t) in list.iter().enumerate() {
            let title = &t.title;
            if title.trim().is_empty() {
                return Err(format!("jump task {i} has no title"));
            }
            if utf16_len(title) > 256 || utf16_len(&t.description) > 512 {
                return Err(format!(
                    "jump task {title:?}: title or description is too long"
                ));
            }
            let texts = [title, &t.description, &t.icon_path];
            if texts.into_iter().chain(&t.args).any(|s| s.contains('\0')) {
                return Err(format!("jump task {title:?} contains a NUL character"));
            }
            let icon = &t.icon_path;
            if !icon.is_empty() && !is_absolute_anywhere(icon) && !icon.starts_with('%') {
                return Err(format!("jump task {title:?}: iconPath must be absolute"));
            }
        }
        Ok(())
    }

    /// The command line it starts the app with. The shell has flags of its
    /// own, so arguments that look like flags follow a `--`.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn command_line(&self) -> String {
        let flags = self.args.iter().any(|a| a.starts_with('-') && a != "--");
        let end = flags.then_some("--");
        let args = end.into_iter().chain(self.args.iter().map(String::as_str));
        args.map(quote).collect::<Vec<_>>().join(" ")
    }
}

/// Quotes an argument the way `CommandLineToArgvW` undoes it.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                // Those before a quote count twice, and one is for itself.
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// What the share menu offers.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct ShareItems {
    pub text: String,
    /// http, https and mailto only.
    pub urls: Vec<String>,
    pub files: Vec<PathBuf>,
}

impl ShareItems {
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.text.is_empty() && self.urls.is_empty() && self.files.is_empty() {
            return Err("share needs text, a URL or a file".into());
        }
        if self.urls.len() + self.files.len() > 50 {
            return Err("share takes at most 50 URLs and files".into());
        }
        if self.text.len() > 1 << 20 {
            return Err("share text is larger than 1 MiB".into());
        }
        for url in &self.urls {
            let scheme = url.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
            if !matches!(scheme.as_deref(), Some("http" | "https" | "mailto")) {
                return Err(format!(
                    "share URL {url:?} must be an http, https or mailto URL"
                ));
            }
        }
        for file in &self.files {
            if !file.is_absolute() || file.to_string_lossy().contains('\0') {
                return Err(format!("share file {file:?} must be an absolute path"));
            }
        }
        Ok(())
    }
}

/// How the app appears in the dock and the app switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActivationPolicy {
    Regular,
    /// No dock icon and no menu bar.
    Accessory,
    Prohibited,
}

/// The frame of a window whose title bar the app draws, in the pixels of the
/// screen. Windows asks for it; the answers are here, where they are tested.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod frame {
    use super::Edge;

    /// The top of the client area: that of the window, so that the caption
    /// becomes client area. A maximized window hangs its resize frame over
    /// the edges of the screen on every side, and that part stays outside.
    pub fn client_top(top: i32, bottom: i32, default_bottom: i32, maximized: bool) -> i32 {
        if maximized {
            top + (bottom - default_bottom)
        } else {
            top
        }
    }

    /// The edge under a point of a window of this size.
    pub fn edge_at(size: (i32, i32), at: (i32, i32), border: i32) -> Option<Edge> {
        let near = |n: i32, length: i32| (n < border, n >= length - border);
        let (left, right) = near(at.0, size.0);
        let (top, bottom) = near(at.1, size.1);
        Some(match (top, bottom, left, right) {
            (true, _, true, _) => Edge::TopLeft,
            (true, _, _, true) => Edge::TopRight,
            (_, true, true, _) => Edge::BottomLeft,
            (_, true, _, true) => Edge::BottomRight,
            (true, ..) => Edge::Top,
            (_, true, ..) => Edge::Bottom,
            (_, _, true, _) => Edge::Left,
            (_, _, _, true) => Edge::Right,
            _ => return None,
        })
    }

    /// The buttons of a taskbar thumbnail are numbered from 1, so that a
    /// click is never taken for a menu command.
    pub fn thumb_slot(id: u32) -> Option<usize> {
        let slot = usize::try_from(id.checked_sub(1)?).ok()?;
        (slot < super::MAX_THUMB_BUTTONS).then_some(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[Feature] = &[
        Feature::TitleBar,
        Feature::Transparent,
        Feature::Backdrop,
        Feature::Vibrancy,
        Feature::TrafficLights,
    ];

    fn spec() -> ChromeSpec {
        ChromeSpec {
            title_bar: "hidden".into(),
            backdrop: "mica".into(),
            vibrancy: "sidebar".into(),
            traffic_light_position: Some(PointSpec { x: 1, y: 2 }),
            title_bar_overlay: Some(OverlaySpec {
                color: "#fff".into(),
                ..OverlaySpec::default()
            }),
            ..ChromeSpec::default()
        }
    }

    #[test]
    fn a_window_ignores_what_is_for_other_systems() {
        let gtk = Look::new(&spec(), &[Feature::TitleBar], false);
        assert_eq!(
            gtk,
            Look {
                title_bar: TitleBar::Hidden,
                ..Look::default()
            }
        );
        assert!(!gtk.glass());
        let windows = Look::new(&spec(), &[Feature::Backdrop], true);
        assert!(windows.glass() && windows.vibrancy.is_none());
        let overlay = windows.overlay.expect("a hidden bar has one");
        assert_eq!((overlay.color.as_str(), overlay.height), ("#fff", 32));
        let plain = Look::new(&ChromeSpec::default(), ALL, true);
        assert_eq!(plain, Look::default());
    }

    #[test]
    fn changes_of_the_look() {
        let look = Look::new(&spec(), ALL, true);
        let with = |c: &ChromeChange| look.with(c, ALL, true).expect("a look");
        let bare = with(&ChromeChange::TitleBar(TitleBar::None)).expect("allowed");
        assert_eq!(bare.overlay, None, "only a hidden bar has an overlay");
        let late = bare.with(&ChromeChange::Overlay(Some(Overlay::default())), ALL, true);
        assert!(matches!(late, Some(Err(Error::Unsupported(_)))));
        let reset = with(&ChromeChange::Overlay(None)).expect("allowed");
        assert_eq!(reset.overlay, Some(Overlay::default()));
        let opaque = with(&ChromeChange::Backdrop("none".into())).expect("allowed");
        assert!(opaque.backdrop.is_none() && opaque.glass(), "vibrancy");
        assert!(look.with(&ChromeChange::StartDrag, ALL, true).is_none());
        // A system without any of it.
        let plain = Look::default();
        for (change, fine) in [
            (ChromeChange::Backdrop(String::new()), true),
            (ChromeChange::Backdrop("none".into()), true),
            (ChromeChange::Backdrop("mica".into()), false),
            (ChromeChange::Vibrancy(String::new()), true),
            (ChromeChange::Vibrancy("menu".into()), false),
            (ChromeChange::Overlay(None), true),
            (ChromeChange::Overlay(Some(Overlay::default())), false),
            (ChromeChange::TrafficLights(PointSpec::default()), false),
        ] {
            let done = plain.with(&change, &[], false).expect("a look");
            assert_eq!(done.is_ok(), fine, "{change:?}");
        }
    }

    #[test]
    fn the_state_has_every_key() {
        let state = Look::new(&spec(), ALL, true).state(vec![Feature::TitleBar]);
        let json = serde_json::to_value(&state).expect("json");
        assert_eq!(
            json,
            serde_json::json!({
                "titleBar": "hidden", "transparent": true, "backdrop": "mica",
                "vibrancy": "sidebar",
                "overlay": {"color": "#fff", "symbolColor": "", "height": 32},
                "trafficLight": {"x": 1, "y": 2}, "documentEdited": false,
                "representedFile": "", "tabbingId": "", "tabbingMode": "", "tabs": 1,
                "sheet": false, "thumbButtons": 0, "nativeRegions": false,
                "features": ["titleBar"],
            })
        );
    }

    /// The other half of [`quote`], as `CommandLineToArgvW` documents it.
    fn split(line: &str) -> Vec<String> {
        let (mut out, mut arg, mut open) = (Vec::new(), None::<String>, false);
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let mut n = 1;
                    while chars.next_if_eq(&'\\').is_some() {
                        n += 1;
                    }
                    let quoted = chars.peek() == Some(&'"');
                    let arg = arg.get_or_insert_default();
                    arg.extend(std::iter::repeat_n('\\', if quoted { n / 2 } else { n }));
                    if quoted && n % 2 == 1 {
                        arg.extend(chars.next());
                    }
                }
                '"' => {
                    open = !open;
                    arg.get_or_insert_default();
                }
                ' ' | '\t' if !open => out.extend(arg.take()),
                c => arg.get_or_insert_default().push(c),
            }
        }
        out.extend(arg);
        out
    }

    #[test]
    fn a_task_gets_its_arguments_back() {
        for args in [
            &["a", "b c", ""][..],
            &[r"C:\dir with space\", r#"say "hi""#],
            &[r#"\\server\x"y"#, r"tail\\", "caf\u{e9}\t"],
            &[r#"\""#, r"\ \", "x\ny"],
        ] {
            let task = JumpTask {
                args: args.iter().map(|a| (*a).to_owned()).collect(),
                ..JumpTask::default()
            };
            assert_eq!(split(&task.command_line()), args);
        }
        let flags = |args: &[&str]| {
            JumpTask {
                args: args.iter().map(|a| (*a).to_owned()).collect(),
                ..JumpTask::default()
            }
            .command_line()
        };
        assert_eq!(flags(&["--new", "x"]), "-- --new x");
        assert_eq!(flags(&["x"]), "x");
        assert_eq!(flags(&["--", "x"]), "-- x");
        assert_eq!(flags(&[]), "");
    }

    #[test]
    fn lists_are_checked() {
        let thumb = |id: &str| ThumbButton {
            id: id.into(),
            ..ThumbButton::default()
        };
        assert_eq!(ThumbButton::validate(&[thumb("a"), thumb("b")]), Ok(()));
        let many: Vec<_> = (0..8).map(|n| thumb(&n.to_string())).collect();
        let long = ThumbButton {
            tooltip: "\u{1f600}".repeat(130),
            ..thumb("a")
        };
        for bad in [&[thumb("")][..], &[thumb("a"), thumb("a")], &many, &[long]] {
            assert!(ThumbButton::validate(bad).is_err(), "{bad:?}");
        }
        assert_eq!(thumb("a").name(), "a");

        let task = |title: &str, icon: &str| JumpTask {
            title: title.into(),
            icon_path: icon.into(),
            ..JumpTask::default()
        };
        for icon in ["", r"C:\a.ico", "c:/a.ico", r"\\s\a.exe", "%WINDIR%\\a.exe"] {
            assert_eq!(JumpTask::validate(&[task("a", icon)]), Ok(()), "{icon}");
        }
        let many = vec![task("a", ""); 21];
        for bad in [
            &[task(" ", "")][..],
            &[task("a\0", "")],
            &[task("a", "a.ico")],
            &many,
        ] {
            assert!(JumpTask::validate(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_safe_things_are_shared() {
        let urls = |url: &str| ShareItems {
            urls: vec![url.into()],
            ..ShareItems::default()
        };
        for good in ["https://a.example/x", "HTTP://a", "mailto:a@example.com"] {
            assert_eq!(urls(good).validate(), Ok(()));
        }
        for bad in ["file:///etc/passwd", "javascript:1", "a.example", ""] {
            assert!(urls(bad).validate().is_err(), "{bad}");
        }
        assert!(ShareItems::default().validate().is_err());
        let relative = ShareItems {
            files: vec!["a.txt".into()],
            ..ShareItems::default()
        };
        assert!(relative.validate().is_err());
    }

    #[test]
    fn the_frame_of_a_custom_title_bar() {
        use frame::{client_top, edge_at, thumb_slot};
        assert_eq!(client_top(100, 700, 692, false), 100);
        assert_eq!(client_top(-8, 1048, 1040, true), 0);
        let at = |x, y| edge_at((200, 100), (x, y), 8);
        assert_eq!(at(0, 0), Some(Edge::TopLeft));
        assert_eq!(at(199, 0), Some(Edge::TopRight));
        assert_eq!(at(7, 99), Some(Edge::BottomLeft));
        assert_eq!(at(192, 92), Some(Edge::BottomRight));
        assert_eq!(at(100, 7), Some(Edge::Top));
        assert_eq!(at(100, 92), Some(Edge::Bottom));
        assert_eq!(at(7, 50), Some(Edge::Left));
        assert_eq!(at(192, 50), Some(Edge::Right));
        assert_eq!(at(100, 50), None);
        assert_eq!(edge_at((200, 100), (0, 0), 0), None, "cannot be resized");
        assert_eq!(thumb_slot(0), None);
        assert_eq!(thumb_slot(1), Some(0));
        assert_eq!(thumb_slot(7), Some(6));
        assert_eq!(thumb_slot(8), None);
    }
}
