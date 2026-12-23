//! Shortcuts that work in every program: key grabs of X11 or the portal of a
//! Wayland desktop, Carbon's hot keys on macOS and `RegisterHotKey` on
//! Windows.

use std::fmt;
use std::sync::Arc;

use crate::{AppHandle, Result};

#[cfg(target_os = "linux")]
use crate::linux::shortcut as os;

/// Such as `Ctrl+Shift+K`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shortcut {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on a Mac, the Windows key, or Super.
    pub meta: bool,
    /// A letter, a digit or a name such as `F5`, `Space` and `Escape`.
    pub key: String,
}

impl Shortcut {
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        Self::parse_for(text, cfg!(target_os = "macos"))
    }

    /// `CmdOrCtrl` is Command on a Mac.
    fn parse_for(text: &str, mac: bool) -> std::result::Result<Self, String> {
        let mut out = Self::default();
        // The key of `Ctrl++` is the plus itself.
        let (mods, key) = match text.strip_suffix("++") {
            Some(mods) => (mods, "plus"),
            None => text.rsplit_once('+').unwrap_or(("", text)),
        };
        out.key = key.trim().to_owned();
        if out.key.is_empty() {
            return Err(format!("shortcut: {text:?} has no key"));
        }
        for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "cmdorctrl" | "commandorcontrol" if mac => out.meta = true,
                "cmdorctrl" | "commandorcontrol" | "ctrl" | "control" => out.control = true,
                "shift" => out.shift = true,
                "alt" | "option" => out.alt = true,
                "super" | "meta" | "win" | "cmd" | "command" => out.meta = true,
                _ => return Err(format!("shortcut: unknown modifier {m:?} in {text:?}")),
            }
        }
        let bare = !(out.control || out.alt || out.shift || out.meta);
        if bare && out.key.chars().count() == 1 {
            return Err(format!(
                "shortcut: {text:?} needs a modifier; a bare letter would steal typing system-wide"
            ));
        }
        Ok(out)
    }

    /// The names of the modifiers that are held.
    pub(crate) fn held(&self, names: [&'static str; 4]) -> Vec<&'static str> {
        let on = [self.control, self.alt, self.shift, self.meta];
        let held = on.into_iter().zip(names).filter(|(on, _)| *on);
        held.map(|(_, name)| name).collect()
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let meta = if cfg!(target_os = "macos") {
            "Cmd"
        } else if cfg!(windows) {
            "Win"
        } else {
            "Super"
        };
        for name in self.held(["Ctrl", "Alt", "Shift", meta]) {
            write!(f, "{name}+")?;
        }
        f.write_str(&self.key)
    }
}

/// Gets the name of the shortcut that was pressed, on any thread, and must not
/// block.
pub type OnPress = Arc<dyn Fn(String) + Send + Sync>;

/// The shortcuts of an app. A press is told as [`crate::Event::Shortcut`], or
/// to the function given here when that needs no main thread.
pub struct Shortcuts(os::Shortcuts);

impl Shortcuts {
    pub fn new(on_press: OnPress) -> Self {
        Self(os::Shortcuts::new(on_press))
    }

    pub async fn available(&self, app: Option<&AppHandle>) -> bool {
        self.0.available(app).await
    }

    /// Takes the keys for this app. `name` must be new. On Wayland the
    /// desktop asks the user.
    pub async fn register(
        &self,
        app: Option<&AppHandle>,
        name: &str,
        keys: &Shortcut,
    ) -> Result<()> {
        self.0.register(app, name, keys).await
    }

    /// Gives them back. An unknown name is fine.
    pub async fn unregister(&self, app: Option<&AppHandle>, name: &str) -> Result<()> {
        self.0.unregister(app, name).await
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    use super::{AppHandle, OnPress, Result, Shortcut};
    use crate::Error;

    pub struct Shortcuts;

    impl Shortcuts {
        pub fn new(_: OnPress) -> Self {
            Self
        }

        pub async fn available(&self, app: Option<&AppHandle>) -> bool {
            cfg!(any(windows, target_os = "macos")) && app.is_some()
        }

        pub async fn register(
            &self,
            app: Option<&AppHandle>,
            name: &str,
            keys: &Shortcut,
        ) -> Result<()> {
            let app =
                app.ok_or_else(|| Error::Unsupported("a global shortcut without a window".into()))?;
            let (name, keys) = (name.to_owned(), keys.clone());
            app.call(move |d| d.register_shortcut(&name, &keys)).await?
        }

        pub async fn unregister(&self, app: Option<&AppHandle>, name: &str) -> Result<()> {
            let Some(app) = app else { return Ok(()) };
            let name = name.to_owned();
            app.call(move |d| d.unregister_shortcut(&name)).await?
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_read() {
        let show = |text: &str, mac| {
            let s = Shortcut::parse_for(text, mac).expect(text);
            let held = s.held(["ctrl", "alt", "shift", "meta"]);
            format!("{} {}", held.join(" "), s.key)
        };
        assert_eq!(show("Ctrl+Shift+K", false), "ctrl shift K");
        assert_eq!(show("CmdOrCtrl + Space", false), "ctrl Space");
        assert_eq!(show("CmdOrCtrl+Space", true), "meta Space");
        assert_eq!(show("Option+Command+f5", false), "alt meta f5");
        assert_eq!(show("Ctrl++", false), "ctrl plus");
        assert_eq!(show("F5", false), " F5");
        for (bad, why) in [
            ("", "no key"),
            ("Ctrl+", "no key"),
            ("Hyper+K", "unknown modifier \"Hyper\""),
            ("k", "needs a modifier"),
        ] {
            let e = Shortcut::parse(bad).expect_err(bad);
            assert!(e.contains(why), "{bad}: {e}");
        }
        assert_eq!(
            Shortcut::parse("shift+alt+x").expect("keys").to_string(),
            "Alt+Shift+x"
        );
    }
}
