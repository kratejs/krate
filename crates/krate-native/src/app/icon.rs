//! The icon of an app as the shell shows it on its windows.

use std::path::{Path, PathBuf};

use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::{FilterType, resize};
use image::{DynamicImage, ImageReader, RgbaImage};

/// Enough for a title bar, a task bar and a dock at twice their size.
const EDGE: u32 = 256;
const SMALLEST: u32 = 16;

/// Reads an icon and pads it to a square.
fn load(path: &Path) -> Result<RgbaImage, String> {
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

/// The icon of the config as a PNG, or why there is none. Packaging reports the
/// same as errors, but an app starts without an icon too.
pub fn read(root: &Path, icon: &str) -> Result<Vec<u8>, String> {
    let path: PathBuf = krate_diag::paths::native(root.join(icon));
    let real = krate_diag::paths::canonicalize;
    let (Ok(inside), Ok(file)) = (real(root), real(&path)) else {
        return Err(format!("native.icons: {} does not exist", path.display()));
    };
    if !file.starts_with(&inside) {
        return Err(format!("native.icons {icon} is outside the project"));
    }
    let image = load(&path).map_err(|e| format!("native.icons: {e}"))?;
    let image = if image.width() == EDGE {
        image
    } else {
        resize(&image, EDGE, EDGE, FilterType::CatmullRom)
    };
    let mut png = Vec::new();
    let to = PngEncoder::new_with_quality(&mut png, CompressionType::Best, PngFilter::Adaptive);
    let written = DynamicImage::from(image).write_with_encoder(to);
    written.map_err(|e| format!("native.icons: {e}"))?;
    Ok(png)
}
