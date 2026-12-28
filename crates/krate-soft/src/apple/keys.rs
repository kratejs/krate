//! Keys as the DOM names them, from the virtual key codes of macOS.

use krate_doc::{KeyPress, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};

// Bits of `NSEventModifierFlags`.
pub const CAPS_LOCK: u64 = 1 << 16;
pub const SHIFT: u64 = 1 << 17;
pub const CONTROL: u64 = 1 << 18;
pub const OPTION: u64 = 1 << 19;
pub const COMMAND: u64 = 1 << 20;

pub fn mods(flags: u64) -> u32 {
    [
        (SHIFT, MOD_SHIFT),
        (CONTROL, MOD_CTRL),
        (OPTION, MOD_ALT),
        (COMMAND, MOD_META),
    ]
    .iter()
    .filter(|(flag, _)| flags & flag != 0)
    .map(|(_, bit)| bit)
    .sum()
}

/// The DOM `code` of a virtual key code, and the DOM `key` when the layout has no
/// say in it. The numbers are those of `HIToolbox/Events.h`.
fn known(code: u16) -> Option<(&'static str, Option<&'static str>)> {
    let printed = match code {
        0x00 => "KeyA",
        0x01 => "KeyS",
        0x02 => "KeyD",
        0x03 => "KeyF",
        0x04 => "KeyH",
        0x05 => "KeyG",
        0x06 => "KeyZ",
        0x07 => "KeyX",
        0x08 => "KeyC",
        0x09 => "KeyV",
        0x0a => "IntlBackslash",
        0x0b => "KeyB",
        0x0c => "KeyQ",
        0x0d => "KeyW",
        0x0e => "KeyE",
        0x0f => "KeyR",
        0x10 => "KeyY",
        0x11 => "KeyT",
        0x12 => "Digit1",
        0x13 => "Digit2",
        0x14 => "Digit3",
        0x15 => "Digit4",
        0x16 => "Digit6",
        0x17 => "Digit5",
        0x18 => "Equal",
        0x19 => "Digit9",
        0x1a => "Digit7",
        0x1b => "Minus",
        0x1c => "Digit8",
        0x1d => "Digit0",
        0x1e => "BracketRight",
        0x1f => "KeyO",
        0x20 => "KeyU",
        0x21 => "BracketLeft",
        0x22 => "KeyI",
        0x23 => "KeyP",
        0x25 => "KeyL",
        0x26 => "KeyJ",
        0x27 => "Quote",
        0x28 => "KeyK",
        0x29 => "Semicolon",
        0x2a => "Backslash",
        0x2b => "Comma",
        0x2c => "Slash",
        0x2d => "KeyN",
        0x2e => "KeyM",
        0x2f => "Period",
        0x31 => "Space",
        0x32 => "Backquote",
        0x41 => "NumpadDecimal",
        0x43 => "NumpadMultiply",
        0x45 => "NumpadAdd",
        0x4b => "NumpadDivide",
        0x4e => "NumpadSubtract",
        0x51 => "NumpadEqual",
        0x52 => "Numpad0",
        0x53 => "Numpad1",
        0x54 => "Numpad2",
        0x55 => "Numpad3",
        0x56 => "Numpad4",
        0x57 => "Numpad5",
        0x58 => "Numpad6",
        0x59 => "Numpad7",
        0x5b => "Numpad8",
        0x5c => "Numpad9",
        0x5d => "IntlYen",
        0x5e => "IntlRo",
        0x5f => "NumpadComma",
        _ => "",
    };
    if !printed.is_empty() {
        return Some((printed, None));
    }
    let (code, key) = match code {
        0x24 => ("Enter", "Enter"),
        0x4c => ("NumpadEnter", "Enter"),
        0x30 => ("Tab", "Tab"),
        0x33 => ("Backspace", "Backspace"),
        0x35 => ("Escape", "Escape"),
        0x36 => ("MetaRight", "Meta"),
        0x37 => ("MetaLeft", "Meta"),
        0x38 => ("ShiftLeft", "Shift"),
        0x3c => ("ShiftRight", "Shift"),
        0x39 => ("CapsLock", "CapsLock"),
        0x3a => ("AltLeft", "Alt"),
        0x3d => ("AltRight", "Alt"),
        0x3b => ("ControlLeft", "Control"),
        0x3e => ("ControlRight", "Control"),
        0x3f => ("Fn", "Fn"),
        0x47 => ("NumLock", "Clear"),
        0x48 => ("AudioVolumeUp", "AudioVolumeUp"),
        0x49 => ("AudioVolumeDown", "AudioVolumeDown"),
        0x4a => ("AudioVolumeMute", "AudioVolumeMute"),
        0x66 => ("Lang2", "Eisu"),
        0x68 => ("Lang1", "KanaMode"),
        0x6e => ("ContextMenu", "ContextMenu"),
        0x72 => ("Insert", "Insert"),
        0x73 => ("Home", "Home"),
        0x74 => ("PageUp", "PageUp"),
        0x75 => ("Delete", "Delete"),
        0x77 => ("End", "End"),
        0x79 => ("PageDown", "PageDown"),
        0x7b => ("ArrowLeft", "ArrowLeft"),
        0x7c => ("ArrowRight", "ArrowRight"),
        0x7d => ("ArrowDown", "ArrowDown"),
        0x7e => ("ArrowUp", "ArrowUp"),
        0x7a => ("F1", "F1"),
        0x78 => ("F2", "F2"),
        0x63 => ("F3", "F3"),
        0x76 => ("F4", "F4"),
        0x60 => ("F5", "F5"),
        0x61 => ("F6", "F6"),
        0x62 => ("F7", "F7"),
        0x64 => ("F8", "F8"),
        0x65 => ("F9", "F9"),
        0x6d => ("F10", "F10"),
        0x67 => ("F11", "F11"),
        0x6f => ("F12", "F12"),
        0x69 => ("F13", "F13"),
        0x6b => ("F14", "F14"),
        0x71 => ("F15", "F15"),
        0x6a => ("F16", "F16"),
        0x40 => ("F17", "F17"),
        0x4f => ("F18", "F18"),
        0x50 => ("F19", "F19"),
        0x5a => ("F20", "F20"),
        _ => return None,
    };
    Some((code, Some(key)))
}

fn location(code: &str) -> u32 {
    if code.starts_with("Numpad") || code == "NumLock" {
        3
    } else if ["Shift", "Control", "Alt", "Meta"]
        .iter()
        .any(|m| code.starts_with(m))
    {
        if code.ends_with("Right") { 2 } else { 1 }
    } else {
        0
    }
}

/// A key that went down or up. `chars` is what it types, and `plain` the same
/// without the modifiers but for Shift.
pub fn press(code: u16, chars: &str, plain: &str, flags: u64, repeat: bool) -> KeyPress {
    let (name, key) = known(code).unwrap_or(("", None));
    let key = key.unwrap_or_else(|| {
        // Control makes control characters, and Command is for shortcuts.
        let shortcut = flags & (CONTROL | COMMAND) != 0;
        let text = if shortcut { plain } else { chars };
        match text.chars().next() {
            // It waits for the next key.
            None => "Dead",
            // Those of keys that print nothing.
            Some('\u{f700}'..='\u{f8ff}') => "Unidentified",
            Some(c) if c.is_control() => "Unidentified",
            Some(_) => text,
        }
    });
    KeyPress {
        key: key.to_owned(),
        code: name,
        location: location(name),
        mods: mods(flags),
        repeat,
        commands: None,
    }
}

/// A modifier key that changed, and whether it is down now. The left and the right
/// one have a bit each, which programs that send keys may leave out.
pub fn modifier(code: u16, flags: u64) -> Option<(KeyPress, bool)> {
    let (own, both) = match code {
        0x37 => (0x8, COMMAND),
        0x36 => (0x10, COMMAND),
        0x38 => (0x2, SHIFT),
        0x3c => (0x4, SHIFT),
        0x3a => (0x20, OPTION),
        0x3d => (0x40, OPTION),
        0x3b => (0x1, CONTROL),
        0x3e => (0x2000, CONTROL),
        0x39 => (CAPS_LOCK, CAPS_LOCK),
        _ => return None,
    };
    let sides = 0x207f;
    let down = if flags & sides != 0 && own != CAPS_LOCK {
        flags & own != 0
    } else {
        flags & both != 0
    };
    Some((press(code, "", "", flags, false), down))
}

/// The commands of the key bindings every Mac has, for a key that AppKit is not
/// asked about: in a field for a password, which input methods must not see, and in
/// a page without a field, where some of them scroll. `None` for a key that only
/// types.
pub fn bindings(press: &KeyPress) -> Option<Vec<String>> {
    let select = press.mods & MOD_SHIFT != 0;
    let mods = press.mods & !MOD_SHIFT;
    let moves = |plain, word, line| match mods {
        0 => Some(plain),
        MOD_ALT => Some(word),
        MOD_META => Some(line),
        _ => None,
    };
    let motion = match &*press.key {
        "ArrowLeft" => moves("moveLeft", "moveWordLeft", "moveToLeftEndOfLine"),
        "ArrowRight" => moves("moveRight", "moveWordRight", "moveToRightEndOfLine"),
        "ArrowUp" => moves(
            "moveUp",
            "moveToBeginningOfParagraph",
            "moveToBeginningOfDocument",
        ),
        "ArrowDown" => moves("moveDown", "moveToEndOfParagraph", "moveToEndOfDocument"),
        "a" if mods == MOD_CTRL => Some("moveToBeginningOfParagraph"),
        "e" if mods == MOD_CTRL => Some("moveToEndOfParagraph"),
        "f" if mods == MOD_CTRL => Some("moveForward"),
        "b" if mods == MOD_CTRL => Some("moveBackward"),
        "n" if mods == MOD_CTRL => Some("moveDown"),
        "p" if mods == MOD_CTRL => Some("moveUp"),
        _ => None,
    };
    if let Some(name) = motion {
        let end = if select { "AndModifySelection:" } else { ":" };
        return Some(vec![format!("{name}{end}")]);
    }
    let command = match (&*press.key, mods) {
        ("Backspace", 0) => "deleteBackward:",
        ("Backspace", MOD_ALT) => "deleteWordBackward:",
        ("Backspace", MOD_META) => "deleteToBeginningOfLine:",
        ("Delete", 0) => "deleteForward:",
        ("Delete", MOD_ALT) => "deleteWordForward:",
        ("Enter", 0) => "insertNewline:",
        ("h", MOD_CTRL) => "deleteBackward:",
        ("d", MOD_CTRL) => "deleteForward:",
        ("k", MOD_CTRL) => "deleteToEndOfParagraph:",
        ("y", MOD_CTRL) => "yank:",
        ("Home", 0) if !select => "scrollToBeginningOfDocument:",
        ("End", 0) if !select => "scrollToEndOfDocument:",
        _ => return None,
    };
    Some(vec![command.to_owned()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_names_of_the_dom() {
        for (code, chars, plain, flags, key, name) in [
            (0x00, "a", "a", 0, "a", "KeyA"),
            (0x00, "A", "A", SHIFT, "A", "KeyA"),
            // Option types another letter, on the same key.
            (0x00, "\u{e5}", "a", OPTION, "\u{e5}", "KeyA"),
            (0x00, "\u{1}", "a", CONTROL, "a", "KeyA"),
            (0x28, "k", "k", COMMAND, "k", "KeyK"),
            // The layout of France.
            (0x0c, "a", "a", 0, "a", "KeyQ"),
            (0x31, " ", " ", 0, " ", "Space"),
            (0x24, "\r", "\r", 0, "Enter", "Enter"),
            (0x4c, "\u{3}", "\u{3}", 0, "Enter", "NumpadEnter"),
            (0x33, "\u{7f}", "\u{7f}", 0, "Backspace", "Backspace"),
            (0x75, "\u{f728}", "\u{f728}", 0, "Delete", "Delete"),
            (
                0x7b,
                "\u{f702}",
                "\u{f702}",
                COMMAND,
                "ArrowLeft",
                "ArrowLeft",
            ),
            (0x60, "\u{f708}", "\u{f708}", 0, "F5", "F5"),
            (0x59, "7", "7", 0, "7", "Numpad7"),
            // An accent waits for its letter.
            (0x0e, "", "e", OPTION, "Dead", "KeyE"),
            (0x7f, "\u{f747}", "\u{f747}", 0, "Unidentified", ""),
        ] {
            let got = press(code, chars, plain, flags, false);
            assert_eq!((&*got.key, got.code), (key, name), "{code:#x}");
        }
        assert_eq!(press(0x53, "1", "1", 0, false).location, 3);
        let all = press(0, "a", "a", SHIFT | CONTROL | OPTION | COMMAND, true);
        assert_eq!(all.mods, MOD_SHIFT | MOD_CTRL | MOD_ALT | MOD_META);
        assert!(all.repeat);
    }

    #[test]
    fn no_code_is_there_twice() {
        let mut seen = Vec::new();
        for (name, _) in (0..0x80).filter_map(known) {
            assert!(!seen.contains(&name), "{name}");
            seen.push(name);
        }
    }

    #[test]
    fn modifiers_go_down_and_up() {
        let change =
            |code, flags| modifier(code, flags).map(|(k, down)| (k.key, k.code, k.location, down));
        let is = |key: &str, code, side, down| Some((key.to_owned(), code, side, down));
        assert_eq!(change(0x37, COMMAND | 0x8), is("Meta", "MetaLeft", 1, true));
        // The right one stays down.
        assert_eq!(
            change(0x37, COMMAND | 0x10),
            is("Meta", "MetaLeft", 1, false)
        );
        assert_eq!(change(0x3c, SHIFT), is("Shift", "ShiftRight", 2, true));
        assert_eq!(change(0x3c, 0), is("Shift", "ShiftRight", 2, false));
        assert_eq!(change(0x39, CAPS_LOCK), is("CapsLock", "CapsLock", 0, true));
        assert_eq!(change(0x00, 0), None);
    }

    #[test]
    fn keys_do_what_they_do_on_every_mac() {
        let of = |code, plain: &str, flags| {
            bindings(&press(code, plain, plain, flags, false)).map(|c| c.join(" "))
        };
        for (code, plain, flags, want) in [
            (0x7b, "", 0, "moveLeft:"),
            (0x7b, "", OPTION, "moveWordLeft:"),
            (
                0x7c,
                "",
                COMMAND | SHIFT,
                "moveToRightEndOfLineAndModifySelection:",
            ),
            (0x7e, "", COMMAND, "moveToBeginningOfDocument:"),
            (0x33, "", 0, "deleteBackward:"),
            (0x33, "", OPTION, "deleteWordBackward:"),
            (0x33, "", COMMAND, "deleteToBeginningOfLine:"),
            (0x00, "a", CONTROL, "moveToBeginningOfParagraph:"),
            (0x28, "k", CONTROL, "deleteToEndOfParagraph:"),
            (0x24, "", 0, "insertNewline:"),
        ] {
            assert_eq!(of(code, plain, flags).as_deref(), Some(want));
        }
        for (code, plain, flags) in [(0x00, "a", 0), (0x00, "A", SHIFT), (0x30, "", 0)] {
            assert_eq!(of(code, plain, flags), None);
        }
        assert_eq!(of(0x7b, "", CONTROL), None, "that is for the desktop");
    }
}
