//! Copies the tiles of a scene into the pixels of a window.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::HashMap;

use krate_doc::profile::{Phase, logged};
use krate_doc::tiles::{Coverage, Placed, TileCache};
use krate_native_platform::layout::Rect;
use krate_native_renderer::window::Scene;

/// The tiles of the documents of a window.
#[derive(Default)]
pub struct Painter {
    caches: HashMap<u64, TileCache>,
}

impl Painter {
    /// Draws a scene into `0RGB` pixels.
    pub fn draw(&mut self, scene: &Scene, buffer: &mut [u32], size: (u32, u32)) {
        self.caches
            .retain(|key, _| scene.parts.iter().any(|p| p.key == *key));
        let covered = |r: &Rect| {
            r.x <= 0
                && r.y <= 0
                && r.x + r.width >= size.0.cast_signed()
                && r.y + r.height >= size.1.cast_signed()
        };
        if !scene.parts.iter().any(|p| covered(&p.area)) {
            buffer.fill(scene.empty);
        }
        for part in &scene.parts {
            let cache = self.caches.entry(part.key).or_default();
            let placed = cache.page(&part.frame);
            let _span = logged(Phase::Blit);
            blit(buffer, size, part.area, &placed);
        }
    }
}

/// Opaque tiles as they are, those with alpha over what is there. The tiles are
/// placed from the corner of `area` and cut to it.
fn blit(buffer: &mut [u32], (width, height): (u32, u32), area: Rect, placed: &[Placed]) {
    let (left, top) = (area.x.max(0), area.y.max(0));
    let right = (area.x + area.width).min(width.cast_signed());
    let bottom = (area.y + area.height).min(height.cast_signed());
    // Pixels `x0..x1` of a row of a tile: where they come from and go, and how
    // many there are inside the area.
    let span = |px: i32, py: i32, tile_width: u32, row: i32, x0: i32, x1: i32| {
        let y = py + row;
        let (x0, x1) = ((px + x0).max(left), (px + x1).min(right));
        if y < top || y >= bottom || x1 <= x0 {
            return None;
        }
        let src = ((row as u32 * tile_width + (x0 - px) as u32) * 4) as usize;
        let dst = (y as u32 * width + x0 as u32) as usize;
        Some((src, dst, (x1 - x0) as usize))
    };
    for p in placed {
        let t = &p.tile;
        let (px, py) = (p.x + area.x, p.y + area.y);
        let whole = !p.alpha || t.coverage() == Coverage::Opaque;
        if !whole && t.coverage() == Coverage::Clear {
            continue;
        }
        let rgba = t.pixels();
        if whole {
            for row in 0..t.height as i32 {
                if let Some((src, dst, n)) = span(px, py, t.width, row, 0, t.width as i32) {
                    copy(&mut buffer[dst..dst + n], &rgba[src..src + n * 4]);
                }
            }
            continue;
        }
        for run in t.runs() {
            if run.coverage == Coverage::Clear {
                continue;
            }
            let (row, start, end) = (run.row.into(), run.start.into(), run.end.into());
            let Some((src, dst, n)) = span(px, py, t.width, row, start, end) else {
                continue;
            };
            let (out, src) = (&mut buffer[dst..dst + n], &rgba[src..src + n * 4]);
            if run.coverage == Coverage::Opaque {
                copy(out, src);
            } else {
                over(out, src);
            }
        }
    }
}

/// Written so that it vectorizes.
fn copy(out: &mut [u32], rgba: &[u8]) {
    for (out, px) in out.iter_mut().zip(rgba.as_chunks::<4>().0) {
        let v = u32::from_le_bytes(*px);
        *out = (v & 0xff) << 16 | (v & 0xff00) | ((v >> 16) & 0xff);
    }
}

/// Premultiplied pixels over what is there.
fn over(out: &mut [u32], rgba: &[u8]) {
    for (out, px) in out.iter_mut().zip(rgba.as_chunks::<4>().0) {
        let keep = 255 - u32::from(px[3]);
        let mix = |shift: u32, c: u8| {
            let under = (*out >> shift) & 0xff;
            (u32::from(c) + (under * keep + 127) / 255).min(255) << shift
        };
        *out = mix(16, px[0]) | mix(8, px[1]) | mix(0, px[2]);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use krate_doc::{Doc, Options};
    use krate_native_renderer::window::Part;

    use super::*;

    fn part(key: u64, color: &str, area: Rect) -> Part {
        let mut options = Options::new("", "a.html");
        options.viewport = (area.width.unsigned_abs(), area.height.unsigned_abs());
        let html = format!("<!doctype html><body style='margin:0;background:{color}'>");
        let mut doc = Doc::load(&html, &options);
        doc.resolve();
        Part {
            key,
            area,
            frame: Rc::new(doc.record()),
        }
    }

    #[test]
    fn parts_fill_their_areas_and_nothing_else() {
        let scene = Scene {
            empty: 0x11_1111,
            parts: vec![
                part(1, "#ff0000", Rect::new(0, 0, 4, 6)),
                // Beyond the edge of the window.
                part(2, "#0000ff", Rect::new(6, 2, 8, 8)),
            ],
        };
        let mut pixels = vec![0; 10 * 6];
        Painter::default().draw(&scene, &mut pixels, (10, 6));
        let at = |x: usize, y: usize| pixels[y * 10 + x];
        assert_eq!((at(0, 0), at(3, 5)), (0xff_0000, 0xff_0000));
        assert_eq!(
            (at(4, 0), at(5, 5), at(6, 1)),
            (0x11_1111, 0x11_1111, 0x11_1111)
        );
        assert_eq!((at(6, 2), at(9, 5)), (0x00_00ff, 0x00_00ff));
    }

    #[test]
    fn half_a_color_is_mixed() {
        let mut out = [0x00ff_ffff];
        over(&mut out, &[128, 0, 0, 128]);
        assert_eq!(out, [0x00ff_7f7f]);
    }
}
