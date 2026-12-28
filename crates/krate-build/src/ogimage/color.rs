//! CSS colours of the image renderer.

/// A non-premultiplied colour with components in 0..1.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const BLACK: Rgba = Rgba::new(0.0, 0.0, 0.0, 1.0);

    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// CSS gradients interpolate premultiplied colours. Convert the result
    /// back to straight alpha for Canvas::over, so fades keep their hue.
    pub fn mix(self, o: Rgba, t: f64) -> Rgba {
        let a = self.a + (o.a - self.a) * t;
        if a <= 0.0 {
            return Rgba::default();
        }
        let t = o.a * t / a;
        Rgba::new(
            self.r + (o.r - self.r) * t,
            self.g + (o.g - self.g) * t,
            self.b + (o.b - self.b) * t,
            a,
        )
    }
}

const fn byte(v: u32) -> f64 {
    v as f64 / 255.0
}

/// The named colours the renderer knows (a short list, as in Go).
const NAMED: &[(&str, Rgba)] = &[
    ("transparent", Rgba::new(0.0, 0.0, 0.0, 0.0)),
    ("black", Rgba::BLACK),
    ("white", Rgba::new(1.0, 1.0, 1.0, 1.0)),
    ("red", Rgba::new(1.0, 0.0, 0.0, 1.0)),
    ("green", Rgba::new(0.0, byte(128), 0.0, 1.0)),
    ("blue", Rgba::new(0.0, 0.0, 1.0, 1.0)),
    ("yellow", Rgba::new(1.0, 1.0, 0.0, 1.0)),
    ("orange", Rgba::new(1.0, byte(165), 0.0, 1.0)),
    ("purple", Rgba::new(byte(128), 0.0, byte(128), 1.0)),
    ("pink", Rgba::new(1.0, byte(192), byte(203), 1.0)),
    ("gray", Rgba::new(byte(128), byte(128), byte(128), 1.0)),
    ("grey", Rgba::new(byte(128), byte(128), byte(128), 1.0)),
    ("cyan", Rgba::new(0.0, 1.0, 1.0, 1.0)),
    ("magenta", Rgba::new(1.0, 0.0, 1.0, 1.0)),
    ("lime", Rgba::new(0.0, 1.0, 0.0, 1.0)),
    ("navy", Rgba::new(0.0, 0.0, byte(128), 1.0)),
    ("teal", Rgba::new(0.0, byte(128), byte(128), 1.0)),
    ("silver", Rgba::new(byte(192), byte(192), byte(192), 1.0)),
    ("maroon", Rgba::new(byte(128), 0.0, 0.0, 1.0)),
    ("olive", Rgba::new(byte(128), byte(128), 0.0, 1.0)),
    ("gold", Rgba::new(1.0, byte(215), 0.0, 1.0)),
    ("indigo", Rgba::new(byte(75), 0.0, byte(130), 1.0)),
    ("violet", Rgba::new(byte(238), byte(130), byte(238), 1.0)),
    ("coral", Rgba::new(1.0, byte(127), byte(80), 1.0)),
    ("salmon", Rgba::new(byte(250), byte(128), byte(114), 1.0)),
    ("tomato", Rgba::new(1.0, byte(99), byte(71), 1.0)),
    ("crimson", Rgba::new(byte(220), byte(20), byte(60), 1.0)),
    ("turquoise", Rgba::new(byte(64), byte(224), byte(208), 1.0)),
    ("tan", Rgba::new(byte(210), byte(180), byte(140), 1.0)),
    ("beige", Rgba::new(byte(245), byte(245), byte(220), 1.0)),
    ("ivory", Rgba::new(1.0, 1.0, byte(240), 1.0)),
    ("lavender", Rgba::new(byte(230), byte(230), byte(250), 1.0)),
    ("brown", Rgba::new(byte(165), byte(42), byte(42), 1.0)),
    ("skyblue", Rgba::new(byte(135), byte(206), byte(235), 1.0)),
];

/// Reads #rgb, #rgba, #rrggbb, #rrggbbaa, rgb(), rgba(), hsl(), hsla() and
/// the named colours.
pub(crate) fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim().to_ascii_lowercase();
    if let Some((_, c)) = NAMED.iter().find(|(n, _)| *n == s) {
        return Some(*c);
    }
    if let Some(hex) = s.strip_prefix('#') {
        let hex: String = match hex.len() {
            3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
            6 | 8 => hex.to_owned(),
            _ => return None,
        };
        let v = u64::from_str_radix(&hex, 16).ok()?;
        let ch = |shift: u32| byte(((v >> shift) & 255) as u32);
        return Some(if hex.len() == 6 {
            Rgba::new(ch(16), ch(8), ch(0), 1.0)
        } else {
            Rgba::new(ch(24), ch(16), ch(8), ch(0))
        });
    }
    let open = s.find('(').filter(|&i| i > 0)?;
    let inner = s.strip_suffix(')')?.get(open + 1..)?;
    let func = &s[..open];
    let rgb = matches!(func, "rgb" | "rgba");
    let mut nums = Vec::with_capacity(4);
    for part in split_args(inner) {
        let pct = part.ends_with('%');
        let n: f64 = part
            .trim_end_matches('%')
            .trim_end_matches("deg")
            .parse()
            .ok()?;
        nums.push(match (pct, rgb) {
            (true, true) => n / 100.0 * 255.0,
            (true, false) => n / 100.0,
            _ => n,
        });
    }
    if nums.len() < 3 {
        return None;
    }
    let a = nums.get(3).copied().unwrap_or(1.0);
    match func {
        "rgb" | "rgba" => Some(Rgba::new(
            nums[0] / 255.0,
            nums[1] / 255.0,
            nums[2] / 255.0,
            a,
        )),
        "hsl" | "hsla" => {
            let (r, g, b) = hsl_to_rgb(nums[0], nums[1], nums[2]);
            Some(Rgba::new(r, g, b, a))
        }
        _ => None,
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = h.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

/// Splits on commas outside parentheses, trimming each part.
pub(crate) fn split_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

/// Splits on spaces outside parentheses ("1px solid rgb(0, 0, 0)").
pub(crate) fn split_spaces(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if c == b' ' && depth == 0 {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
            continue;
        }
        start.get_or_insert(i);
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_css_colours() {
        assert_eq!(parse_color("#fff"), Some(Rgba::new(1.0, 1.0, 1.0, 1.0)));
        assert_eq!(parse_color("#ff000080").map(|c| c.a), Some(byte(128)));
        assert_eq!(
            parse_color("rgba(255, 0, 0, 0.5)"),
            Some(Rgba::new(1.0, 0.0, 0.0, 0.5))
        );
        let c = parse_color("hsl(120, 100%, 50%)").unwrap();
        assert!((c.g - 1.0).abs() < 1e-9 && c.r.abs() < 1e-9);
        assert_eq!(
            parse_color("Navy"),
            Some(Rgba::new(0.0, 0.0, byte(128), 1.0))
        );
        assert_eq!(parse_color("nope"), None);
        assert_eq!(parse_color("#12345"), None);
    }

    #[test]
    fn splits_outside_parentheses() {
        assert_eq!(
            split_spaces("1px  solid rgb(0, 0, 0)"),
            ["1px", "solid", "rgb(0, 0, 0)"]
        );
        assert_eq!(split_args("a(1, 2), b"), ["a(1, 2)", "b"]);
    }
}
