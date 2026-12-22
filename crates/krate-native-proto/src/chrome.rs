//! Names and limits of window chrome: title bars, backdrops, materials.

pub const TITLE_BARS: [&str; 3] = ["native", "hidden", "none"];

/// Windows backdrops with their `DWM_SYSTEMBACKDROP_TYPE` values.
pub const BACKDROPS: [(&str, i32); 4] = [("acrylic", 3), ("mica", 2), ("micaAlt", 4), ("none", 1)];

/// macOS materials with their `NSVisualEffectMaterial` values.
pub const VIBRANCIES: [(&str, i64); 14] = [
    ("contentBackground", 18),
    ("fullScreenUI", 15),
    ("headerView", 10),
    ("hudWindow", 13),
    ("menu", 5),
    ("popover", 6),
    ("selection", 4),
    ("sheet", 11),
    ("sidebar", 7),
    ("titlebar", 3),
    ("tooltip", 17),
    ("underPageBackground", 22),
    ("underWindowBackground", 21),
    ("windowBackground", 12),
];

/// macOS window tabbing modes with their `NSWindowTabbingMode` values.
pub const TABBING_MODES: [(&str, i64); 3] = [("auto", 0), ("preferred", 1), ("disallowed", 2)];

pub const DEFAULT_OVERLAY_HEIGHT: i64 = 32;
pub const MAX_OVERLAY_HEIGHT: i64 = 200;

pub(crate) fn names<T>(table: &[(&str, T)]) -> String {
    table.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
}

pub fn value_of<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
    table.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// A color with 8-bit channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// Reads `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_color(s: &str) -> Result<Rgba, String> {
    let hex = s
        .strip_prefix('#')
        .ok_or_else(|| format!("color {s:?} must start with #"))?;
    if !matches!(hex.len(), 3 | 6 | 8) {
        return Err(format!("color {s:?} must be #rgb, #rrggbb or #rrggbbaa"));
    }
    let digits: Option<Vec<u8>> = hex
        .chars()
        .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
        .collect();
    let d = digits.ok_or_else(|| format!("color {s:?} is not hexadecimal"))?;
    let (r, g, b, a) = if d.len() == 3 {
        (d[0] * 17, d[1] * 17, d[2] * 17, 255)
    } else {
        let pair = |i: usize| d[i] * 16 + d[i + 1];
        (
            pair(0),
            pair(2),
            pair(4),
            if d.len() == 8 { pair(6) } else { 255 },
        )
    };
    Ok(Rgba { r, g, b, a })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        let c = |r, g, b, a| Ok(Rgba { r, g, b, a });
        assert_eq!(parse_color("#fa0"), c(255, 170, 0, 255));
        assert_eq!(parse_color("#102030"), c(16, 32, 48, 255));
        assert_eq!(parse_color("#10203040"), c(16, 32, 48, 64));
        for bad in ["red", "#12", "#12345g", "#\u{e9}a", ""] {
            assert!(parse_color(bad).is_err(), "{bad}");
        }
    }
}
