//! Copies the tiles of a scene into the pixels of a window.
#![cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos")),
    allow(dead_code)
)]

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use krate_doc::profile::{Phase, logged};
use krate_doc::tiles::{Frame, Placed, Target, TileCache, blit, blit_clear};
use krate_native_platform::layout::Rect;
use krate_native_renderer::window::Scene;

/// Timing and raster counts for one [`Painter`] draw when tracing is enabled.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct DrawStats {
    pub page_us: u128,
    pub blit_us: u128,
    pub rasters: u64,
    pub patches: u64,
}

/// The tiles of the documents of a window, and what its pixels show.
#[derive(Default)]
pub struct Painter {
    caches: HashMap<u64, TileCache>,
    shown: Option<Shown>,
}

struct Shown {
    size: (u32, u32),
    empty: u32,
    clear: bool,
    parts: Vec<ShownPart>,
}

struct ShownPart {
    key: u64,
    area: Rect,
    frame: Rc<Frame>,
    placed: Vec<Placed>,
}

/// More rectangles than these are drawn as one around them.
const MOST: usize = 12;

impl Painter {
    /// Frees the tiles that the last picture did not show.
    pub fn rest(&mut self) {
        for cache in self.caches.values_mut() {
            cache.rest();
            let _ = cache.take_evicted();
        }
    }

    /// Whether `scene` already matches the last picture drawn at `size`.
    #[cfg_attr(
        not(all(feature = "gpui", windows, target_arch = "x86_64")),
        allow(dead_code)
    )]
    pub fn is_same(&self, scene: &Scene, size: (u32, u32)) -> bool {
        self.shown.as_ref().is_some_and(|shown| {
            shown.size == size
                && shown.empty == scene.empty
                && shown.clear == scene.clear
                && shown.parts.len() == scene.parts.len()
                && shown.parts.iter().zip(&scene.parts).all(|(a, b)| {
                    a.key == b.key && a.area == b.area && Rc::ptr_eq(&a.frame, &b.frame)
                })
        })
    }

    /// Draws a scene into `ARGB` pixels, which are those the last call left
    /// unless they are `lost`. They are opaque but for those of a clear one. The
    /// result is where they changed.
    // The windows of macOS have several buffers in turn.
    #[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
    pub fn draw(
        &mut self,
        scene: &Scene,
        buffer: &mut [u32],
        size: (u32, u32),
        lost: bool,
    ) -> Vec<Rect> {
        self.draw_into(scene, size, lost, |_| buffer)
    }

    /// Like [`Self::draw`], also recording rasterization and blit timings when
    /// `trace` is true.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn draw_traced(
        &mut self,
        scene: &Scene,
        buffer: &mut [u32],
        size: (u32, u32),
        lost: bool,
        trace: bool,
    ) -> (Vec<Rect>, DrawStats) {
        self.draw_into_traced(scene, size, lost, trace, |_| buffer)
    }

    /// The same into pixels that are only needed once it is known where they
    /// change. They are not asked for when nothing does.
    pub fn draw_into<'a>(
        &mut self,
        scene: &Scene,
        size: (u32, u32),
        lost: bool,
        pixels: impl FnOnce(&[Rect]) -> &'a mut [u32],
    ) -> Vec<Rect> {
        self.draw_into_traced(scene, size, lost, false, pixels).0
    }

    fn draw_into_traced<'a>(
        &mut self,
        scene: &Scene,
        size: (u32, u32),
        lost: bool,
        trace: bool,
        pixels: impl FnOnce(&[Rect]) -> &'a mut [u32],
    ) -> (Vec<Rect>, DrawStats) {
        self.caches
            .retain(|key, _| scene.parts.iter().any(|p| p.key == *key));
        let mut before = self.shown.take().filter(|shown| {
            let same = |(a, b): (&ShownPart, &krate_native_renderer::window::Part)| {
                a.key == b.key && a.area == b.area
            };
            !lost
                && shown.size == size
                && shown.empty == scene.empty
                && shown.clear == scene.clear
                && shown.parts.len() == scene.parts.len()
                && shown.parts.iter().zip(&scene.parts).all(same)
        });
        let window = Rect::new(0, 0, size.0.cast_signed(), size.1.cast_signed());
        let mut damage = Vec::new();
        let mut parts = Vec::with_capacity(scene.parts.len());
        let mut stats = DrawStats::default();
        for (n, part) in scene.parts.iter().enumerate() {
            let old = before.as_mut().map(|shown| &mut shown.parts[n]);
            let placed = match old {
                Some(old) if Rc::ptr_eq(&old.frame, &part.frame) => std::mem::take(&mut old.placed),
                old => {
                    let cache = self.caches.entry(part.key).or_default();
                    let before_stats = trace.then(|| cache.stats());
                    let page_start = trace.then(Instant::now);
                    let placed = cache.page(&part.frame);
                    let _ = cache.take_evicted();
                    if let (Some(start), Some(was)) = (page_start, before_stats) {
                        let now = cache.stats();
                        stats.page_us += start.elapsed().as_micros();
                        stats.rasters += now.rasterized.saturating_sub(was.rasterized);
                        stats.patches += now.patched.saturating_sub(was.patched);
                    }
                    if let Some(old) = old {
                        changes(&old.placed, &placed, part.area, &mut damage);
                    }
                    placed
                }
            };
            parts.push(ShownPart {
                key: part.key,
                area: part.area,
                frame: part.frame.clone(),
                placed,
            });
        }
        let damage = if before.is_some() {
            merged(damage, window)
        } else {
            vec![window]
        };

        let buffer = if damage.is_empty() {
            &mut []
        } else {
            pixels(&damage)
        };
        let blit_start = trace.then(Instant::now);
        let _span = logged(Phase::Blit);
        let empty = if scene.clear {
            0
        } else {
            scene.empty | 0xff00_0000
        };
        for rect in &damage {
            // What a clear page does not paint has to be empty again.
            if scene.clear || !parts.iter().any(|p| cut(p.area, *rect) == *rect) {
                for y in rect.y..rect.y + rect.height {
                    let at = (y * window.width + rect.x) as usize;
                    buffer[at..at + rect.width as usize].fill(empty);
                }
            }
            for part in &parts {
                let clip = cut(part.area, *rect);
                let mut to = Target {
                    pixels: buffer,
                    width: size.0,
                    clip: [clip.x, clip.y, clip.x + clip.width, clip.y + clip.height],
                };
                let by = (part.area.x, part.area.y);
                if scene.clear {
                    blit_clear(&mut to, &part.placed, by);
                } else {
                    blit(&mut to, &part.placed, by);
                }
            }
        }
        if let Some(start) = blit_start {
            stats.blit_us = start.elapsed().as_micros();
        }
        self.shown = Some(Shown {
            size,
            empty: scene.empty,
            clear: scene.clear,
            parts,
        });
        (damage, stats)
    }
}

fn cut(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    Rect::new(x, y, (right - x).max(0), (bottom - y).max(0))
}

/// Where the tiles of a part differ from those before.
fn changes(before: &[Placed], now: &[Placed], area: Rect, damage: &mut Vec<Rect>) {
    let same =
        |a: &Placed, b: &Placed| (a.x, a.y, a.alpha, a.tile.key) == (b.x, b.y, b.alpha, b.tile.key);
    let mut part = |p: &Placed, [x0, y0, x1, y1]: [u32; 4]| {
        let (x, y) = (
            p.x + area.x + x0.cast_signed(),
            p.y + area.y + y0.cast_signed(),
        );
        let size = ((x1 - x0).cast_signed(), (y1 - y0).cast_signed());
        damage.push(cut(Rect::new(x, y, size.0, size.1), area));
    };
    // With other tiles in between only those at both ends are compared, so that
    // tiles that come in another order count as changed.
    let ends = before.len() != now.len();
    let start = before.iter().zip(now).take_while(|(a, b)| same(a, b));
    let start = if ends { start.count() } else { 0 };
    let end = before[start..].iter().rev().zip(now[start..].iter().rev());
    let end = if ends {
        end.take_while(|(a, b)| same(a, b)).count()
    } else {
        0
    };
    let (old, new) = (
        &before[start..before.len() - end],
        &now[start..now.len() - end],
    );
    if ends {
        for p in old.iter().chain(new) {
            part(p, [0, 0, p.tile.width, p.tile.height]);
        }
        return;
    }
    for (a, b) in old.iter().zip(new).filter(|(a, b)| !same(a, b)) {
        // A tile that was made from the one it replaces knows what is new in it.
        if (a.x, a.y, a.alpha) == (b.x, b.y, b.alpha)
            && let Some(changed) = b.tile.since(a.tile.key)
        {
            part(b, changed);
            continue;
        }
        for p in [a, b] {
            part(p, [0, 0, p.tile.width, p.tile.height]);
        }
    }
}

/// The rectangles inside the window, neighbours joined, or the one around them
/// when that is not much more.
fn merged(mut damage: Vec<Rect>, window: Rect) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for rect in &mut damage {
        *rect = cut(*rect, window);
    }
    damage.retain(|r| r.width > 0 && r.height > 0);
    damage.sort_unstable_by_key(|r| (r.y, r.height, r.x, r.width));
    damage.dedup();
    for rect in damage {
        match out.last_mut() {
            Some(last)
                if (last.y, last.height) == (rect.y, rect.height)
                    && last.x + last.width >= rect.x =>
            {
                last.width = last.width.max(rect.x + rect.width - last.x);
            }
            _ => out.push(rect),
        }
    }
    // Rows of the same width.
    out.sort_unstable_by_key(|r| (r.x, r.width, r.y));
    out.dedup_by(|next, last| {
        let joins = (last.x, last.width) == (next.x, next.width) && last.y + last.height >= next.y;
        if joins {
            last.height = last.height.max(next.y + next.height - last.y);
        }
        joins
    });
    let size = |r: &Rect| i64::from(r.width) * i64::from(r.height);
    let Some(around) = out.iter().copied().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        let right = (a.x + a.width).max(b.x + b.width);
        let bottom = (a.y + a.height).max(b.y + b.height);
        Rect::new(x, y, right - x, bottom - y)
    }) else {
        return out;
    };
    if out.len() > MOST || out.iter().map(size).sum::<i64>() * 4 >= size(&around) * 3 {
        return vec![around];
    }
    out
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
    fn a_clear_page_keeps_what_it_does_not_paint_empty() {
        let mut options = Options::new("", "a.html");
        options.viewport = (20, 10);
        let html = "<!doctype html><body style='margin:0'>\
<div style='width:5px;height:10px;background:red'></div>\
<div style='position:absolute;left:10px;top:0;width:5px;height:10px;background:rgba(0,0,255,0.5)'></div>";
        let mut doc = Doc::load(html, &options);
        doc.resolve();
        let mut frame = doc.record();
        frame.clear = true;
        let scene = Scene {
            empty: 0x11_1111,
            clear: true,
            parts: vec![Part {
                key: 1,
                area: Rect::new(0, 0, 20, 10),
                frame: Rc::new(frame),
            }],
        };
        let mut pixels = vec![0xdead_beef; 200];
        Painter::default().draw(&scene, &mut pixels, (20, 10), true);
        assert_eq!(pixels[2], 0xffff_0000, "painted");
        assert_eq!(pixels[7], 0, "nothing painted");
        let half = pixels[12];
        assert!((127..=129).contains(&(half >> 24)), "{half:#x}");
        assert_eq!(half & 0x00ff_ff00, 0, "premultiplied blue: {half:#x}");
    }

    #[test]
    fn parts_fill_their_areas_and_nothing_else() {
        let scene = Scene {
            empty: 0x11_1111,
            clear: false,
            parts: vec![
                part(1, "#ff0000", Rect::new(0, 0, 4, 6)),
                // Beyond the edge of the window.
                part(2, "#0000ff", Rect::new(6, 2, 8, 8)),
            ],
        };
        let mut pixels = vec![0; 10 * 6];
        Painter::default().draw(&scene, &mut pixels, (10, 6), true);
        let at = |x: usize, y: usize| pixels[y * 10 + x];
        let empty = 0xff11_1111;
        assert_eq!((at(0, 0), at(3, 5)), (0xffff_0000, 0xffff_0000));
        assert_eq!((at(4, 0), at(5, 5), at(6, 1)), (empty, empty, empty));
        assert_eq!((at(6, 2), at(9, 5)), (0xff00_00ff, 0xff00_00ff));
    }

    #[test]
    fn only_what_changed_is_drawn() {
        let mut options = Options::new("", "a.html");
        options.viewport = (900, 700);
        let html = "<!doctype html><style>body { margin: 0 } i { position: absolute; width: 20px;
            height: 20px } #a { left: 5px; top: 5px; background: red }
            #b { left: 600px; top: 600px; background: rgba(0, 0, 255, .5) }</style><i id=a></i><i id=b></i>";
        let mut doc = Doc::load(html, &options);
        let mut painter = Painter::default();
        let mut pixels = vec![0; 900 * 700];
        let scene = |doc: &mut Doc| {
            doc.resolve();
            Scene {
                empty: 0,
                clear: false,
                parts: vec![Part {
                    key: 1,
                    area: Rect::new(0, 0, 900, 700),
                    frame: Rc::new(doc.record()),
                }],
            }
        };
        let size = (900, 700);
        let first = scene(&mut doc);
        let all = painter.draw(&first, &mut pixels, size, false);
        assert_eq!(all, [Rect::new(0, 0, 900, 700)]);
        assert!(painter.draw(&first, &mut pixels, size, false).is_empty());
        assert!(
            painter
                .draw(&scene(&mut doc), &mut pixels, size, false)
                .is_empty()
        );

        let b = doc.select("#b").expect("b");
        doc.set_attribute(b, "style", "left: 610px");
        let next = scene(&mut doc);
        // Where it was and where it is, in steps of four pixels.
        let changed = painter.draw(&next, &mut pixels, size, false);
        assert_eq!(changed, [Rect::new(600, 600, 32, 20)]);
        let mut whole = vec![0; 900 * 700];
        Painter::default().draw(&next, &mut whole, size, true);
        assert!(pixels == whole);
        assert_eq!(painter.draw(&next, &mut pixels, size, true), all);

        // A colour all over a tile is no part of it.
        let a = doc.select("#a").expect("a");
        doc.set_attribute(a, "style", "width: 200px; height: 200px");
        let changed = painter.draw(&scene(&mut doc), &mut pixels, size, false);
        assert_eq!(changed, [Rect::new(0, 0, 256, 256)]);
    }

    /// macOS shows what is behind a window where this byte is not 255.
    #[test]
    fn what_is_mixed_into_a_page_stays_opaque() {
        let mut options = Options::new("", "a.html");
        options.viewport = (300, 200);
        let html = "<!doctype html><style>body { margin: 0 } p { position: fixed; left: 20px; top: 20px;
            width: 90px; height: 90px; border-radius: 30px; background: rgba(0, 0, 255, .4); opacity: .7 }</style>
            <h1>Some text</h1><p></p>";
        let mut doc = Doc::load(html, &options);
        doc.resolve();
        let scene = Scene {
            empty: 0,
            clear: false,
            parts: vec![Part {
                key: 1,
                area: Rect::new(0, 0, 300, 200),
                frame: Rc::new(doc.record()),
            }],
        };
        let mut pixels = vec![0; 300 * 200];
        Painter::default().draw(&scene, &mut pixels, (300, 200), true);
        assert!(pixels.iter().any(|px| px & 0xff_ffff != 0xff_ffff));
        assert!(pixels.iter().all(|px| px >> 24 == 255));
    }

    #[test]
    fn neighbours_are_one_rectangle() {
        let window = Rect::new(0, 0, 1000, 1000);
        let r = Rect::new;
        let row = vec![r(256, 0, 256, 256), r(0, 0, 256, 256), r(0, 256, 512, 256)];
        assert_eq!(merged(row, window), [r(0, 0, 512, 512)]);
        let apart = vec![r(0, 0, 10, 10), r(990, 990, 20, 20)];
        let cut = [r(0, 0, 10, 10), r(990, 990, 10, 10)];
        assert_eq!(merged(apart, window), cut);
        assert!(merged(vec![r(-20, 0, 20, 20)], window).is_empty());
    }

    #[test]
    fn rest_drains_evicted_tile_keys() {
        let area = Rect::new(0, 0, 16, 16);
        let mut painter = Painter::default();
        let mut pixels = vec![0; 16 * 16];
        let red = Scene {
            empty: 0,
            clear: false,
            parts: vec![part(1, "#ff0000", area)],
        };
        let blue = Scene {
            empty: 0,
            clear: false,
            parts: vec![part(1, "#0000ff", area)],
        };
        painter.draw(&red, &mut pixels, (16, 16), true);
        painter.draw(&blue, &mut pixels, (16, 16), false);
        painter.rest();
        assert!(
            painter
                .caches
                .get_mut(&1)
                .expect("cache")
                .take_evicted()
                .is_empty()
        );
    }

    #[test]
    fn is_same_tracks_frame_identity_and_size() {
        let area = Rect::new(0, 0, 16, 16);
        let mut painter = Painter::default();
        let mut pixels = vec![0; 16 * 16];
        let first = Scene {
            empty: 0,
            clear: false,
            parts: vec![part(1, "#ff0000", area)],
        };
        assert!(!painter.is_same(&first, (16, 16)));
        painter.draw(&first, &mut pixels, (16, 16), true);
        assert!(painter.is_same(&first, (16, 16)));
        assert!(!painter.is_same(&first, (32, 16)));
        let other_empty = Scene {
            empty: 1,
            clear: false,
            parts: vec![Part {
                key: first.parts[0].key,
                area: first.parts[0].area,
                frame: first.parts[0].frame.clone(),
            }],
        };
        assert!(!painter.is_same(&other_empty, (16, 16)));
        let other_frame = Scene {
            empty: 0,
            clear: false,
            parts: vec![part(1, "#ff0000", area)],
        };
        assert!(!painter.is_same(&other_frame, (16, 16)));
    }

    #[test]
    fn draw_traced_counts_rasters_only_when_tracing() {
        let area = Rect::new(0, 0, 16, 16);
        let mut painter = Painter::default();
        let mut pixels = vec![0; 16 * 16];
        let scene = Scene {
            empty: 0,
            clear: false,
            parts: vec![part(1, "#00ff00", area)],
        };
        let (damage, stats) = painter.draw_traced(&scene, &mut pixels, (16, 16), true, true);
        assert_eq!(damage, [area]);
        assert!(stats.rasters > 0);
        let (damage, stats) = painter.draw_traced(&scene, &mut pixels, (16, 16), false, true);
        assert!(damage.is_empty());
        assert_eq!(stats.rasters, 0);
    }
}
