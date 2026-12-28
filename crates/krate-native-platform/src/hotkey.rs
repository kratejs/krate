//! The codes of keys for shortcuts that work in every program, and the numbers
//! that Windows and macOS know such shortcuts by.

use std::collections::BTreeMap;

use crate::keys;

/// Keys no menu shows.
const WINDOWS: &[(&str, u16)] = &[
    ("del", 0x2e),
    ("printscreen", 0x2c),
    ("pause", 0x13),
    ("capslock", 0x14),
    ("mediaplaypause", 0xb3),
    ("medianext", 0xb0),
    ("mediaprev", 0xb1),
    ("mediaprevious", 0xb1),
    ("mediastop", 0xb2),
    ("volumeup", 0xaf),
    ("volumedown", 0xae),
    ("volumemute", 0xad),
];

/// The virtual key code of Windows.
pub(crate) fn windows_key(name: &str) -> Option<u16> {
    let name = name.to_lowercase();
    let number = |prefix: &str| -> Option<u16> {
        let digits = name.strip_prefix(prefix)?;
        let plain = !digits.starts_with('0') || digits == "0";
        digits.parse().ok().filter(|_| plain)
    };
    if let Some(n @ 0..=9) = number("numpad") {
        return Some(0x60 + n);
    }
    if let Some(n @ 1..=24) = number("f") {
        return Some(0x6f + n);
    }
    let own = WINDOWS.iter().find(|(n, _)| *n == name).map(|(_, vk)| *vk);
    own.or_else(|| keys::virtual_key(&name))
}

/// The places of keys on an American keyboard (`Events.h`): with another
/// layout a letter means the key in its place.
const CARBON: &[(&str, u32)] = &[
    ("a", 0x00),
    ("s", 0x01),
    ("d", 0x02),
    ("f", 0x03),
    ("h", 0x04),
    ("g", 0x05),
    ("z", 0x06),
    ("x", 0x07),
    ("c", 0x08),
    ("v", 0x09),
    ("b", 0x0b),
    ("q", 0x0c),
    ("w", 0x0d),
    ("e", 0x0e),
    ("r", 0x0f),
    ("y", 0x10),
    ("t", 0x11),
    ("1", 0x12),
    ("2", 0x13),
    ("3", 0x14),
    ("4", 0x15),
    ("6", 0x16),
    ("5", 0x17),
    ("=", 0x18),
    ("9", 0x19),
    ("7", 0x1a),
    ("-", 0x1b),
    ("8", 0x1c),
    ("0", 0x1d),
    ("]", 0x1e),
    ("o", 0x1f),
    ("u", 0x20),
    ("[", 0x21),
    ("i", 0x22),
    ("p", 0x23),
    ("l", 0x25),
    ("j", 0x26),
    ("'", 0x27),
    ("k", 0x28),
    (";", 0x29),
    ("\\", 0x2a),
    (",", 0x2b),
    ("/", 0x2c),
    ("n", 0x2d),
    ("m", 0x2e),
    (".", 0x2f),
    ("`", 0x32),
    ("return", 0x24),
    ("tab", 0x30),
    ("space", 0x31),
    ("backspace", 0x33),
    ("escape", 0x35),
    ("delete", 0x75),
    ("home", 0x73),
    ("end", 0x77),
    ("pageup", 0x74),
    ("pagedown", 0x79),
    ("insert", 0x72),
    ("left", 0x7b),
    ("right", 0x7c),
    ("down", 0x7d),
    ("up", 0x7e),
    ("f1", 0x7a),
    ("f2", 0x78),
    ("f3", 0x63),
    ("f4", 0x76),
    ("f5", 0x60),
    ("f6", 0x61),
    ("f7", 0x62),
    ("f8", 0x64),
    ("f9", 0x65),
    ("f10", 0x6d),
    ("f11", 0x67),
    ("f12", 0x6f),
    ("f13", 0x69),
    ("f14", 0x6b),
    ("f15", 0x71),
    ("f16", 0x6a),
    ("f17", 0x40),
    ("f18", 0x4f),
    ("f19", 0x50),
    ("f20", 0x5a),
    ("num0", 0x52),
    ("num1", 0x53),
    ("num2", 0x54),
    ("num3", 0x55),
    ("num4", 0x56),
    ("num5", 0x57),
    ("num6", 0x58),
    ("num7", 0x59),
    ("num8", 0x5b),
    ("num9", 0x5c),
];

const CARBON_NAMES: &[(&str, &str)] = &[
    ("esc", "escape"),
    ("enter", "return"),
    ("pgup", "pageup"),
    ("pgdn", "pagedown"),
    ("del", "delete"),
    ("ins", "insert"),
    ("arrowleft", "left"),
    ("arrowright", "right"),
    ("arrowup", "up"),
    ("arrowdown", "down"),
    ("minus", "-"),
    ("equal", "="),
    ("comma", ","),
    ("period", "."),
    ("slash", "/"),
    ("backslash", "\\"),
    ("semicolon", ";"),
    ("quote", "'"),
    ("grave", "`"),
    ("backtick", "`"),
    ("leftbracket", "["),
    ("rightbracket", "]"),
    ("plus", "="),
    ("+", "="),
];

/// The virtual key code of macOS, and whether the key needs Shift as well: the
/// plus shares a key with the equals sign.
pub(crate) fn carbon_key(name: &str) -> Option<(u32, bool)> {
    let name = name.to_lowercase();
    let shift = name == "plus" || name == "+";
    let real = CARBON_NAMES.iter().find(|(n, _)| *n == name);
    let name = real.map_or(&*name, |(_, real)| *real);
    let code = CARBON.iter().find(|(n, _)| *n == name)?.1;
    Some((code, shift))
}

/// The shortcuts that are registered, by the number the system tells. A
/// number is never used again, so a late press of an old one finds nothing.
#[derive(Debug)]
pub(crate) struct HotKeys<T> {
    last: u32,
    all: BTreeMap<u32, (String, T)>,
}

impl<T> Default for HotKeys<T> {
    fn default() -> Self {
        Self {
            last: 0,
            all: BTreeMap::new(),
        }
    }
}

impl<T> HotKeys<T> {
    pub fn next(&mut self) -> u32 {
        self.last += 1;
        self.last
    }

    pub fn add(&mut self, number: u32, name: &str, of: T) {
        self.all.insert(number, (name.to_owned(), of));
    }

    pub fn any(&self, wanted: impl Fn(&T) -> bool) -> bool {
        self.all.values().any(|(_, of)| wanted(of))
    }

    pub fn name(&self, number: u32) -> Option<String> {
        self.all.get(&number).map(|(name, _)| name.clone())
    }

    pub fn remove(&mut self, name: &str) -> Option<(u32, T)> {
        let number = self.all.iter().find(|(_, (n, _))| n == name)?.0;
        let number = *number;
        self.all.remove(&number).map(|(_, of)| (number, of))
    }

    pub fn clear(&mut self) -> Vec<(u32, T)> {
        let all = std::mem::take(&mut self.all);
        all.into_iter().map(|(n, (_, of))| (n, of)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_of_windows() {
        for (name, code) in [
            ("K", 0x4b),
            ("7", 0x37),
            ("F5", 0x74),
            ("f24", 0x87),
            ("Space", 0x20),
            ("Numpad3", 0x63),
            ("plus", 0xbb),
            ("Escape", 0x1b),
            ("MediaPlayPause", 0xb3),
        ] {
            assert_eq!(windows_key(name), Some(code), "{name}");
        }
        for bad in [
            "", "f0", "f25", "f05", "numpad10", "numpad", "nonsense", "\u{e9}",
        ] {
            assert_eq!(windows_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn codes_of_macos() {
        assert_eq!(carbon_key("K"), Some((0x28, false)));
        assert_eq!(carbon_key("Plus"), Some((0x18, true)));
        assert_eq!(carbon_key("Enter"), Some((0x24, false)));
        assert_eq!(carbon_key("ArrowUp"), Some((0x7e, false)));
        assert_eq!(carbon_key("Num8"), Some((0x5b, false)));
        assert_eq!(carbon_key("nonsense"), None);
        for (_, real) in CARBON_NAMES {
            assert!(CARBON.iter().any(|(n, _)| n == real), "{real}");
        }
    }

    #[test]
    fn numbers_are_not_used_again() {
        let mut keys = HotKeys::default();
        let a = keys.next();
        keys.add(a, "a", 'x');
        let b = keys.next();
        keys.add(b, "b", 'y');
        assert_eq!(keys.name(b).as_deref(), Some("b"));
        assert_eq!(keys.remove("a"), Some((a, 'x')));
        assert_eq!((keys.remove("a"), keys.name(a)), (None, None));
        assert!(keys.next() > b);
        assert_eq!(keys.clear(), [(b, 'y')]);
        assert_eq!(keys.clear(), []);
    }
}
