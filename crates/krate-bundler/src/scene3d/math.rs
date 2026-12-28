//! Transforms (the formulas of packages/3d/src/runtime/transforms.ts),
//! colors (color.ts) and light calibration (calibration.ts), so a value
//! computed here matches the one the runtime computes in the browser.

use super::colors::NAMED_COLORS;

/// A column-major 4x4 matrix, the layout Filament and three.js use.
pub(super) type Mat4 = [f64; 16];

pub(super) const IDENTITY: Mat4 = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// a * b.
pub(super) fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = a[r] * b[c * 4]
                + a[4 + r] * b[c * 4 + 1]
                + a[8 + r] * b[c * 4 + 2]
                + a[12 + r] * b[c * 4 + 3];
        }
    }
    out
}

/// Euler XYZ angles (radians, three.js order) as a unit quaternion
/// [x, y, z, w].
pub(super) fn euler_quat([x, y, z]: [f64; 3]) -> [f64; 4] {
    let (s1, c1) = (x / 2.0).sin_cos();
    let (s2, c2) = (y / 2.0).sin_cos();
    let (s3, c3) = (z / 2.0).sin_cos();
    [
        s1 * c2 * c3 + c1 * s2 * s3,
        c1 * s2 * c3 - s1 * c2 * s3,
        c1 * c2 * s3 + s1 * s2 * c3,
        c1 * c2 * c3 - s1 * s2 * s3,
    ]
}

/// T * R * S.
pub(super) fn compose_trs(pos: [f64; 3], q: [f64; 4], s: [f64; 3]) -> Mat4 {
    let [x, y, z, w] = q;
    let (x2, y2, z2) = (x + x, y + y, z + z);
    let (xx, xy, xz) = (x * x2, x * y2, x * z2);
    let (yy, yz, zz) = (y * y2, y * z2, z * z2);
    let (wx, wy, wz) = (w * x2, w * y2, w * z2);
    [
        (1.0 - (yy + zz)) * s[0],
        (xy + wz) * s[0],
        (xz - wy) * s[0],
        0.0,
        (xy - wz) * s[1],
        (1.0 - (xx + zz)) * s[1],
        (yz + wx) * s[1],
        0.0,
        (xz + wy) * s[2],
        (yz - wx) * s[2],
        (1.0 - (xx + yy)) * s[2],
        0.0,
        pos[0],
        pos[1],
        pos[2],
        1.0,
    ]
}

/// The local matrix of a position, Euler rotation and scale.
pub(super) fn trs(pos: [f64; 3], rot: [f64; 3], scale: [f64; 3]) -> Mat4 {
    compose_trs(pos, euler_quat(rot), scale)
}

pub(super) fn transform_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

/// The unit vector from `from` to `to` (zero when they coincide).
pub(super) fn direction(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    let v = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l == 0.0 {
        v
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

/// Filament illuminance (lux) per three.js directional intensity unit.
pub(super) const DIRECTIONAL_LUX_PER_UNIT: f64 = 110000.0;
/// IBL intensity per three.js ambient intensity unit.
pub(super) const AMBIENT_IBL_PER_UNIT: f64 = 30000.0;
/// Luminous power (lumens) per three.js point or spot intensity unit.
pub(super) const POINT_LUMENS_PER_UNIT: f64 = 4.0 * std::f64::consts::PI * 1000.0;
/// The default camera exposure: f/16, 1/125 s, ISO 100.
pub(super) const DEFAULT_APERTURE: f64 = 16.0;
pub(super) const DEFAULT_SHUTTER: f64 = 1.0 / 125.0;
pub(super) const DEFAULT_ISO: f64 = 100.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LightKind {
    Directional,
    Point,
    Spot,
    Ambient,
}

impl LightKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            LightKind::Directional => "directional",
            LightKind::Point => "point",
            LightKind::Spot => "spot",
            LightKind::Ambient => "ambient",
        }
    }

    /// A three.js-scale intensity in Filament units.
    pub(super) fn intensity(self, v: f64) -> f64 {
        match self {
            LightKind::Directional => v * DIRECTIONAL_LUX_PER_UNIT,
            LightKind::Ambient => v * AMBIENT_IBL_PER_UNIT,
            LightKind::Point | LightKind::Spot => v * POINT_LUMENS_PER_UNIT,
        }
    }
}

fn unpack(n: u32) -> [u32; 3] {
    [(n >> 16) & 255, (n >> 8) & 255, n & 255]
}

/// A CSS color (#rgb, #rrggbb, rgb(), rgba(), a name) as sRGB channels.
/// Anything else is white, as in the runtime.
pub(super) fn parse_color(s: &str) -> [u32; 3] {
    let s = s.trim().to_ascii_lowercase();
    if let Ok(i) = NAMED_COLORS.binary_search_by(|(n, _)| (*n).cmp(s.as_str())) {
        return unpack(NAMED_COLORS[i].1);
    }
    if let Some(hex) = s.strip_prefix('#')
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        match hex.len() {
            3 => {
                let mut out = [0; 3];
                for (o, c) in out.iter_mut().zip(hex.chars()) {
                    *o = c.to_digit(16).unwrap_or(0) * 17;
                }
                return out;
            }
            6 => return unpack(u32::from_str_radix(hex, 16).unwrap_or(0xffffff)),
            _ => {}
        }
    }
    if let Some(rest) = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb(")) {
        let mut out = [0u32; 3];
        let mut n = 0;
        for p in rest
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == ',')
        {
            if p.is_empty() {
                continue;
            }
            // Each channel is a run of digits; the last may be followed by
            // more text (alpha, a closing parenthesis).
            let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() || (n < 2 && digits.len() != p.len()) {
                break;
            }
            out[n] = digits.parse().unwrap_or(u32::MAX);
            n += 1;
            if n == 3 {
                return out;
            }
        }
    }
    [255, 255, 255]
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear(rgb: [u32; 3]) -> [f64; 3] {
    rgb.map(|c| srgb_to_linear(c as f64 / 255.0))
}

/// A CSS color as linear RGB in 0..1.
pub(super) fn color_to_linear(s: &str) -> [f64; 3] {
    linear(parse_color(s))
}

/// A 0xRRGGBB number as linear RGB in 0..1.
pub(super) fn number_color_to_linear(n: f64) -> [f64; 3] {
    linear(unpack(n as i64 as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("orange"), [255, 165, 0]);
        assert_eq!(parse_color(" #F80 "), [255, 136, 0]);
        assert_eq!(parse_color("#4488ff"), [0x44, 0x88, 0xff]);
        assert_eq!(parse_color("rgb(255, 0, 0)"), [255, 0, 0]);
        assert_eq!(parse_color("rgba(1 2 3 / 50%)"), [1, 2, 3]);
        assert_eq!(parse_color("nonsense"), [255, 255, 255]);
        assert_eq!(parse_color("#12"), [255, 255, 255]);
    }

    /// The constants and the color table are the runtime's: these read
    /// calibration.ts and color.ts so the two sides cannot drift.
    #[test]
    fn match_the_runtime() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/3d/src/runtime");
        let cal = std::fs::read_to_string(dir.join("calibration.ts")).expect("calibration.ts");
        let num = |name: &str| -> String {
            let at = cal.find(&format!("export const {name}")).expect(name);
            let rest = &cal[at..];
            let v = &rest[rest.find('=').expect("=") + 1..rest.find(';').expect(";")];
            v.trim().to_owned()
        };
        assert_eq!(
            num("DIRECTIONAL_LUX_PER_UNIT").parse::<f64>().ok(),
            Some(DIRECTIONAL_LUX_PER_UNIT)
        );
        assert_eq!(
            num("AMBIENT_IBL_PER_UNIT").parse::<f64>().ok(),
            Some(AMBIENT_IBL_PER_UNIT)
        );
        assert_eq!(num("POINT_LUMENS_PER_UNIT"), "4 * Math.PI * 1000");
        let exp = num("DEFAULT_EXPOSURE");
        assert!(exp.contains("aperture: 16"), "{exp}");
        assert!(exp.contains("shutter: 1 / 125"), "{exp}");
        assert!(exp.contains("iso: 100"), "{exp}");

        let color = std::fs::read_to_string(dir.join("color.ts")).expect("color.ts");
        let start = color.find("const NAMED").expect("NAMED table");
        let body = &color[start..start + color[start..].find("\n};").expect("end of NAMED")];
        let mut ts: Vec<(String, u32)> = body
            .lines()
            .filter_map(|l| {
                let (k, v) = l.trim().trim_end_matches(',').split_once(": 0x")?;
                Some((k.trim().to_owned(), u32::from_str_radix(v.trim(), 16).ok()?))
            })
            .collect();
        ts.sort();
        let ours: Vec<(String, u32)> = NAMED_COLORS
            .iter()
            .map(|(k, v)| ((*k).to_owned(), *v))
            .collect();
        assert_eq!(ts, ours);
    }
}
