//! Preserve usvg's shaped positions and fonts for simple labels. Flattening
//! these to outlines bypasses the native glyph masks used by HTML text.
use anyrender::{AntiAliasing, Glyph, PaintScene, Scene};
use anyrender_svg::usvg::{self, fontdb};
use kurbo::{Affine, Vec2};
use peniko::{Color, Fill, FontData};
use skrifa::raw::TableProvider;
use std::{
    cell::RefCell,
    sync::{Arc, Weak},
};

// Keep stable font IDs for the native mask cache. A weak database key
// distinguishes identical fontdb IDs from separate font collections.
thread_local! {
    static FACES: RefCell<Vec<Face>> = const { RefCell::new(Vec::new()) };
}
const MAX_BYTES: usize = 8 << 20;
const MAX_FACES: usize = 16;

struct Face {
    used: bool,
    db: Weak<fontdb::Database>,
    id: fontdb::ID,
    data: FontData,
    units: f32,
}

fn font(db: &Arc<fontdb::Database>, id: fontdb::ID) -> Option<(FontData, f32)> {
    FACES.with_borrow_mut(|faces| {
        if let Some(f) = faces
            .iter_mut()
            .find(|f| f.id == id && f.db.as_ptr() == Arc::as_ptr(db))
        {
            f.used = true;
            return Some((f.data.clone(), f.units));
        }
        db.with_face_data(id, |bytes, index| {
            let face = skrifa::FontRef::from_index(bytes, index).ok()?;
            if bytes.len() > MAX_BYTES
                || [b"COLR", b"CBDT", b"sbix", b"SVG ", b"fvar"]
                    .iter()
                    .any(|tag| face.table_data(skrifa::Tag::new(tag)).is_some())
            {
                return None;
            }
            // Never evict a face used by this recording. Alternating fonts
            // would otherwise copy the same file once per span.
            let full = |faces: &[Face]| {
                faces.len() >= MAX_FACES
                    || bytes.len() + faces.iter().map(|f| f.data.data.len()).sum::<usize>()
                        > MAX_BYTES
            };
            if full(faces) {
                faces.retain(|f| f.used);
                if full(faces) {
                    return None;
                }
            }
            let units = face.head().ok()?.units_per_em() as f32;
            let data = FontData::new(bytes.to_vec().into(), index);
            faces.push(Face {
                used: true,
                db: Arc::downgrade(db),
                id,
                data: data.clone(),
                units,
            });
            Some((data, units))
        })?
    })
}

// Stage the entire SVG before submitting anything. Mixed graphics, effects
// and unsupported text styles must fall back together in document order.
pub(super) fn record(tree: &usvg::Tree, transform: Affine) -> Option<Scene> {
    FACES.with_borrow_mut(|faces| {
        for f in faces {
            f.used = false;
        }
    });
    let mut scene = Scene::new();
    group(&mut scene, tree.fontdb(), tree.root(), transform)?;
    Some(scene)
}

fn group(
    scene: &mut Scene,
    db: &Arc<fontdb::Database>,
    group_node: &usvg::Group,
    transform: Affine,
) -> Option<()> {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    if group_node.should_isolate() || b != 0. || c != 0. || a != d || a <= 0. {
        return None;
    }
    for node in group_node.children() {
        match node {
            usvg::Node::Group(g) => {
                let t = g.transform();
                group(
                    scene,
                    db,
                    g,
                    transform * Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from)),
                )?;
            }
            usvg::Node::Text(t)
                if t.rendering_mode() == usvg::TextRendering::OptimizeLegibility
                    && t.writing_mode() == usvg::WritingMode::LeftToRight =>
            {
                for span in t.layouted() {
                    if !span.visible
                        || span.stroke.is_some()
                        || span.underline.is_some()
                        || span.overline.is_some()
                        || span.line_through.is_some()
                    {
                        return None;
                    }
                    let fill = span.fill.as_ref()?;
                    let usvg::Paint::Color(color) = fill.paint() else {
                        return None;
                    };
                    if fill.opacity().get() != 1. || fill.rule() != usvg::FillRule::NonZero {
                        return None;
                    }
                    let color = Color::from_rgb8(color.red, color.green, color.blue);
                    let size = span.font_size.get();
                    if size * a as f32 > 192. {
                        return None;
                    }
                    let glyphs = &span.positioned_glyphs;
                    let id = glyphs.first()?.font;
                    let (data, units) = font(db, id)?;
                    if !glyphs.iter().all(|g| {
                        let t = g.transform();
                        g.font == id
                            && t.sx == size / units
                            && t.sy == t.sx
                            && t.kx == 0.
                            && t.ky == 0.
                    }) {
                        return None;
                    }
                    scene.draw_glyphs(
                        &data,
                        size,
                        true,
                        &[],
                        Vec2::ZERO,
                        Fill::NonZero,
                        &anyrender::Paint::from(color),
                        1.,
                        transform,
                        None,
                        glyphs.iter().map(|g| {
                            let t = g.transform();
                            Glyph {
                                id: g.id.0,
                                x: t.tx,
                                y: t.ty,
                            }
                        }),
                        AntiAliasing::Enabled,
                    );
                }
            }
            _ => return None,
        }
    }
    Some(())
}
