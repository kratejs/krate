//! PNG images as pixels, for the systems that want those.

use std::io::Cursor;

use png::{ColorType, Decoder, Transformations};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Image {
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and alpha, not multiplied.
    pub rgba: Vec<u8>,
}

impl Image {
    /// Decodes an image of at most `edge` pixels on a side.
    pub fn decode(data: &[u8], edge: u32) -> Result<Self, String> {
        let bad = |e: png::DecodingError| format!("the icon is not a valid PNG: {e}");
        let mut decoder = Decoder::new(Cursor::new(data));
        decoder
            .set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
        let mut reader = decoder.read_info().map_err(bad)?;
        let (width, height) = reader.info().size();
        if width > edge || height > edge {
            return Err(format!(
                "the icon is {width}x{height} pixels; use at most {edge} on a side"
            ));
        }
        // Known to fit, because the sides are small.
        let mut pixels = vec![0; reader.output_buffer_size().unwrap_or_default()];
        let frame = reader.next_frame(&mut pixels).map_err(bad)?;
        pixels.truncate(frame.buffer_size());
        let rgba = match frame.color_type {
            ColorType::GrayscaleAlpha => pixels
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            ColorType::Rgb => pixels
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            _ => pixels,
        };
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// The pixels of cairo: words of alpha, red, green and blue, the colors
    /// multiplied by alpha. An `opaque` one does not set alpha. Those of GDI
    /// are the same.
    #[cfg(target_endian = "little")]
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn from_cairo(data: &[u8], width: usize, stride: usize, opaque: bool) -> Self {
        let whole = |c: u8, a: u8| {
            let (c, a) = (u32::from(c), u32::from(a));
            u8::try_from((c * 255 + a / 2) / a).unwrap_or(u8::MAX)
        };
        let row = width * 4;
        let mut rgba = Vec::with_capacity(data.len() / stride * row);
        for line in data.chunks_exact(stride) {
            for p in line[..row].chunks_exact(4) {
                rgba.extend(match (p[3], opaque) {
                    (_, true) | (255, _) => [p[2], p[1], p[0], 255],
                    (0, _) => [0; 4],
                    (a, _) => [whole(p[2], a), whole(p[1], a), whole(p[0], a), a],
                });
            }
        }
        let height = data.len() / stride;
        Self {
            width: u32::try_from(width).unwrap_or(0),
            height: u32::try_from(height).unwrap_or(0),
            rgba,
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let bad = |e: png::EncodingError| format!("the picture cannot be a PNG: {e}");
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(ColorType::Rgba);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(bad)?;
        writer.write_image_data(&self.rgba).map_err(bad)?;
        writer.finish().map_err(bad)?;
        Ok(out)
    }

    /// At most `width` pixels wide, in the same proportions. Each pixel is the
    /// average of those it stands for.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn shrink(self, width: u32) -> Self {
        if width == 0 || self.width <= width {
            return self;
        }
        let (from_w, from_h) = (self.width as usize, self.height as usize);
        let to_w = width as usize;
        let to_h = (from_h * to_w / from_w).max(1);
        let span = |n: usize, from: usize, to: usize| {
            let start = n * from / to;
            start..((n + 1) * from / to).max(start + 1)
        };
        let mut rgba = Vec::with_capacity(to_w * to_h * 4);
        for y in 0..to_h {
            for x in 0..to_w {
                // The colors count as much as they can be seen.
                let (mut sum, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
                for row in span(y, from_h, to_h) {
                    for column in span(x, from_w, to_w) {
                        let at = (row * from_w + column) * 4;
                        let a = u64::from(self.rgba[at + 3]);
                        for (s, c) in sum.iter_mut().zip(&self.rgba[at..at + 3]) {
                            *s += u64::from(*c) * a;
                        }
                        alpha += a;
                        count += 1;
                    }
                }
                rgba.extend(sum.map(|s| (s / alpha.max(1)) as u8));
                rgba.push((alpha / count) as u8);
            }
        }
        Self {
            width,
            height: to_h as u32,
            rgba,
        }
    }

    pub fn pixels(&self) -> impl Iterator<Item = [u8; 4]> {
        self.rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]])
    }

    /// Whether everything that can be seen has one shade of gray, such as
    /// black shapes with soft edges. macOS draws such an image in the color
    /// of its menu bar.
    pub fn single_tone(&self) -> bool {
        const GRAY: u8 = 12;
        const TONE: u8 = 24;
        let mut seen = self.pixels().filter(|p| p[3] > 0);
        let Some([first, ..]) = seen.next() else {
            return false;
        };
        self.pixels().filter(|p| p[3] > 0).all(|[r, g, b, _]| {
            let near = |a: u8, b: u8, by| a.abs_diff(b) <= by;
            near(r, g, GRAY)
                && near(g, b, GRAY)
                && near(r, b, GRAY)
                && [r, g, b].into_iter().all(|c| near(c, first, TONE))
        })
    }
}

/// The size in points of an image in the menu bar of macOS, which has room
/// for 18 of them.
pub(crate) fn menu_bar_size(width: u32, height: u32) -> (f64, f64) {
    const HIGH: f64 = 18.0;
    let (w, h) = (f64::from(width), f64::from(height));
    if h <= HIGH {
        (w, h)
    } else {
        (w * HIGH / h, HIGH)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn png(width: u32, height: u32, color: ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        let mut writer = encoder.write_header().expect("a header");
        writer.write_image_data(data).expect("pixels");
        drop(writer);
        out
    }

    #[test]
    fn a_picture_shrinks_to_averages() {
        let picture = Image {
            width: 4,
            height: 2,
            rgba: [
                [100, 0, 0, 255],
                [200, 0, 0, 255],
                [9, 9, 9, 0],
                [50, 60, 70, 255],
                [100, 0, 0, 255],
                [200, 0, 0, 255],
                [9, 9, 9, 0],
                [50, 60, 70, 255],
            ]
            .concat(),
        };
        let small = picture.clone().shrink(2);
        assert_eq!((small.width, small.height), (2, 1));
        assert_eq!(small.rgba, [150, 0, 0, 255, 50, 60, 70, 127]);
        assert_eq!(picture.clone().shrink(4), picture);
        assert_eq!(picture.clone().shrink(1).height, 1);
    }

    #[test]
    fn every_kind_of_png_becomes_pixels() {
        let decode = |color, data: &[u8]| {
            let image = Image::decode(&png(2, 1, color, data), 2).expect("an image");
            image.rgba
        };
        let gray = [7, 7, 7, 255, 9, 9, 9, 255];
        assert_eq!(decode(ColorType::Grayscale, &[7, 9]), gray);
        assert_eq!(decode(ColorType::GrayscaleAlpha, &[7, 255, 9, 255]), gray);
        assert_eq!(decode(ColorType::Rgb, &[7, 7, 7, 9, 9, 9]), gray);
        let rgba = [1, 2, 3, 4, 5, 6, 7, 0];
        assert_eq!(decode(ColorType::Rgba, &rgba), rgba);
    }

    #[test]
    fn a_bad_image_is_refused() {
        let good = png(2, 1, ColorType::Grayscale, &[0, 0]);
        assert!(
            Image::decode(&good, 1)
                .expect_err("too wide")
                .contains("2x1")
        );
        assert!(Image::decode(b"nothing", 9).is_err());
        assert!(Image::decode(&good[..good.len() - 20], 9).is_err());
    }

    #[test]
    fn icons_of_one_tone() {
        let tone = |rgba: &[u8]| {
            Image {
                width: rgba.len() as u32 / 4,
                height: 1,
                rgba: rgba.to_vec(),
            }
            .single_tone()
        };
        assert!(tone(&[0, 0, 0, 255, 9, 9, 9, 40, 255, 0, 0, 0]));
        assert!(!tone(&[0, 0, 0, 255, 99, 99, 99, 255]), "two shades");
        assert!(!tone(&[200, 30, 30, 255]), "a color");
        assert!(!tone(&[0, 0, 0, 0]), "nothing to see");
    }

    #[test]
    fn a_tall_icon_shrinks_for_the_menu_bar() {
        assert_eq!(menu_bar_size(36, 36), (18.0, 18.0));
        assert_eq!(menu_bar_size(72, 36), (36.0, 18.0));
        assert_eq!(menu_bar_size(16, 10), (16.0, 10.0));
    }

    #[test]
    fn pictures_of_cairo_become_png() {
        // Two rows of two pixels, with four bytes behind each row.
        #[rustfmt::skip]
        let data = [
            30, 20, 10, 255,  0, 0, 64, 128,  9, 9, 9, 9,
            5, 5, 5, 0,       1, 2, 3, 0,     9, 9, 9, 9,
        ];
        let clear = Image::from_cairo(&data, 2, 12, false);
        assert_eq!((clear.width, clear.height), (2, 2));
        assert_eq!(clear.rgba[..8], [10, 20, 30, 255, 128, 0, 0, 128]);
        assert_eq!(clear.rgba[8..], [0; 8]);
        let opaque = Image::from_cairo(&data, 2, 12, true);
        assert_eq!(opaque.rgba[12..], [3, 2, 1, 255], "alpha is not set there");
        let png = clear.encode().expect("a PNG");
        assert_eq!(Image::decode(&png, 2).as_ref(), Ok(&clear));
    }
}
