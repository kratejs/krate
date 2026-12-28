//! GPUI's Direct3D window renderer on the same Win32 event loop as GDI.
//! Krate lays out and rasterizes the document. Retain its pixels and upload
//! only changed regions as GPUI image sprites, in device coordinates.

use std::borrow::Cow;

use gpui::{
    AtlasKey, Bounds, ContentMask, DevicePixels, ImageId, PolychromeSprite, RenderImageParams,
    ScaledPixels, Scene, WindowBackgroundAppearance, point, size,
};
use gpui_renderer_d3d11::{D3D11Renderer, D3D11Session, FontRenderingParams};
use krate_doc::profile;
use krate_native_platform::layout::Rect;
use krate_native_platform::{Error, Options, Result, probe};
use krate_native_renderer::window::{Loop, WindowSystem};
use windows::Win32::Foundation::HWND;

use super::kit;
use super::math::cut;

/// Only registered in the feature-enabled x64 shell.
pub struct Gpui;

impl WindowSystem for Gpui {
    fn name(&self) -> &'static str {
        "gpui"
    }

    fn probe(&self) -> probe::Display {
        probe::Display {
            available: true,
            detail: "GPUI on Win32 (Direct3D 11)".into(),
        }
    }

    fn start(&self, options: &Options) -> Result<Box<dyn Loop>> {
        let session = D3D11Session::new(false).map_err(unavailable)?;
        kit::start_with(options, kit::Graphics::Gpui(session))
    }
}

fn unavailable(error: impl std::fmt::Display) -> Error {
    Error::failed(format!(
        "GPUI Direct3D 11 presentation failed: {error:#}. Set native.rendererWindow to \"cpu\" to use Win32 GDI"
    ))
}

pub(super) struct Picture {
    renderer: D3D11Renderer,
    pub pixels: Vec<u32>,
    extent: (u32, u32),
}

impl Picture {
    pub fn new(session: &D3D11Session, window: HWND) -> Result<Self> {
        // GPUI does not rasterize glyphs for us. Only image shaders are used.
        let fonts = FontRenderingParams {
            gamma_ratios: [0.; 4],
            grayscale_enhanced_contrast: 0.,
            subpixel_enhanced_contrast: 0.,
            is_bgr: false,
        };
        let renderer = session
            .create_renderer(window, fonts)
            .map_err(unavailable)?;
        if std::env::var_os("KRATE_RENDERER_TRACE").as_deref() == Some("1".as_ref()) {
            let specs = renderer.gpu_specs().map_err(unavailable)?;
            // Basic Render Driver can report a zero DXGI software flag on
            // Windows Server. Preserve the adapter name for diagnostics.
            let software = specs.is_software_emulated
                || specs
                    .device_name
                    .eq_ignore_ascii_case("Microsoft Basic Render Driver");
            eprintln!(
                "krate: gpui d3d11 adapter={:?} software={} driver={:?} version={:?}",
                specs.device_name, software, specs.driver_name, specs.driver_info
            );
        }
        Ok(Self {
            renderer,
            pixels: Vec::new(),
            extent: (0, 0),
        })
    }

    pub fn resize(&mut self, extent: (u32, u32)) -> Result<bool> {
        if self.extent == extent {
            return Ok(false);
        }
        let (width, height) = extent;
        if width > 16384 || height > 16384 {
            return Err(unavailable(
                "window exceeds the Direct3D texture size limit",
            ));
        }
        self.renderer.sprite_atlas().remove_where(&mut |_| true);
        self.renderer.resize(size(width.into(), height.into()));
        self.pixels.resize(width as usize * height as usize, 0);
        self.extent = extent;
        Ok(true)
    }

    pub fn present(&mut self, damage: &[Rect], clear: bool) -> Result<()> {
        let _span = profile::logged(profile::Phase::Present);
        let atlas = self.renderer.sprite_atlas();
        let mut scene = Scene::default();
        let (width, height) = self.extent;
        let window = Rect::new(0, 0, width as i32, height as i32);
        // The atlas belongs to this window. Keys are stable until resize.
        const EDGE: usize = 256;
        for y in (0..window.height).step_by(EDGE) {
            for x in (0..window.width).step_by(EDGE) {
                let rect = cut(Rect::new(x, y, EDGE as i32, EDGE as i32), window);
                let key = AtlasKey::Image(RenderImageParams {
                    image_id: ImageId(y as usize * width as usize + x as usize),
                    frame_index: 0,
                });
                if damage.iter().any(|&area| {
                    let overlap = cut(rect, area);
                    overlap.width > 0 && overlap.height > 0
                }) {
                    atlas.remove(&key);
                }
                let tile = atlas
                    .get_or_insert_with(key, &mut || {
                        let mut upload =
                            Vec::with_capacity((rect.width * rect.height * 4) as usize);
                        for row in y..y + rect.height {
                            let start = (row * window.width + x) as usize;
                            let pixels = &self.pixels[start..start + rect.width as usize];
                            upload.extend(pixels.iter().flat_map(|pixel| bgra(*pixel)));
                        }
                        let extent = size(DevicePixels(rect.width), DevicePixels(rect.height));
                        Ok(Some((extent, Cow::Owned(upload))))
                    })
                    .map_err(unavailable)?
                    .ok_or_else(|| unavailable("no sprite texture"))?;
                let bounds = Bounds {
                    origin: point(ScaledPixels(x as f32), ScaledPixels(y as f32)),
                    size: size(
                        ScaledPixels(rect.width as f32),
                        ScaledPixels(rect.height as f32),
                    ),
                };
                scene.insert_primitive(PolychromeSprite {
                    order: 0,
                    pad: 0,
                    tile,
                    grayscale: false.into(),
                    opacity: 1.,
                    bounds,
                    content_mask: ContentMask { bounds },
                    corner_radii: Default::default(),
                });
            }
        }
        scene.finish();
        let background = if clear {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        };
        self.renderer.draw(&scene, background).map_err(unavailable)
    }
}

// Krate's ARGB is premultiplied. The GPUI image shader takes straight BGRA.
fn bgra(pixel: u32) -> [u8; 4] {
    let [b, g, r, a] = pixel.to_le_bytes();
    if a == 0 || a == 255 {
        return [b, g, r, a];
    }
    let alpha = u32::from(a);
    let straight = |v: u8| ((u32::from(v) * 255 + alpha / 2) / alpha).min(255) as u8;
    [straight(b), straight(g), straight(r), a]
}

#[cfg(test)]
mod tests {
    #[test]
    fn sprites_take_straight_bgra() {
        assert_eq!(super::bgra(0xff112233), [0x33, 0x22, 0x11, 0xff]);
        assert_eq!(super::bgra(0x80804020), [64, 128, 255, 128]);
        assert_eq!(super::bgra(0), [0; 4]);
    }
}
