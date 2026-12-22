//! What the Win32 layer decides about looks, without calling Windows.

use krate_native_proto::chrome::Rgba;

const WHITE: Rgba = gray(0xff);
/// The first Windows 11 with `DWMWA_SYSTEMBACKDROP_TYPE`, 22H2.
const BACKDROPS_FROM: u32 = 22621;
/// The first Windows 11, which has `DWMWA_CAPTION_COLOR`.
const CAPTION_COLORS_FROM: u32 = 22000;

const fn gray(n: u8) -> Rgba {
    Rgba {
        r: n,
        g: n,
        b: n,
        a: 255,
    }
}

pub(crate) fn has_backdrops(build: u32) -> bool {
    build >= BACKDROPS_FROM
}

pub(crate) fn has_caption_colors(build: u32) -> bool {
    build >= CAPTION_COLORS_FROM
}

/// The background of a window where no page is, and the lines of its
/// dividers. Close to what the apps of Windows 11 use.
pub(crate) fn window_colors(dark: bool) -> (Rgba, Rgba) {
    if dark {
        (gray(0x20), gray(0x3a))
    } else {
        (gray(0xf3), gray(0xe0))
    }
}

/// What shows before a page paints, while its window grows, and behind a page
/// without a background.
pub(crate) fn page_background(dark: bool, clear: bool) -> Rgba {
    match (clear, dark) {
        (true, _) => Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        },
        (false, true) => window_colors(true).0,
        (false, false) => WHITE,
    }
}

/// A `COLORREF`, which knows no transparency.
pub(crate) fn color_ref(c: Rgba) -> u32 {
    u32::from_le_bytes([c.r, c.g, c.b, 0])
}

/// The name the taskbar, the jump list and notifications know the app by.
pub(crate) fn user_model_id(app_id: &str) -> String {
    let clean = |c: char| {
        if c.is_ascii_alphanumeric() || "._-".contains(c) {
            c
        } else {
            '.'
        }
    };
    let id: String = app_id.chars().map(clean).collect();
    let id = match id.trim_matches('.') {
        "" => "Krate.App".to_owned(),
        // A name in reverse-DNS form is unique already.
        id if id.contains('.') => id.to_owned(),
        id => format!("Krate.{id}"),
    };
    // Windows takes no more; the characters are all ASCII.
    id.chars().take(128).collect()
}

/// Writes text that ends with a NUL into a field of a fixed size. What is too
/// long is cut, but not in the middle of a character.
pub(crate) fn copy_text(field: &mut [u16], text: &str) {
    field.fill(0);
    let mut at = 0;
    for c in text.chars().filter(|c| *c != '\0') {
        // The last place stays the NUL.
        if at + c.len_utf16() >= field.len() {
            return;
        }
        at += c.encode_utf16(&mut field[at..]).len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_fits_its_field() {
        let copy = |text: &str| {
            let mut field = [7; 4];
            copy_text(&mut field, text);
            field
        };
        assert_eq!(copy("ab"), [97, 98, 0, 0]);
        assert_eq!(copy("abcd"), [97, 98, 99, 0]);
        assert_eq!(copy("ab\u{1f600}"), [97, 98, 0, 0], "no half of a pair");
        assert_eq!(copy("a\u{1f600}"), [97, 0xd83d, 0xde00, 0]);
    }

    #[test]
    fn colors() {
        assert_eq!(page_background(true, true).a, 0);
        assert_eq!(page_background(true, false), window_colors(true).0);
        assert_eq!(page_background(false, false), WHITE);
        let c = Rgba {
            r: 1,
            g: 2,
            b: 3,
            a: 4,
        };
        assert_eq!(color_ref(c), 0x0003_0201);
        assert!(has_backdrops(22621) && !has_backdrops(22000));
        assert!(has_caption_colors(22000) && !has_caption_colors(19045));
    }

    #[test]
    fn the_taskbar_knows_the_app_by_its_id() {
        for (id, want) in [
            ("com.acme.app", "com.acme.app"),
            ("com.acme app!", "com.acme.app"),
            ("notes", "Krate.notes"),
            ("\u{e9}", "Krate.App"),
        ] {
            assert_eq!(user_model_id(id), want);
        }
        assert_eq!(user_model_id(&"a.b".repeat(99)).len(), 128);
    }
}
