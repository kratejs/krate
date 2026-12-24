//! The pixels of a window: surfaces the window server reads itself, as the
//! contents of a layer. What is drawn is not copied again on its way to the
//! screen, and only what changed is drawn.

use std::ffi::c_void;

use krate_doc::profile;
use krate_native_platform::layout::Rect;
use krate_native_renderer::window::Scene;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{
    CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
};
use objc2_core_graphics::kCGColorSpaceSRGB;
use objc2_io_surface::{
    IOSurfaceLockOptions, IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceBytesPerRow,
    kIOSurfaceColorSpace, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth,
};
use objc2_quartz_core::{CALayer, CATransaction, kCAGravityTopLeft};

use crate::apple::ring::{Next, Ring};
use crate::blit::Painter;

/// `kCVPixelFormatType_32BGRA`: a pixel is `0xAARRGGBB` as a number.
const BGRA: i32 = i32::from_be_bytes(*b"BGRA");

pub struct Picture {
    layer: Retained<CALayer>,
    surfaces: Vec<Surface>,
    ring: Ring,
    size: (u32, u32),
    painter: Painter,
}

struct Surface {
    surface: CFRetained<IOSurfaceRef>,
    /// Pixels from a row to the next.
    stride: u32,
    height: u32,
}

/// The memory of a surface while the processor has it.
struct Locked<'a> {
    of: &'a Surface,
    how: IOSurfaceLockOptions,
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: it was locked in the same way.
        unsafe { self.of.surface.unlock(self.how, std::ptr::null_mut()) };
    }
}

impl Surface {
    fn new(width: u32, height: u32) -> Option<Self> {
        // SAFETY: constants of the frameworks, and a dictionary with the types the
        // documentation asks for.
        let surface = unsafe {
            let row = width as usize * 4;
            let row = IOSurfaceRef::align_property(kIOSurfaceBytesPerRow, row);
            let number = |n: usize| CFNumber::new_i32(i32::try_from(n).unwrap_or(0));
            let values = [
                number(width as usize),
                number(height as usize),
                number(4),
                number(row),
                CFNumber::new_i32(BGRA),
            ];
            let keys: [&CFString; 5] = [
                kIOSurfaceWidth,
                kIOSurfaceHeight,
                kIOSurfaceBytesPerElement,
                kIOSurfaceBytesPerRow,
                kIOSurfacePixelFormat,
            ];
            let values: Vec<&CFNumber> = values.iter().map(|v| &**v).collect();
            let about = CFDictionary::from_slices(&keys, &values);
            let surface = IOSurfaceRef::new(about.as_opaque())?;
            // Pages mean sRGB, and the server brings that to each display.
            let color: &CFType = kCGColorSpaceSRGB;
            surface.set_value(kIOSurfaceColorSpace, color);
            surface
        };
        let stride = u32::try_from(surface.bytes_per_row() / 4).ok()?;
        (stride >= width && surface.height() >= height as usize).then_some(Self {
            surface,
            stride,
            height,
        })
    }

    fn lock(&self, how: IOSurfaceLockOptions) -> Option<Locked<'_>> {
        // SAFETY: the seed is not asked for.
        let answer = unsafe { self.surface.lock(how, std::ptr::null_mut()) };
        (answer == 0).then_some(Locked { of: self, how })
    }

    fn len(&self) -> usize {
        self.stride as usize * self.height as usize
    }
}

impl Locked<'_> {
    fn start(&self) -> *mut u32 {
        let start: *mut c_void = self.of.surface.base_address().as_ptr();
        start.cast()
    }

    fn pixels(&self) -> &[u32] {
        // SAFETY: the surface has this many pixels, which nobody changes while it
        // is locked: this process only draws into another one.
        unsafe { std::slice::from_raw_parts(self.start(), self.of.len()) }
    }

    /// To be asked for once for each lock.
    #[allow(clippy::mut_from_ref)]
    unsafe fn pixels_mut(&self) -> &mut [u32] {
        // SAFETY: as above, and the caller has the only reference.
        unsafe { std::slice::from_raw_parts_mut(self.start(), self.of.len()) }
    }
}

fn copy(from: &[u32], to: &mut [u32], stride: u32, rect: &Rect) {
    for y in rect.y..rect.y + rect.height {
        let at = y as usize * stride as usize + rect.x as usize;
        let row = at..at + rect.width as usize;
        to[row.clone()].copy_from_slice(&from[row]);
    }
}

impl Picture {
    pub fn new() -> Self {
        let layer = CALayer::new();
        layer.setAnchorPoint(CGPoint::new(0.0, 0.0));
        // It counts from the top, like the view it is in.
        layer.setGeometryFlipped(true);
        layer.setOpaque(true);
        // A picture of another size stays at the corner, and is not stretched.
        // SAFETY: a constant of the framework.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        Self {
            layer,
            surfaces: Vec::new(),
            ring: Ring::default(),
            size: (0, 0),
            painter: Painter::default(),
        }
    }

    pub fn layer(&self) -> &CALayer {
        &self.layer
    }

    /// The view has another size or another scale.
    pub fn fit(&self, bounds: CGRect, scale: f64) {
        quietly(|| {
            self.layer.setContentsScale(scale);
            self.layer.setFrame(bounds);
        });
    }

    /// Keeps the picture that is shown and no other.
    pub fn trim(&mut self) {
        if let Some(newest) = self.ring.trim() {
            let left = self.surfaces.swap_remove(newest);
            self.surfaces.clear();
            self.surfaces.push(left);
        }
    }

    /// Nothing new was shown for a while: the picture that is shown is enough. The
    /// others take 16 MB each on a Retina display, and come back with the next one.
    pub fn rest(&mut self) {
        self.painter.rest();
        self.trim();
    }

    /// Shows a scene. False when the window server still has all surfaces, and
    /// nothing was drawn.
    /// Lets what is behind the view show where the pixels are not opaque.
    pub fn set_glass(&self, glass: bool) {
        self.layer.setOpaque(!glass);
    }

    pub fn present(&mut self, scene: &Scene, size: (u32, u32)) -> bool {
        if size.0 == 0 || size.1 == 0 {
            return true;
        }
        if self.size != size {
            self.size = size;
            self.surfaces.clear();
            self.ring = Ring::default();
        }
        let whole = Rect::new(0, 0, size.0.cast_signed(), size.1.cast_signed());
        let at = match self.ring.next(|n| self.surfaces[n].surface.is_in_use()) {
            Next::Use(at) => at,
            Next::Make(at) => {
                let Some(made) = Surface::new(size.0, size.1) else {
                    eprintln!("krate: macOS gave no surface of {} by {}", size.0, size.1);
                    return true;
                };
                self.surfaces.push(made);
                self.ring.add(whole);
                at
            }
            Next::Wait => return false,
        };
        let (surfaces, ring) = (&self.surfaces, &self.ring);
        let to = &surfaces[at];
        let Some(locked) = to.lock(IOSurfaceLockOptions::empty()) else {
            return false;
        };
        // SAFETY: the only call for this lock.
        let pixels = unsafe { locked.pixels_mut() };
        let start = pixels.as_mut_ptr();
        // The rows are as long as those of the surface.
        let area = (to.stride, to.height);
        let damage = self
            .painter
            .draw_into(scene, area, ring.is_lost(), |damage| {
                let missing = ring.repair(at, damage);
                if let Some(from) = ring.newest().filter(|_| !missing.is_empty())
                    && let Some(from) = surfaces[from].lock(IOSurfaceLockOptions::ReadOnly)
                {
                    for rect in &missing {
                        copy(from.pixels(), pixels, to.stride, rect);
                    }
                }
                pixels
            });
        if damage.is_empty() {
            profile::log_frame();
            return true;
        }
        for rect in &damage {
            for y in rect.y..rect.y + rect.height {
                let from = y as usize * to.stride as usize + rect.x as usize;
                // SAFETY: the painter has given the pixels back, and its rectangles
                // are inside of them.
                let row =
                    unsafe { std::slice::from_raw_parts_mut(start.add(from), rect.width as usize) };
                // The painter leaves this byte as it comes.
                row.iter_mut().for_each(|px| *px |= 0xff00_0000);
            }
        }
        drop(locked);
        {
            let _span = profile::logged(profile::Phase::Present);
            let contents: &AnyObject = to.surface.as_ref();
            // SAFETY: a surface is one of the kinds of contents a layer takes.
            quietly(|| unsafe { self.layer.setContents(Some(contents)) });
        }
        self.ring.drawn(at, &damage, whole);
        profile::log_frame();
        true
    }
}

/// Changes a layer at once. It would fade to the new contents otherwise.
fn quietly(change: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    change();
    CATransaction::commit();
}
