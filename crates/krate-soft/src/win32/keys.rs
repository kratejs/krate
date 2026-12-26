//! The names keys have in the DOM, from what Windows tells about them. No call of
//! the system is in here, so it is tested everywhere.

use krate_doc::{MOD_ALT, MOD_CTRL};
use krate_native_renderer::window::Mods;

/// The keys that write nothing, by their virtual key codes.
const NAMED: &[(u16, &str)] = &[
    (0x08, "Backspace"),
    (0x09, "Tab"),
    (0x0c, "Clear"),
    (0x0d, "Enter"),
    (0x10, "Shift"),
    (0x11, "Control"),
    (0x12, "Alt"),
    (0x13, "Pause"),
    (0x14, "CapsLock"),
    (0x15, "KanaMode"),
    (0x19, "KanjiMode"),
    (0x1b, "Escape"),
    (0x1c, "Convert"),
    (0x1d, "NonConvert"),
    (0x1e, "Accept"),
    (0x1f, "ModeChange"),
    (0x20, " "),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "ArrowLeft"),
    (0x26, "ArrowUp"),
    (0x27, "ArrowRight"),
    (0x28, "ArrowDown"),
    (0x29, "Select"),
    (0x2a, "Print"),
    (0x2b, "Execute"),
    (0x2c, "PrintScreen"),
    (0x2d, "Insert"),
    (0x2e, "Delete"),
    (0x2f, "Help"),
    (0x5b, "Meta"),
    (0x5c, "Meta"),
    (0x5d, "ContextMenu"),
    (0x5f, "Standby"),
    (0x90, "NumLock"),
    (0x91, "ScrollLock"),
    (0xa0, "Shift"),
    (0xa1, "Shift"),
    (0xa2, "Control"),
    (0xa3, "Control"),
    (0xa4, "Alt"),
    (0xa5, "Alt"),
    (0xa6, "BrowserBack"),
    (0xa7, "BrowserForward"),
    (0xa8, "BrowserRefresh"),
    (0xa9, "BrowserStop"),
    (0xaa, "BrowserSearch"),
    (0xab, "BrowserFavorites"),
    (0xac, "BrowserHome"),
    (0xad, "AudioVolumeMute"),
    (0xae, "AudioVolumeDown"),
    (0xaf, "AudioVolumeUp"),
    (0xb0, "MediaTrackNext"),
    (0xb1, "MediaTrackPrevious"),
    (0xb2, "MediaStop"),
    (0xb3, "MediaPlayPause"),
    (0xb4, "LaunchMail"),
];

const FUNCTION: [&str; 24] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15",
    "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
];

/// VK_PACKET carries text in WM_CHAR.
const PACKET: u16 = 0xe7;

/// The input method has the key.
pub const PROCESS_KEY: u16 = 0xe5;

fn named(vk: u16) -> Option<&'static str> {
    if let Some(n) = vk.checked_sub(0x70)
        && let Some(name) = FUNCTION.get(usize::from(n))
    {
        return Some(name);
    }
    let found = NAMED.iter().find(|(code, _)| *code == vk);
    found.map(|(_, name)| *name)
}

/// The first 0x59 places by their scan codes, which start at 1.
const PLACES: [&str; 0x59] = [
    "Escape",
    "Digit1",
    "Digit2",
    "Digit3",
    "Digit4",
    "Digit5",
    "Digit6",
    "Digit7",
    "Digit8",
    "Digit9",
    "Digit0",
    "Minus",
    "Equal",
    "Backspace",
    "Tab",
    "KeyQ",
    "KeyW",
    "KeyE",
    "KeyR",
    "KeyT",
    "KeyY",
    "KeyU",
    "KeyI",
    "KeyO",
    "KeyP",
    "BracketLeft",
    "BracketRight",
    "Enter",
    "ControlLeft",
    "KeyA",
    "KeyS",
    "KeyD",
    "KeyF",
    "KeyG",
    "KeyH",
    "KeyJ",
    "KeyK",
    "KeyL",
    "Semicolon",
    "Quote",
    "Backquote",
    "ShiftLeft",
    "Backslash",
    "KeyZ",
    "KeyX",
    "KeyC",
    "KeyV",
    "KeyB",
    "KeyN",
    "KeyM",
    "Comma",
    "Period",
    "Slash",
    "ShiftRight",
    "NumpadMultiply",
    "AltLeft",
    "Space",
    "CapsLock",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "Pause",
    "ScrollLock",
    "Numpad7",
    "Numpad8",
    "Numpad9",
    "NumpadSubtract",
    "Numpad4",
    "Numpad5",
    "Numpad6",
    "NumpadAdd",
    "Numpad1",
    "Numpad2",
    "Numpad3",
    "Numpad0",
    "NumpadDecimal",
    "PrintScreen",
    "",
    "IntlBackslash",
    "F11",
    "F12",
    "NumpadEqual",
];

const MORE: &[(u16, &str)] = &[
    (0x64, "F13"),
    (0x65, "F14"),
    (0x66, "F15"),
    (0x67, "F16"),
    (0x68, "F17"),
    (0x69, "F18"),
    (0x6a, "F19"),
    (0x6b, "F20"),
    (0x6c, "F21"),
    (0x6d, "F22"),
    (0x6e, "F23"),
    (0x70, "KanaMode"),
    (0x73, "IntlRo"),
    (0x76, "F24"),
    (0x79, "Convert"),
    (0x7b, "NonConvert"),
    (0x7d, "IntlYen"),
    (0x7e, "NumpadComma"),
];

/// Those with the prefix 0xe0.
const EXTENDED: &[(u16, &str)] = &[
    (0x10, "MediaTrackPrevious"),
    (0x19, "MediaTrackNext"),
    (0x1c, "NumpadEnter"),
    (0x1d, "ControlRight"),
    (0x20, "AudioVolumeMute"),
    (0x21, "LaunchApp2"),
    (0x22, "MediaPlayPause"),
    (0x24, "MediaStop"),
    (0x2e, "AudioVolumeDown"),
    (0x30, "AudioVolumeUp"),
    (0x32, "BrowserHome"),
    (0x35, "NumpadDivide"),
    (0x36, "ShiftRight"),
    (0x37, "PrintScreen"),
    (0x38, "AltRight"),
    (0x45, "NumLock"),
    (0x46, "Pause"),
    (0x47, "Home"),
    (0x48, "ArrowUp"),
    (0x49, "PageUp"),
    (0x4b, "ArrowLeft"),
    (0x4d, "ArrowRight"),
    (0x4f, "End"),
    (0x50, "ArrowDown"),
    (0x51, "PageDown"),
    (0x52, "Insert"),
    (0x53, "Delete"),
    (0x5b, "MetaLeft"),
    (0x5c, "MetaRight"),
    (0x5d, "ContextMenu"),
    (0x5e, "Power"),
    (0x5f, "Sleep"),
    (0x63, "WakeUp"),
    (0x65, "BrowserSearch"),
    (0x66, "BrowserFavorites"),
    (0x67, "BrowserRefresh"),
    (0x68, "BrowserStop"),
    (0x69, "BrowserForward"),
    (0x6a, "BrowserBack"),
    (0x6b, "LaunchApp1"),
    (0x6c, "LaunchMail"),
    (0x6d, "MediaSelect"),
];

/// The place of a key (`code` in the DOM) by its scan code.
pub fn place(scan: u16, extended: bool) -> Option<&'static str> {
    let find = |list: &[(u16, &'static str)]| {
        let found = list.iter().find(|(code, _)| *code == scan);
        found.map(|(_, name)| *name)
    };
    if extended {
        return find(EXTENDED);
    }
    let first = PLACES.get(usize::from(scan).checked_sub(1)?).copied();
    first.or_else(|| find(MORE)).filter(|name| !name.is_empty())
}

/// Which of several keys with one name it is (`location` in the DOM).
pub fn location(place: &str) -> u32 {
    let names = ["Shift", "Control", "Alt", "Meta"];
    match names.iter().find_map(|name| place.strip_prefix(name)) {
        Some("Left") => 1,
        Some("Right") => 2,
        _ if place.starts_with("Numpad") => 3,
        _ => 0,
    }
}

/// What `lParam` of a message of a key says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub scan: u16,
    pub extended: bool,
    /// It was down before.
    pub repeat: bool,
}

impl Stroke {
    /// Only physical key messages need layout translation. A Unicode packet can
    /// be half a character. Leave its WM_CHAR for the window's UTF-16 decoder.
    pub fn for_key(vk: u16, l: isize, map: impl FnOnce(u16) -> u16) -> Option<Self> {
        if vk == PACKET {
            return None;
        }
        let mut stroke = Self::new(l);
        // Injected and virtual keys can lack the scan code in lParam.
        if stroke.scan == 0 {
            let scan = map(vk);
            stroke.scan = scan & 0xff;
            stroke.extended |= scan >> 8 == 0xe0;
        }
        Some(stroke)
    }

    pub fn new(l: isize) -> Self {
        Self {
            scan: (l >> 16) as u16 & 0xff,
            extended: l & 1 << 24 != 0,
            repeat: l & 1 << 30 != 0,
        }
    }
}

/// A key that went down, with what the keyboard layout makes of it.
#[derive(Debug, Clone, Default)]
pub struct Press<'a> {
    pub vk: u16,
    pub mods: Mods,
    /// What it writes, with control characters.
    pub written: &'a str,
    /// It waits for the next key, as an accent does.
    pub dead: bool,
    /// What it would write without Ctrl and Alt.
    pub plain: &'a str,
    /// It is the right Alt of a layout on which that is AltGr.
    pub alt_graph: bool,
}

impl Press<'_> {
    /// The `key` of the DOM, and the modifiers that are held for the page.
    pub fn name(&self) -> Option<(String, Mods)> {
        if self.vk == PROCESS_KEY {
            return None;
        }
        if self.alt_graph {
            return Some(("AltGraph".into(), self.mods & !(MOD_CTRL | MOD_ALT)));
        }
        if let Some(name) = named(self.vk) {
            return Some((name.into(), self.mods));
        }
        let text: String = self.written.chars().filter(|c| !c.is_control()).collect();
        if !text.is_empty() {
            // Windows says Ctrl and Alt for AltGr, which only chose the character.
            let both = MOD_CTRL | MOD_ALT;
            let graph = self.mods & both == both;
            let mods = if graph { self.mods & !both } else { self.mods };
            return Some((text, mods));
        }
        if self.dead {
            return Some(("Dead".into(), self.mods));
        }
        let plain: String = self.plain.chars().filter(|c| !c.is_control()).collect();
        (!plain.is_empty()).then_some((plain, self.mods))
    }
}

/// Puts characters together that come as halves, each with a key of its own.
#[derive(Debug, Default)]
pub struct Halves(Option<u16>);

impl Halves {
    pub fn join(&mut self, units: &[u16]) -> String {
        let mut all: Vec<u16> = self.0.take().into_iter().collect();
        all.extend_from_slice(units);
        if let Some(last) = all.last().copied()
            && (0xd800..0xdc00).contains(&last)
        {
            all.pop();
            self.0 = Some(last);
        }
        let text = char::decode_utf16(all).filter_map(std::result::Result::ok);
        text.collect()
    }
}

#[cfg(test)]
mod tests {
    use krate_doc::MOD_SHIFT;

    use super::*;

    fn press<'a>(vk: u16, mods: Mods, written: &'a str, plain: &'a str) -> Press<'a> {
        Press {
            vk,
            mods,
            written,
            plain,
            ..Press::default()
        }
    }

    #[test]
    fn places_of_keys() {
        for (scan, extended, want) in [
            (0x01, false, "Escape"),
            (0x10, false, "KeyQ"),
            (0x1e, false, "KeyA"),
            (0x2c, false, "KeyZ"),
            (0x39, false, "Space"),
            (0x3b, false, "F1"),
            (0x44, false, "F10"),
            (0x45, false, "Pause"),
            (0x45, true, "NumLock"),
            (0x47, false, "Numpad7"),
            (0x47, true, "Home"),
            (0x53, false, "NumpadDecimal"),
            (0x54, false, "PrintScreen"),
            (0x56, false, "IntlBackslash"),
            (0x57, false, "F11"),
            (0x59, false, "NumpadEqual"),
            (0x1c, true, "NumpadEnter"),
            (0x38, true, "AltRight"),
            (0x76, false, "F24"),
            (0x7d, false, "IntlYen"),
        ] {
            assert_eq!(place(scan, extended), Some(want), "{scan:#x} {extended}");
        }
        for (scan, extended) in [(0, false), (0x55, false), (0x5a, false), (0x01, true)] {
            assert_eq!(place(scan, extended), None);
        }
    }

    #[test]
    fn keys_with_one_name() {
        let all = ["ShiftLeft", "AltRight", "Numpad7", "KeyA", ""];
        assert_eq!(all.map(location), [1, 2, 3, 0, 0]);
    }

    #[test]
    fn strokes() {
        let l = 1 | 0x4b << 16 | 1 << 24 | 1 << 30;
        let want = Stroke {
            scan: 0x4b,
            extended: true,
            repeat: true,
        };
        assert_eq!(Stroke::new(l), want);
        // A key that goes up has the uppermost bit too.
        let up = Stroke::new((0xc01e_0001_u32).cast_signed() as isize);
        assert_eq!((up.scan, up.extended), (0x1e, false));
    }

    #[test]
    fn missing_scans_use_the_layout_on_press_and_release() {
        for flags in [1, 0xc000_0001_u32.cast_signed() as isize] {
            let shift = Stroke::for_key(0x10, flags, |_| 0x2a).unwrap();
            assert_eq!(place(shift.scan, shift.extended), Some("ShiftLeft"));
            let right = Stroke::for_key(0x10, flags | (0x36 << 16), |_| unreachable!()).unwrap();
            assert_eq!(place(right.scan, right.extended), Some("ShiftRight"));
            let control = Stroke::for_key(0xa3, flags, |_| 0xe01d).unwrap();
            assert_eq!(place(control.scan, control.extended), Some("ControlRight"));
        }
    }

    #[test]
    fn unicode_packets_leave_the_text_to_wm_char() {
        let mut halves = Halves::default();
        let mut text = String::new();
        // A literal replacement character must survive as well.
        let want = "aZ 09 éü 日本 \u{1f600}\u{10400}\u{fffd}";
        for unit in want.encode_utf16() {
            let down = 1 | (isize::from(unit as u8) << 16);
            let up = down | (0xc000_0000_u32.cast_signed() as isize);
            assert_eq!(Stroke::for_key(0xe7, down, |_| unreachable!()), None);
            text.push_str(&halves.join(&[unit]));
            assert_eq!(Stroke::for_key(0xe7, up, |_| unreachable!()), None);
        }
        assert_eq!(text, want);
    }

    #[test]
    fn names_of_keys() {
        let name = |p: Press<'_>| p.name();
        let some = |key: &str, mods| Some((key.to_owned(), mods));
        assert_eq!(name(press(0x41, 0, "a", "a")), some("a", 0));
        assert_eq!(name(press(0x25, 0, "", "")), some("ArrowLeft", 0));
        assert_eq!(name(press(0x70 + 11, 0, "", "")), some("F12", 0));
        assert_eq!(name(press(0x0d, 0, "\r", "\r")), some("Enter", 0));
        // Ctrl writes a control character.
        let ctrl = press(0x43, MOD_CTRL, "\u{3}", "c");
        assert_eq!(name(ctrl), some("c", MOD_CTRL));
        let shift = MOD_CTRL | MOD_SHIFT;
        assert_eq!(name(press(0x43, shift, "", "C")), some("C", shift));
        // AltGr on a German keyboard, and Alt alone.
        let both = MOD_CTRL | MOD_ALT;
        assert_eq!(name(press(0x51, both, "@", "q")), some("@", 0));
        assert_eq!(name(press(0x51, both, "", "q")), some("q", both));
        assert_eq!(name(press(0x46, MOD_ALT, "f", "f")), some("f", MOD_ALT));
        let graph = Press {
            alt_graph: true,
            ..press(0x12, both, "", "")
        };
        assert_eq!(name(graph), some("AltGraph", 0));
        let dead = Press {
            dead: true,
            ..press(0xdc, 0, "", "^")
        };
        assert_eq!(name(dead), some("Dead", 0));
        // The accent and a letter it does not go on.
        assert_eq!(name(press(0x58, 0, "^x", "x")), some("^x", 0));
        assert_eq!(name(press(PROCESS_KEY, 0, "", "")), None);
        assert_eq!(name(press(0xff, 0, "", "")), None);
        // Text that comes from no key, as that of the emoji panel.
        assert_eq!(name(press(0xe7, 0, "\u{e9}", "")), some("\u{e9}", 0));
    }

    #[test]
    fn halves_of_a_character() {
        let mut halves = Halves::default();
        assert_eq!(halves.join(&[0x61]), "a");
        assert_eq!(halves.join(&[0xd83d]), "");
        assert_eq!(halves.join(&[0xde00]), "\u{1f600}");
        // The second half never came.
        assert_eq!(halves.join(&[0xd83d]), "");
        assert_eq!(halves.join(&[0x62]), "b");
    }
}
