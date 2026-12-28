//! What a page looks like at one moment.

use bytes::Bytes;

use crate::image::Image;
use crate::{Error, Result};

/// A picture of a page. The engines make pixels or a PNG, and turning one
/// into the other takes a while, so do it away from the main thread.
#[derive(Debug, Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    drawn: Drawn,
}

#[derive(Debug, Clone)]
enum Drawn {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Pixels(Image),
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Png(Bytes),
}

impl Picture {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn of_pixels(image: Image) -> Self {
        Self {
            width: image.width,
            height: image.height,
            drawn: Drawn::Pixels(image),
        }
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn of_png(png: Bytes) -> Result<Self> {
        // The signature, the length and name of the first chunk, the size.
        let number = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
        let size = png
            .starts_with(b"\x89PNG")
            .then(|| (number(16), number(20)));
        let Some((Some(width), Some(height))) = size else {
            return Err(Error::failed("the picture of the page is not a PNG"));
        };
        Ok(Self {
            width,
            height,
            drawn: Drawn::Png(png),
        })
    }

    pub fn png(&self) -> Result<Bytes> {
        match &self.drawn {
            Drawn::Pixels(image) => image.encode().map(Bytes::from).map_err(Error::Failed),
            Drawn::Png(png) => Ok(png.clone()),
        }
    }

    /// Rows of blue, green, red and alpha, the colors multiplied by alpha.
    pub fn bgra(&self) -> Result<Bytes> {
        let decoded;
        let image = match &self.drawn {
            Drawn::Pixels(image) => image,
            Drawn::Png(png) => {
                decoded = Image::decode(png, u32::MAX).map_err(Error::Failed)?;
                &decoded
            }
        };
        let mut out = Vec::with_capacity(image.rgba.len());
        for [r, g, b, a] in image.pixels() {
            let part = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
            out.extend([part(b), part(g), part(r), a]);
        }
        Ok(out.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_a_file_or_pixels() {
        let image = Image {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 10, 255, 255, 255, 0, 51],
        };
        let drawn = Picture::of_pixels(image);
        let file = Picture::of_png(drawn.png().expect("a PNG")).expect("a picture");
        assert_eq!((file.width, file.height), (2, 1));
        for picture in [drawn, file] {
            let pixels = picture.bgra().expect("pixels");
            assert_eq!(&pixels[..], [10, 0, 255, 255, 0, 51, 51, 51]);
        }
        assert!(Picture::of_png(Bytes::from_static(b"\x89PNG\r\n")).is_err());
        assert!(Picture::of_png(Bytes::from_static(b"no")).is_err());
    }
}
