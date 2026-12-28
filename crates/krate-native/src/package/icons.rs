//! The icon of an app in every size and format that systems ask for.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::{FilterType, resize};
use image::{DynamicImage, ImageReader, Rgba, RgbaImage};

const SMALLEST: u32 = 16;
/// The sizes in a Windows icon.
const WINDOWS: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
/// The sizes that a Linux theme has.
pub const LINUX: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];
/// The elements of a macOS icon that hold PNG images. The last four are the
/// sizes for sharp screens.
const MAC: [(&[u8; 4], u32); 11] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"icp6", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic13", 256),
    (b"ic14", 512),
];

pub struct Icon {
    /// The picture, and halves of it: a small icon is not made from a large
    /// picture in one step.
    halves: Vec<RgbaImage>,
    made: RefCell<BTreeMap<u32, Vec<u8>>>,
    /// No picture was given, so this is a colored square.
    pub generated: bool,
    /// Large sizes look soft.
    pub small: bool,
}

/// Reads a picture and pads it to a square.
pub fn load(path: &Path) -> Result<RgbaImage, String> {
    let shown = path.display();
    let file = ImageReader::open(path).map_err(|e| format!("{shown}: {e}"))?;
    let file = file
        .with_guessed_format()
        .map_err(|e| format!("{shown}: {e}"))?;
    let image = file.decode();
    let image = image.map_err(|e| format!("{shown} is not a PNG or JPEG image: {e}"))?;
    let (w, h) = (image.width(), image.height());
    if w.min(h) < SMALLEST {
        return Err(format!(
            "{shown} is {w}x{h}; an icon needs at least 256x256 (1024x1024 is best)"
        ));
    }
    let image = image.into_rgba8();
    if w == h {
        return Ok(image);
    }
    let edge = w.max(h);
    let mut square = RgbaImage::new(edge, edge);
    let (x, y) = ((edge - w) / 2, (edge - h) / 2);
    image::imageops::replace(&mut square, &image, x.into(), y.into());
    Ok(square)
}

/// A square with round corners, in a color of the app's own.
fn placeholder(name: &str) -> RgbaImage {
    const EDGE: u32 = 1024;
    const ROUND: i64 = 200;
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    let part = |least: u32, shift: u32| least + (hash >> shift & 0x7f);
    let base = [part(60, 0), part(60, 8), part(100, 16)];
    let edge = i64::from(EDGE);
    let outside = |at: u32| {
        let at = i64::from(at);
        (ROUND - at).max(at - (edge - 1 - ROUND)).max(0)
    };
    RgbaImage::from_fn(EDGE, EDGE, |x, y| {
        let (dx, dy) = (outside(x), outside(y));
        if dx * dx + dy * dy > ROUND * ROUND {
            return Rgba([0; 4]);
        }
        let lighter = y * 60 / EDGE;
        let [r, g, b] = base.map(|c| u8::try_from(c + lighter).unwrap_or(u8::MAX));
        Rgba([r, g, b, 255])
    })
}

impl Icon {
    /// Reads the picture, or makes one for an app that names none.
    pub fn read(path: Option<&Path>, app_id: &str) -> Result<Self, String> {
        let image = path.map_or_else(|| Ok(placeholder(app_id)), load)?;
        let small = image.width() < 512;
        let mut halves = vec![image];
        while let Some(last) = halves.last().filter(|i| i.width() / 2 >= SMALLEST) {
            let half = last.width() / 2;
            halves.push(resize(last, half, half, FilterType::CatmullRom));
        }
        Ok(Self {
            halves,
            made: RefCell::default(),
            generated: path.is_none(),
            small,
        })
    }

    pub fn png(&self, size: u32) -> Result<Vec<u8>, String> {
        if let Some(png) = self.made.borrow().get(&size) {
            return Ok(png.clone());
        }
        let enough = self.halves.iter().rev().find(|i| i.width() >= size);
        let from = enough.unwrap_or(&self.halves[0]);
        let image = if from.width() == size {
            from.clone()
        } else {
            resize(from, size, size, FilterType::CatmullRom)
        };
        let png = encode(image)?;
        self.made.borrow_mut().insert(size, png.clone());
        Ok(png)
    }

    /// The images of a Windows icon with their widths.
    pub fn windows(&self) -> Result<Vec<(u32, Vec<u8>)>, String> {
        WINDOWS.iter().map(|s| Ok((*s, self.png(*s)?))).collect()
    }

    /// A Windows icon file.
    pub fn ico(&self) -> Result<Vec<u8>, String> {
        let images = self.windows()?;
        let mut out: Vec<u8> = [0, 1, WINDOWS.len() as u16]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut at = 6 + 16 * images.len();
        for (size, png) in &images {
            // 0 stands for 256.
            let edge = u8::try_from(*size).unwrap_or(0);
            out.extend([edge, edge, 0, 0, 1, 0, 32, 0]);
            for n in [png.len(), at] {
                out.extend(u32::try_from(n).unwrap_or(0).to_le_bytes());
            }
            at += png.len();
        }
        out.extend(images.into_iter().flat_map(|(_, png)| png));
        Ok(out)
    }

    /// A macOS icon file.
    pub fn icns(&self) -> Result<Vec<u8>, String> {
        let mut out = b"icns\0\0\0\0".to_vec();
        for (kind, size) in MAC {
            let png = self.png(size)?;
            out.extend(kind);
            out.extend(u32::try_from(8 + png.len()).unwrap_or(0).to_be_bytes());
            out.extend(png);
        }
        let len = u32::try_from(out.len()).unwrap_or(0);
        out[4..8].copy_from_slice(&len.to_be_bytes());
        Ok(out)
    }
}

pub fn encode(image: RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    let to = PngEncoder::new_with_quality(&mut png, CompressionType::Best, PngFilter::Adaptive);
    let written = DynamicImage::from(image).write_with_encoder(to);
    written.map_err(|e| format!("writing a PNG: {e}"))?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_without_an_icon_gets_one_in_all_formats() {
        let icon = Icon::read(None, "com.acme.app").expect("a square");
        assert!(icon.generated && !icon.small);
        for size in [16, 44, 256, 1024] {
            let png = image::load_from_memory(&icon.png(size).expect("made")).expect("a PNG");
            assert_eq!((png.width(), png.height()), (size, size));
            assert!(png.into_rgba8().get_pixel(0, 0)[3] < 32, "round at {size}");
        }
        let ico = icon.ico().expect("made");
        assert_eq!(ico[..6], [0, 0, 1, 0, 7, 0]);
        let last = 6 + 16 * 6;
        let number = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().expect("four"));
        let (len, at) = (number(last + 8) as usize, number(last + 12) as usize);
        assert_eq!((ico[last], at + len), (0, ico.len()));
        assert_eq!(ico[at + 1..at + 4], *b"PNG");
        let icns = icon.icns().expect("made");
        let len = u32::from_be_bytes(icns[4..8].try_into().expect("four"));
        assert_eq!((&icns[..4], len as usize), (&b"icns"[..], icns.len()));
    }

    #[test]
    fn a_picture_is_padded_to_a_square() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("wide.png");
        let image = RgbaImage::from_pixel(64, 32, Rgba([9, 9, 9, 255]));
        std::fs::write(&path, encode(image).expect("a PNG")).expect("written");
        let icon = Icon::read(Some(&path), "x").expect("read");
        assert!(icon.small && !icon.generated);
        let png = image::load_from_memory(&icon.png(64).expect("made")).expect("a PNG");
        let png = png.into_rgba8();
        assert_eq!((png.get_pixel(5, 2)[3], png.get_pixel(5, 32)[3]), (0, 255));
        assert!(Icon::read(Some(dir.path()), "x").is_err());
    }
}
