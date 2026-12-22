//! Accelerators such as `CmdOrCtrl+Shift+S`, for the menus of Windows and
//! macOS. GTK parses its own.

/// The keys with a name, their virtual key code on Windows and their
/// character in a menu of macOS (`NSEvent.h` for those that print nothing).
const NAMED: &[(&str, u16, &str)] = &[
    ("up", 0x26, "\u{f700}"),
    ("down", 0x28, "\u{f701}"),
    ("left", 0x25, "\u{f702}"),
    ("right", 0x27, "\u{f703}"),
    ("insert", 0x2d, "\u{f727}"),
    ("delete", 0x2e, "\u{f728}"),
    ("home", 0x24, "\u{f729}"),
    ("end", 0x23, "\u{f72b}"),
    ("pageup", 0x21, "\u{f72c}"),
    ("pagedown", 0x22, "\u{f72d}"),
    ("space", 0x20, " "),
    ("enter", 0x0d, "\r"),
    ("return", 0x0d, "\r"),
    ("tab", 0x09, "\t"),
    ("esc", 0x1b, "\u{1b}"),
    ("escape", 0x1b, "\u{1b}"),
    ("backspace", 0x08, "\u{8}"),
    ("plus", 0xbb, "+"),
    ("equal", 0xbb, "="),
    ("minus", 0xbd, "-"),
    ("comma", 0xbc, ","),
    ("period", 0xbe, "."),
    ("slash", 0xbf, "/"),
    ("semicolon", 0xba, ";"),
    ("grave", 0xc0, "`"),
    ("leftbracket", 0xdb, "["),
    ("backslash", 0xdc, "\\"),
    ("rightbracket", 0xdd, "]"),
    ("quote", 0xde, "'"),
];

fn function_key(key: &str) -> Option<u16> {
    let digits = key.strip_prefix('f')?;
    let n: u16 = digits.parse().ok().filter(|_| !digits.starts_with('0'))?;
    (1..=20).contains(&n).then_some(n)
}

/// The virtual key code of Windows for the lower-case name of a key.
pub(crate) fn virtual_key(key: &str) -> Option<u16> {
    if let Some(n) = function_key(key) {
        return Some(0x6f + n);
    }
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase() as u16);
        }
        return NAMED
            .iter()
            .find(|(.., mac)| *mac == key)
            .map(|(_, vk, _)| *vk);
    }
    NAMED
        .iter()
        .find(|(name, ..)| *name == key)
        .map(|(_, vk, _)| *vk)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Accelerator {
    /// The command key of a Mac, Ctrl elsewhere.
    pub command: bool,
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    key: String,
}

impl Accelerator {
    /// `None` for text that names no key.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        // The key of `Ctrl++` is the plus itself.
        let (mods, key) = match text.strip_suffix('+') {
            Some(mods) => (mods.strip_suffix('+').unwrap_or(mods), "plus"),
            None => text.rsplit_once('+').unwrap_or(("", text)),
        };
        let mut out = Self {
            key: key.trim().to_lowercase(),
            ..Self::default()
        };
        if out.key.is_empty() {
            return None;
        }
        for m in mods.split('+') {
            match m.trim().to_ascii_lowercase().as_str() {
                "cmdorctrl" | "commandorcontrol" | "cmd" | "command" | "super" | "meta" | "win" => {
                    out.command = true;
                }
                "ctrl" | "control" => out.control = true,
                "shift" => out.shift = true,
                "alt" | "option" => out.alt = true,
                _ => {}
            }
        }
        Some(out)
    }

    /// The virtual key code of Windows.
    pub fn virtual_key(&self) -> Option<u16> {
        virtual_key(&self.key)
    }

    /// The key equivalent of a menu item of macOS.
    pub fn key_equivalent(&self) -> Option<String> {
        if let Some(n) = function_key(&self.key) {
            return char::from_u32(0xf703 + u32::from(n)).map(String::from);
        }
        if self.key.chars().count() == 1 {
            return Some(self.key.clone());
        }
        NAMED
            .iter()
            .find(|(name, ..)| *name == self.key)
            .map(|(.., mac)| (*mac).to_owned())
    }

    /// How a menu of Windows shows it.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (on, name) in [
            (self.command || self.control, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if on {
                out.push_str(name);
            }
        }
        let mut chars = self.key.chars();
        match (self.key.as_str(), chars.next()) {
            ("plus", _) => out.push('+'),
            (_, Some(first)) => {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accelerators_become_keys() {
        for (text, shown, vk, mac) in [
            ("CmdOrCtrl+Shift+S", "Ctrl+Shift+S", 0x53, "s"),
            ("Ctrl+Alt+w", "Ctrl+Alt+W", 0x57, "w"),
            ("Ctrl++", "Ctrl++", 0xbb, "+"),
            ("Ctrl+Plus", "Ctrl++", 0xbb, "+"),
            ("Ctrl+,", "Ctrl+,", 0xbc, ","),
            ("F5", "F5", 0x74, "\u{f708}"),
            ("Alt+Left", "Alt+Left", 0x25, "\u{f702}"),
            ("Cmd+0", "Ctrl+0", 0x30, "0"),
        ] {
            let a = Accelerator::parse(text).expect(text);
            assert_eq!(a.text(), shown);
            assert_eq!(a.virtual_key(), Some(vk), "{text}");
            assert_eq!(a.key_equivalent().as_deref(), Some(mac), "{text}");
        }
        assert_eq!(Accelerator::parse(""), None);
        assert_eq!(Accelerator::parse("  "), None);
        let odd = Accelerator::parse("Ctrl+Nonsense").expect("text");
        assert_eq!((odd.virtual_key(), odd.key_equivalent()), (None, None));
        let mac = Accelerator::parse("Cmd+Ctrl+Option+k").expect("keys");
        assert!(mac.command && mac.control && mac.alt && !mac.shift);
    }
}
