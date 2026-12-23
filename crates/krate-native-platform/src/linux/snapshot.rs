//! Pictures of a page, which WebKit draws into a surface of cairo.

use std::ffi::c_int;

use super::ffi::{NULL, Ptr};
use super::later::{failed, ready};
use super::{api, callback};
use crate::image::Image;
use crate::{Error, Result};

const ARGB32: c_int = 0;
const RGB24: c_int = 1;

/// What to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Visible = 0,
    Whole = 1,
}

/// A surface of ours.
struct Surface(Ptr);

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: ours, and freed once.
        unsafe { (api().cairo.cairo_surface_destroy)(self.0) };
    }
}

impl Surface {
    /// Reads the pixels, whatever kind of surface it is.
    fn read(&self) -> Result<Image> {
        let c = &api().cairo;
        // SAFETY: the surface is alive. The mapped image lives until it is
        // unmapped, and its data has as many rows of the stride as it says.
        unsafe {
            let image = (c.cairo_surface_map_to_image)(self.0, NULL);
            (c.cairo_surface_flush)(image);
            let size = |n: c_int| usize::try_from(n).unwrap_or(0);
            let width = size((c.cairo_image_surface_get_width)(image));
            let height = size((c.cairo_image_surface_get_height)(image));
            let stride = size((c.cairo_image_surface_get_stride)(image));
            let data = (c.cairo_image_surface_get_data)(image);
            let format = (c.cairo_image_surface_get_format)(image);
            let read = if data.is_null() || width == 0 || height == 0 {
                Err(Error::failed("the picture of the page is empty"))
            } else if format != ARGB32 && format != RGB24 {
                Err(Error::failed(
                    "the picture of the page has an unknown format",
                ))
            } else {
                let data = std::slice::from_raw_parts(data, stride * height);
                Ok(Image::from_cairo(data, width, stride, format == RGB24))
            };
            (c.cairo_surface_unmap_image)(self.0, image);
            read
        }
    }
}

/// Draws a webview.
pub fn take(widget: Ptr, region: Region, answer: impl FnOnce(Result<Image>) + 'static) {
    let w = &api().webkit;
    let (ready, done) = ready(move |view, result| {
        let mut error = NULL;
        // SAFETY: the arguments of the callback; the surface is ours.
        let surface =
            unsafe { (w.webkit_web_view_get_snapshot_finish)(view, result, &raw mut error) };
        let picture = if surface.is_null() {
            Err(failed("drawing the page", error))
        } else {
            Surface(surface).read()
        };
        callback((), |_| answer(picture));
    });
    // SAFETY: the webview is alive, and WebKit holds it until the callback,
    // which is told once.
    unsafe {
        (w.webkit_web_view_get_snapshot)(widget, region as c_int, 0, NULL, ready, done);
    }
}
