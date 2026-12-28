//! GPUI's Direct3D window renderer on the same Win32 event loop as GDI.
//! Krate lays out and rasterizes the document. Retain its pixels and upload
//! only changed regions as GPUI image sprites, in device coordinates.

use std::borrow::Cow;
use std::time::Instant;

use gpui::{
    AtlasKey, AtlasTile, Bounds, ContentMask, DevicePixels, ImageId, PolychromeSprite,
    RenderImageParams, ScaledPixels, Scene, WindowBackgroundAppearance, point, size,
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

const EDGE: usize = 256;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PresentStats {
    pub upload_us: u128,
    pub draw_us: u128,
    pub tiles_uploaded: usize,
    pub tiles_total: usize,
    pub upload_bytes: usize,
}

pub(super) struct Picture {
    renderer: D3D11Renderer,
    pub pixels: Vec<u32>,
    upload: Vec<u8>,
    scene: Scene,
    tiles: Vec<Option<AtlasTile>>,
    extent: (u32, u32),
    presented: bool,
    rested: bool,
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
            upload: Vec::new(),
            scene: Scene::default(),
            tiles: Vec::new(),
            extent: (0, 0),
            presented: false,
            rested: false,
        })
    }

    pub fn is_rested(&self) -> bool {
        self.rested
    }

    pub fn has_presented(&self, extent: (u32, u32)) -> bool {
        self.presented && self.extent == extent
    }

    /// Releases the CPU framebuffer, upload scratch, scene storage and GPU
    /// sprite atlas while idle. DirectComposition keeps the presented front
    /// buffer on screen until the next draw.
    pub fn rest(&mut self) {
        if self.rested {
            return;
        }
        self.pixels = Vec::new();
        self.upload = Vec::new();
        self.scene = Scene::default();
        self.tiles.fill(None);
        self.renderer.sprite_atlas().remove_where(&mut |_| true);
        self.rested = true;
    }

    pub fn prepare(&mut self, extent: (u32, u32)) -> Result<bool> {
        let (width, height) = extent;
        let count = width as usize * height as usize;
        if self.extent != extent {
            if width > 16384 || height > 16384 {
                return Err(unavailable(
                    "window exceeds the Direct3D texture size limit",
                ));
            }
            self.renderer.sprite_atlas().remove_where(&mut |_| true);
            self.renderer.resize(size(width.into(), height.into()));
            self.pixels.resize(count, 0);
            if self.pixels.capacity() > count.saturating_mul(2) {
                self.pixels.shrink_to_fit();
            }
            self.tiles.clear();
            self.tiles.resize(tile_count(extent), None);
            self.extent = extent;
            self.presented = false;
            self.rested = false;
            return Ok(true);
        }
        if self.rested || self.pixels.len() != count {
            self.pixels.resize(count, 0);
            self.rested = false;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn present(&mut self, damage: &[Rect], clear: bool, trace: bool) -> Result<PresentStats> {
        let _span = profile::logged(profile::Phase::Present);
        let atlas = self.renderer.sprite_atlas();
        self.scene.clear();
        let (width, height) = self.extent;
        let window = Rect::new(0, 0, width as i32, height as i32);
        let mut stats = PresentStats {
            tiles_total: self.tiles.len(),
            ..PresentStats::default()
        };
        // The atlas belongs to this window. Keys are stable until resize.
        let mut idx = 0usize;
        for y in (0..window.height).step_by(EDGE) {
            for x in (0..window.width).step_by(EDGE) {
                let rect = cut(Rect::new(x, y, EDGE as i32, EDGE as i32), window);
                let dirty = tile_damaged(rect, damage);
                let tile = match self.tiles[idx] {
                    Some(tile) if !dirty => tile,
                    _ => {
                        let upload_start = trace.then(Instant::now);
                        let key = tile_key(width, x, y);
                        if self.tiles[idx].take().is_some() {
                            atlas.remove(&key);
                        }
                        pack_tile(&self.pixels, width as usize, rect, clear, &mut self.upload);
                        let extent = size(DevicePixels(rect.width), DevicePixels(rect.height));
                        let bytes = self.upload.as_slice();
                        let tile = atlas
                            .get_or_insert_with(key, &mut || {
                                Ok(Some((extent, Cow::Borrowed(bytes))))
                            })
                            .map_err(unavailable)?
                            .ok_or_else(|| unavailable("no sprite texture"))?;
                        self.tiles[idx] = Some(tile);
                        stats.tiles_uploaded += 1;
                        stats.upload_bytes += bytes.len();
                        if let Some(start) = upload_start {
                            stats.upload_us += start.elapsed().as_micros();
                        }
                        tile
                    }
                };
                let bounds = Bounds {
                    origin: point(ScaledPixels(x as f32), ScaledPixels(y as f32)),
                    size: size(
                        ScaledPixels(rect.width as f32),
                        ScaledPixels(rect.height as f32),
                    ),
                };
                self.scene.insert_primitive(PolychromeSprite {
                    order: 0,
                    pad: 0,
                    tile,
                    grayscale: false.into(),
                    opacity: 1.,
                    bounds,
                    content_mask: ContentMask { bounds },
                    corner_radii: Default::default(),
                });
                idx += 1;
            }
        }
        let draw_start = trace.then(Instant::now);
        self.scene.finish();
        let background = if clear {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        };
        self.renderer
            .draw(&self.scene, background)
            .map_err(unavailable)?;
        if let Some(start) = draw_start {
            stats.draw_us = start.elapsed().as_micros();
        }
        self.presented = true;
        Ok(stats)
    }
}

fn tile_count((width, height): (u32, u32)) -> usize {
    (width as usize).div_ceil(EDGE) * (height as usize).div_ceil(EDGE)
}

fn tile_key(width: u32, x: i32, y: i32) -> AtlasKey {
    AtlasKey::Image(RenderImageParams {
        image_id: ImageId(y as usize * width as usize + x as usize),
        frame_index: 0,
    })
}

fn tile_damaged(rect: Rect, damage: &[Rect]) -> bool {
    damage.iter().any(|&area| {
        let overlap = cut(rect, area);
        overlap.width > 0 && overlap.height > 0
    })
}

fn pack_tile(pixels: &[u32], stride: usize, rect: Rect, clear: bool, out: &mut Vec<u8>) {
    let width = rect.width as usize;
    let height = rect.height as usize;
    out.resize(width * height * 4, 0);
    let dst = out.as_chunks_mut::<4>().0;
    if !clear {
        for row in 0..height {
            let src_start = (rect.y as usize + row) * stride + rect.x as usize;
            let src_row = &pixels[src_start..src_start + width];
            let dst_row = &mut dst[row * width..(row + 1) * width];
            for (to, &pixel) in dst_row.iter_mut().zip(src_row) {
                debug_assert!(matches!(pixel >> 24, 0 | 255));
                *to = pixel.to_le_bytes();
            }
        }
        return;
    }
    for row in 0..height {
        let src_start = (rect.y as usize + row) * stride + rect.x as usize;
        let src_row = &pixels[src_start..src_start + width];
        let dst_row = &mut dst[row * width..(row + 1) * width];
        for (to, &pixel) in dst_row.iter_mut().zip(src_row) {
            *to = bgra(pixel);
        }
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
    use super::*;

    #[test]
    fn sprites_take_straight_bgra() {
        assert_eq!(bgra(0xff112233), [0x33, 0x22, 0x11, 0xff]);
        assert_eq!(bgra(0x80804020), [64, 128, 255, 128]);
        assert_eq!(bgra(0), [0; 4]);
    }

    #[test]
    fn pack_tile_matches_bgra_for_opaque_and_clear_subrects() {
        let mut pixels = vec![0xff00_0000u32; 6 * 4];
        pixels[1 * 6 + 2] = 0xff11_2233;
        pixels[1 * 6 + 3] = 0;
        pixels[2 * 6 + 2] = 0xff44_5566;
        pixels[2 * 6 + 3] = 0xff77_8899;

        let rect = Rect::new(2, 1, 2, 2);
        let mut out = Vec::new();
        pack_tile(&pixels, 6, rect, false, &mut out);
        assert_eq!(
            out,
            [
                0x33, 0x22, 0x11, 0xff, 0, 0, 0, 0, 0x66, 0x55, 0x44, 0xff, 0x99, 0x88, 0x77, 0xff
            ]
        );

        pixels[2 * 6 + 2] = 0x8080_4020;
        pack_tile(&pixels, 6, rect, true, &mut out);
        assert_eq!(
            out,
            [
                0x33, 0x22, 0x11, 0xff, 0, 0, 0, 0, 64, 128, 255, 128, 0x99, 0x88, 0x77, 0xff
            ]
        );

        // Scratch buffer shrinks to the exact length of a smaller tile.
        pack_tile(&pixels, 6, Rect::new(2, 1, 1, 1), false, &mut out);
        assert_eq!(out, [0x33, 0x22, 0x11, 0xff]);
    }

    #[test]
    fn tile_grid_counts_and_damage_overlap() {
        assert_eq!(tile_count((1, 1)), 1);
        assert_eq!(tile_count((256, 256)), 1);
        assert_eq!(tile_count((257, 256)), 2);
        assert_eq!(tile_count((1280, 800)), 20);

        let tile = Rect::new(256, 0, 256, 256);
        assert!(!tile_damaged(tile, &[]));
        assert!(!tile_damaged(tile, &[Rect::new(0, 0, 256, 256)]));
        assert!(tile_damaged(tile, &[Rect::new(255, 0, 2, 10)]));
        assert!(tile_damaged(
            tile,
            &[Rect::new(0, 0, 10, 10), Rect::new(400, 100, 20, 20)]
        ));
    }
}
