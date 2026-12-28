//! The badge and the progress on the app's icon: `ITaskbarList3` on Windows,
//! the dock tile of macOS and the launcher signal of Unity on Linux, which
//! Dash to Dock, Plasma and Plank show.

use serde::Serialize;

use crate::{AppHandle, Result};

#[cfg(target_os = "linux")]
use crate::linux::launcher as os;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgressState {
    #[default]
    None,
    Normal,
    /// Something goes on, but nobody knows how far it is. Linux shows nothing.
    Indeterminate,
    /// Red on Windows, as `Paused` is yellow. Elsewhere like `Normal`.
    Error,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Progress {
    pub state: ProgressState,
    /// From 0 to 1; 0 in a state without a value.
    pub value: f64,
}

impl Progress {
    pub fn new(state: &str, value: f64) -> std::result::Result<Self, String> {
        const STATES: &str = "none, normal, indeterminate, error or paused";
        let state = match state {
            "none" => ProgressState::None,
            "normal" => ProgressState::Normal,
            "indeterminate" => ProgressState::Indeterminate,
            "error" => ProgressState::Error,
            "paused" => ProgressState::Paused,
            "" => return Err(format!("progress state is required ({STATES})")),
            other => {
                return Err(format!("unknown progress state {other:?} (want {STATES})"));
            }
        };
        let mut progress = Self { state, value: 0.0 };
        if progress.has_value() {
            if !value.is_finite() {
                return Err("progress value must be a finite number between 0 and 1".into());
            }
            progress.value = value.clamp(0.0, 1.0);
        }
        Ok(progress)
    }

    pub(crate) fn has_value(&self) -> bool {
        !matches!(
            self.state,
            ProgressState::None | ProgressState::Indeterminate
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BadgeChange {
    /// None when it is empty.
    Text(String),
    Progress(Progress),
    /// Asks for the user's attention, or no more.
    Urgent(bool),
}

/// The icon of an app in the dock, taskbar or launcher.
pub struct Badge(os::Badge);

impl Badge {
    pub fn new(app_id: &str) -> Self {
        Self(os::Badge::new(app_id))
    }

    pub async fn available(&self, app: Option<&AppHandle>) -> bool {
        self.0.available(app).await
    }

    pub async fn change(&self, app: Option<&AppHandle>, change: BadgeChange) -> Result<()> {
        self.0.change(app, change).await
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    use super::{AppHandle, BadgeChange, Result};
    use crate::Error;

    pub struct Badge;

    impl Badge {
        pub fn new(_: &str) -> Self {
            Self
        }

        pub async fn available(&self, app: Option<&AppHandle>) -> bool {
            cfg!(any(windows, target_os = "macos")) && app.is_some()
        }

        pub async fn change(&self, app: Option<&AppHandle>, change: BadgeChange) -> Result<()> {
            let app = app.ok_or_else(|| {
                Error::Unsupported("a badge on the app icon without a window".into())
            })?;
            app.call(move |d| d.change_badge(change)).await?
        }
    }
}

/// The picture Windows lays over the button in the taskbar.
#[cfg(any(windows, test))]
pub(crate) mod overlay {
    use crate::image::Image;

    const RED: [u8; 4] = [0xd9, 0x2d, 0x20, 0xff];
    const WHITE: [u8; 4] = [0xff; 4];

    /// A glyph of 3 by 5 points; each row has three bits, the left one first.
    fn glyph(c: char) -> [u8; 5] {
        match c {
            '0' => [7, 5, 5, 5, 7],
            '1' => [2, 6, 2, 2, 7],
            '2' => [7, 1, 7, 4, 7],
            '3' => [7, 1, 7, 1, 7],
            '4' => [5, 5, 7, 1, 1],
            '5' => [7, 4, 7, 1, 7],
            '6' => [7, 4, 7, 5, 7],
            '7' => [7, 1, 1, 1, 1],
            '8' => [7, 5, 7, 5, 7],
            '9' => [7, 5, 7, 1, 7],
            '+' => [0, 2, 7, 2, 0],
            '!' => [2, 2, 2, 0, 2],
            // A dot for any other.
            _ => [0, 0, 2, 0, 0],
        }
    }

    /// What fits of a text: a count up to 99, two glyphs, or a mark.
    pub fn label(text: &str) -> String {
        let text = text.trim();
        match text.parse::<u64>() {
            Ok(n) if n > 99 => "99+".into(),
            Ok(n) => n.to_string(),
            Err(_) if text.chars().count() <= 2 => text.into(),
            Err(_) => "!".into(),
        }
    }

    /// A red disc with the text on it.
    pub fn picture(text: &str, size: u32) -> Image {
        let n = size as usize;
        let mut pixels = vec![[0u8; 4]; n * n];
        let middle = f64::from(size) / 2.0;
        for (at, pixel) in pixels.iter_mut().enumerate() {
            let from = |i: usize| i as f64 + 0.5 - middle;
            if from(at % n).hypot(from(at / n)) <= middle {
                *pixel = RED;
            }
        }
        let label: Vec<char> = label(text).chars().collect();
        // A glyph and the space after it, but for the last one.
        let columns = (label.len() * 4).saturating_sub(1).max(1);
        let point = (n * 7 / 10 / columns).min(n * 6 / 10 / 5).max(1);
        let left = n.saturating_sub(columns * point) / 2;
        let top = n.saturating_sub(5 * point) / 2;
        for (i, c) in label.into_iter().enumerate() {
            for (row, bits) in glyph(c).into_iter().enumerate() {
                for column in (0..3).filter(|column| bits & (4 >> column) != 0) {
                    let (x, y) = (left + (i * 4 + column) * point, top + row * point);
                    for y in y..(y + point).min(n) {
                        pixels[y * n + x.min(n)..y * n + (x + point).min(n)].fill(WHITE);
                    }
                }
            }
        }
        Image {
            width: size,
            height: size,
            rgba: pixels.concat(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_checked() {
        let value = |state, value| Progress::new(state, value).expect(state).value;
        assert_eq!(value("normal", 0.5), 0.5);
        assert_eq!(value("error", 7.0), 1.0);
        assert_eq!(value("paused", -1.0), 0.0);
        assert_eq!(value("indeterminate", 0.5), 0.0);
        assert_eq!(value("none", f64::NAN), 0.0);
        for (state, value) in [("", 0.0), ("busy", 0.0), ("normal", f64::NAN)] {
            Progress::new(state, value).expect_err(state);
        }
        let json = serde_json::to_string(&Progress::new("normal", 0.5).expect("progress"));
        assert_eq!(json.expect("json"), r#"{"state":"normal","value":0.5}"#);
    }

    #[test]
    fn the_overlay_says_what_fits() {
        for (text, shown) in [
            ("3", "3"),
            (" 99 ", "99"),
            ("100", "99+"),
            ("hi", "hi"),
            ("new", "!"),
        ] {
            assert_eq!(overlay::label(text), shown);
        }
        let image = overlay::picture("1", 32);
        let at = |x: usize, y: usize| &image.rgba[(y * 32 + x) * 4..][..4];
        assert_eq!(at(0, 0), [0, 0, 0, 0], "outside the disc");
        assert_eq!(at(16, 1), [0xd9, 0x2d, 0x20, 0xff]);
        assert_eq!(at(16, 16), [0xff; 4], "the stroke of the 1");
        // Every text fits into every size.
        for size in [1, 7, 16, 48] {
            for text in ["", "8", "100", "+!"] {
                assert_eq!(
                    overlay::picture(text, size).rgba.len(),
                    (size * size * 4) as usize
                );
            }
        }
    }
}
