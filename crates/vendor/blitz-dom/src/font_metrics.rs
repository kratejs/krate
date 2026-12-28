use std::sync::{Arc, Mutex};

use crate::stylo_to_parley;
use app_units::Au;
use parley::{FontContext, FontVariation};
use skrifa::MetadataProvider as _;
use skrifa::charmap::Charmap;
use style::properties::style_structs::Font as FontStyles;
use style::{
    device::servo::FontMetricsProvider,
    font_metrics::FontMetrics,
    values::computed::{CSSPixelLength, font::QueryFontMetricsFlags},
};

/// Query fontique for the fonts matching `font_styles` (family list and attributes).
fn query_for_font_styles<'a>(
    font_ctx: &'a mut FontContext,
    font_styles: &'a FontStyles,
) -> parley::fontique::Query<'a> {
    use parley::fontique::Attributes;

    let mut query = font_ctx.collection.to_ask().query(&mut font_ctx.source_cache);
    let families = &font_styles.font_family.families;
    let fallback = stylo_to_parley::fallback_font_family(families);
    query.set_families(
        families
            .iter()
            .map(stylo_to_parley::query_font_family)
            .chain(fallback.map(parley::fontique::QueryFamily::Generic)),
    );
    query.set_attributes(Attributes {
        width: stylo_to_parley::font_width(font_styles.font_width),
        weight: stylo_to_parley::font_weight(font_styles.font_weight),
        style: stylo_to_parley::font_style(font_styles.font_style),
    });
    query
}

/// Krate patch: on macOS the widths of a zero and a space used for CSS
/// sizing are in 16.16 em units. Preserve that precision at tab boundaries,
/// where a single fractional unit can change which stop the text reaches.
#[cfg(target_os = "macos")]
pub(crate) fn css_advance(em_fraction: f32, size: f32) -> f32 {
    (em_fraction * 65536.0).floor() * (size / 65536.0)
}

#[derive(Clone)]
pub(crate) struct BlitzFontMetricsProvider {
    pub(crate) font_ctx: Arc<Mutex<FontContext>>,
}

impl core::fmt::Debug for BlitzFontMetricsProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BlitzFontMetricsProvider")
    }
}

impl FontMetricsProvider for BlitzFontMetricsProvider {
    fn query_font_metrics(
        &self,
        _vertical: bool,
        font_styles: &FontStyles,
        font_size: CSSPixelLength,
        _flags: QueryFontMetricsFlags,
    ) -> FontMetrics {
        use parley::fontique::{Query, QueryFont, QueryStatus};
        use skrifa::instance::{LocationRef, Size};
        use skrifa::metrics::{GlyphMetrics, Metrics};

        // Lock font_ctx. Explicit reborrow required for borrow checker.
        let mut font_ctx = self.font_ctx.lock().unwrap();
        let font_ctx = &mut *font_ctx;

        // Query fontique for the font that matches the font styles
        let mut query = query_for_font_styles(font_ctx, font_styles);
        // let fb_script = crate::swash_convert::script_to_fontique(script);
        // let fb_language = locale.and_then(crate::swash_convert::locale_to_fontique);
        // query.set_fallbacks(fontique::FallbackKey::new(fb_script, fb_language.as_ref()));

        let variations = stylo_to_parley::font_variations(font_styles, font_size.px());
        // let features = self.rcx.features(style.font_features).unwrap_or(&[]);

        // fn name_of(font_ref: &skrifa::FontRef) -> String {
        //     use skrifa::string::StringId;
        //     font_ref
        //         .localized_strings(StringId::POSTSCRIPT_NAME)
        //         .english_or_first()
        //         .unwrap()
        //         .chars()
        //         .collect()
        // }

        fn find_font_for(query: &mut Query, ch: char) -> Option<QueryFont> {
            let mut font = None;
            query.matches_with(|q_font: &QueryFont| {
                use skrifa::MetadataProvider;

                let Ok(font_ref) = skrifa::FontRef::from_index(q_font.blob.as_ref(), q_font.index)
                else {
                    return QueryStatus::Continue;
                };

                let charmap = font_ref.charmap();
                if charmap.map(ch).is_some() {
                    font = Some(q_font.clone());
                    QueryStatus::Stop
                } else {
                    QueryStatus::Continue
                }
            });
            font
        }

        /// Convert the unscaled glyph advance to CSS pixels for `ch` and `ic`.
        fn advance_of(
            query: &mut Query,
            ch: char,
            font_size: f32,
            variations: &[FontVariation],
        ) -> Option<f32> {
            let font = find_font_for(query, ch)?;
            let font_ref = skrifa::FontRef::from_index(font.blob.as_ref(), font.index).ok()?;
            // Krate patch: the instance fontique selected for the requested
            // weight, width and slant (the `wght` axis of a variable font), as
            // the shaper applies it. Without it `ch` was measured on the
            // default instance: 10ch of weight 800 text was too narrow.
            let location = font_ref.axes().location(
                font.synthesis
                    .variation_settings()
                    .iter()
                    .map(|(tag, value)| (skrifa::Tag::from_be_bytes(tag.to_be_bytes()), *value))
                    .chain(
                        variations
                            .iter()
                            .map(|v| (skrifa::Tag::from_be_bytes(v.tag.to_bytes()), v.value)),
                    ),
            );
            let location_ref = LocationRef::from(&location);
            let upem = Metrics::new(&font_ref, Size::unscaled(), location_ref).units_per_em;
            if upem == 0 {
                return None;
            }
            let glyph_metrics = GlyphMetrics::new(&font_ref, Size::unscaled(), location_ref);
            let char_map = Charmap::new(&font_ref);
            let glyph_id = char_map.map(ch)?;
            let advance = glyph_metrics.advance_width(glyph_id)?;
            #[cfg(target_os = "macos")]
            return Some(css_advance(advance / f32::from(upem), font_size));
            #[cfg(not(target_os = "macos"))]
            Some(advance * (font_size / upem as f32))
        }

        fn metrics_of(
            query: &mut Query,
            ch: char,
            font_size: Size,
            variations: &[FontVariation],
        ) -> Option<(f32, Option<f32>, Option<f32>)> {
            let font = find_font_for(query, ch)?;
            let font_ref = skrifa::FontRef::from_index(font.blob.as_ref(), font.index).ok()?;
            // Krate patch: the instance fontique selected for the requested
            // weight, width and slant (the `wght` axis of a variable font), as
            // the shaper applies it. Without it `ch` was measured on the
            // default instance: 10ch of weight 800 text was too narrow.
            let location = font_ref.axes().location(
                font.synthesis
                    .variation_settings()
                    .iter()
                    .map(|(tag, value)| (skrifa::Tag::from_be_bytes(tag.to_be_bytes()), *value))
                    .chain(
                        variations
                            .iter()
                            .map(|v| (skrifa::Tag::from_be_bytes(v.tag.to_bytes()), v.value)),
                    ),
            );
            let location_ref = LocationRef::from(&location);
            let metrics = Metrics::new(&font_ref, font_size, location_ref);
            Some((metrics.ascent, metrics.x_height, metrics.cap_height))
        }

        let zero_advance = advance_of(&mut query, '0', font_size.px(), &variations);
        let ic_advance = advance_of(&mut query, '\u{6C34}', font_size.px(), &variations);
        let (ascent, x_height, cap_height) =
            metrics_of(&mut query, ' ', Size::new(font_size.px()), &variations)
                .unwrap_or((0.0, None, None));

        FontMetrics {
            ascent: CSSPixelLength::new(ascent),
            x_height: x_height.filter(|xh| *xh != 0.0).map(CSSPixelLength::new),
            cap_height: cap_height.map(CSSPixelLength::new),
            zero_advance_measure: zero_advance.map(CSSPixelLength::new),
            ic_width: ic_advance.map(CSSPixelLength::new),
            script_percent_scale_down: None,
            script_script_percent_scale_down: None,
        }
    }

    fn base_size_for_generic(
        &self,
        generic: style::values::computed::font::GenericFontFamily,
    ) -> style::values::computed::Length {
        let size = match generic {
            style::values::computed::font::GenericFontFamily::Monospace => 13.0,
            _ => 16.0,
        };
        style::values::computed::Length::from(Au::from_f32_px(size))
    }
}

/// Krate patch: the metrics of a font that the intrinsic sizes of form
/// controls are made of in Blink, in CSS pixels at the given font size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlFontMetrics {
    /// The average character width a text field is sized with, rounded up when its
    /// fraction is a half or more.
    pub(crate) char_width: f32,
    /// The width reserved for the first character, rounded.
    pub(crate) max_char_width: f32,
    /// The height of a `line-height: normal` line: ascent, descent and line
    /// gap, each rounded.
    pub(crate) line_spacing: f32,
    /// The rounded ascent.
    pub(crate) ascent: f32,
    /// The rounded descent.
    pub(crate) descent: f32,
    /// The width of the widest of the labels passed in, without shaping.
    pub(crate) widest_label: f32,
}

/// Krate patch: see [`ControlFontMetrics`]. The font is the first of the
/// family list that has a space, as in `query_font_metrics`.
pub(crate) fn control_font_metrics(
    font_ctx: &mut FontContext,
    font_styles: &FontStyles,
    font_size: f32,
    labels: &[String],
) -> Option<ControlFontMetrics> {
    use parley::fontique::{QueryFont, QueryStatus};
    use skrifa::instance::{LocationRef, Size};
    use skrifa::metrics::{GlyphMetrics, Metrics};
    use skrifa::raw::TableProvider as _;

    let mut query = query_for_font_styles(font_ctx, font_styles);
    let mut found: Option<QueryFont> = None;
    query.matches_with(|q_font: &QueryFont| {
        let Ok(font_ref) = skrifa::FontRef::from_index(q_font.blob.as_ref(), q_font.index) else {
            return QueryStatus::Continue;
        };
        if font_ref.charmap().map(' ').is_some() {
            found = Some(q_font.clone());
            QueryStatus::Stop
        } else {
            QueryStatus::Continue
        }
    });
    let font = found?;
    let font_ref = skrifa::FontRef::from_index(font.blob.as_ref(), font.index).ok()?;
    let location = font_ref.axes().location(
        font.synthesis
            .variation_settings()
            .iter()
            .map(|(tag, value)| (skrifa::Tag::from_be_bytes(tag.to_be_bytes()), *value)),
    );
    let location_ref = LocationRef::from(&location);
    let metrics = Metrics::new(&font_ref, Size::new(font_size), location_ref);
    let upem = Metrics::new(&font_ref, Size::unscaled(), location_ref).units_per_em;
    if upem == 0 {
        return None;
    }
    let scale = font_size / upem as f32;

    let ascent = metrics.ascent.round();
    #[cfg(target_os = "macos")]
    let ascent = ascent + parley::layout::FontMetrics::mac_extra_ascent(&font_ref, font_size);

    let glyph_advance = |ch: char| {
        let glyph = Charmap::new(&font_ref).map(ch)?;
        GlyphMetrics::new(&font_ref, Size::unscaled(), location_ref).advance_width(glyph)
    };
    let os2_average = || {
        font_ref
            .os2()
            .ok()
            .map(|os2| os2.x_avg_char_width() as f32 * scale)
            .filter(|width| *width > 0.0)
    };
    // Krate patch: Mac controls use the advance of x and the rounded ascent. Keep
    // the OS/2 average for subset fonts that have neither x nor zero.
    #[cfg(target_os = "macos")]
    let average = glyph_advance('x')
        .or_else(|| glyph_advance('0'))
        .map(|advance| advance * ((font_size * 64.0).floor() / 64.0 / upem as f32))
        .or_else(os2_average)?;
    #[cfg(not(target_os = "macos"))]
    let average = os2_average().or_else(|| glyph_advance('0').map(|advance| advance * scale))?;
    let char_width = if average.fract() >= 0.5 {
        average.ceil()
    } else {
        average
    };
    #[cfg(target_os = "macos")]
    let max_char_width = ascent;
    #[cfg(not(target_os = "macos"))]
    let max_char_width = font_ref
        .head()
        .ok()
        .map(|head| ((head.x_max() as f32 - head.x_min() as f32) * scale).round())
        .unwrap_or(0.0);
    let line_spacing =
        ascent + metrics.descent.abs().round() + metrics.leading.round();
    Some(ControlFontMetrics {
        char_width,
        max_char_width,
        line_spacing,
        ascent,
        descent: metrics.descent.abs().round(),
        widest_label: {
            let charmap = Charmap::new(&font_ref);
            let glyphs = GlyphMetrics::new(&font_ref, Size::unscaled(), location_ref);
            labels
                .iter()
                .map(|label| {
                    label
                        .chars()
                        .filter_map(|ch| glyphs.advance_width(charmap.map(ch)?))
                        .sum::<f32>()
                        * scale
                })
                .fold(0.0, f32::max)
        },
    })
}

impl ControlFontMetrics {
    /// The content width of a single-line text field `size` characters wide:
    /// `size` average characters, plus the widest character less one
    /// average one, rounded up to a whole pixel.
    pub(crate) fn text_field_width(&self, size: f32) -> f32 {
        let width = if self.max_char_width > 0.0 {
            self.char_width * (size - 1.0) + self.max_char_width
        } else {
            self.char_width * size
        };
        (width - 0.001).ceil()
    }

    /// The content width of a text area `cols` characters wide, with the
    /// room it keeps for a vertical scrollbar.
    pub(crate) fn text_area_width(&self, cols: f32) -> f32 {
        const SCROLLBAR: f32 = 15.0;
        (cols * self.char_width * 64.0).ceil() / 64.0 + SCROLLBAR
    }
}
