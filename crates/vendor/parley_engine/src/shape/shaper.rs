// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shaping of text.

use alloc::vec::Vec;
use harfrust::ShapeOptions as HarfShapeOptions;
use linebender_resource_handle::{Blob, FontData};
use parlance::{FontFeature, FontVariation, Language};

use crate::{
    Analysis, CharInfo, ShapedText,
    itemize::{Item, Segment, TextRange},
    lru_cache::LruCache,
    shape::{CharCluster, cache},
};

/// Shaping options for one item.
///
/// These are styling options relevant for shaping. They're styling, in that they're not derived
/// from the underlying text. When you [shape the text][`Shaper::shape_text`], you should split the
/// text into [`Item`]s at the points where these options change.
#[derive(Debug)]
pub struct ShapeOptions<'a> {
    /// The font size to shape the item with.
    ///
    /// This is a number of device/physical points, i.e. the logical font size
    /// multiplied by any active scale factor.
    pub font_size: f32,
    /// The logical font size in points (CSS pixels), i.e. ignoring any scale factor.
    ///
    /// Used by size-dependent shaping, such as the AAT `trak` table's tracking.
    pub point_size: f32,
    /// The language to shape the item with.
    pub language: Option<Language>,
    /// The font features to shape the item with.
    ///
    /// If there are font features with duplicate [tags][`FontFeature::tag`], later values override
    /// earlier values.
    pub features: &'a [FontFeature],
    /// The font variations that are constant over an item.
    pub variations: &'a [FontVariation],
}

/// The font instance to shape an item with.
#[derive(Clone, Debug, PartialEq)]
pub struct FontInstance {
    /// The font.
    pub font: FontData,
    /// Font synthesis suggestions.
    // TODO: Synthesis carries more than we need, and ties us to `fontique`. We can likely change
    // this to opaque user data.
    pub synthesis: fontique::Synthesis,
}

impl FontInstance {
    /// Borrow this font instance.
    #[inline]
    pub fn as_ref(&self) -> FontInstanceRef<'_> {
        FontInstanceRef {
            data: &self.font.data,
            index: self.font.index,
            synthesis: &self.synthesis,
        }
    }
}

/// A borrowed [`FontInstance`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontInstanceRef<'a> {
    /// Blob containing the content of the font file.
    pub data: &'a Blob<u8>,
    /// Index of the font in a collection, or 0 for a single font.
    pub index: u32,
    /// Font synthesis suggestions.
    pub synthesis: &'a fontique::Synthesis,
}

impl From<FontInstanceRef<'_>> for FontInstance {
    #[inline]
    fn from(font: FontInstanceRef<'_>) -> Self {
        Self {
            font: FontData {
                data: font.data.clone(),
                index: font.index,
            },
            synthesis: *font.synthesis,
        }
    }
}

/// Reusable scratch to shape text using [`Self::shape_text`].
pub struct Shaper {
    shape_data_cache: LruCache<cache::ShapeDataKey, harfrust::Font>,
    shape_instance_cache: LruCache<cache::ShapeInstanceId, harfrust::Font>,
    shape_plan_cache: LruCache<cache::ShapePlanId, harfrust::ShapePlan>,
    buffer: harfrust::Buffer,
    features: Vec<harfrust::Feature>,
    char_cluster: CharCluster,
}

impl Default for Shaper {
    fn default() -> Self {
        const MAX_ENTRIES: usize = 16;
        Self {
            shape_data_cache: LruCache::new(MAX_ENTRIES),
            shape_instance_cache: LruCache::new(MAX_ENTRIES),
            shape_plan_cache: LruCache::new(MAX_ENTRIES),
            buffer: harfrust::Buffer::new(),
            features: Vec::new(),
            char_cluster: CharCluster::default(),
        }
    }
}

impl core::fmt::Debug for Shaper {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Shaper").finish_non_exhaustive()
    }
}

impl Shaper {
    /// Shape text into glyphs, overwriting `shaped_text`.
    ///
    /// The `text` passed in must be the same as used for producing `analysis`.
    ///
    /// This uses the items returned by `items`, and further itemizes the text into
    /// individually-shapeable segments of constant bidi level and script. `items` should be used to
    /// split on properties like shaping-relevant style changes (e.g., font size) or properties like
    /// language.
    ///
    /// `char_style_indices` holds per-character style indices; these are copied onto
    /// [`Character`][super::Character`] and [`ShapedCluster`][super::ShapedCluster]. A shaped
    /// cluster's style index is that of its logically first constituent character.
    ///
    /// Characters that don't have a particular script have their script resolved based on
    /// surrounding context (see [`Segment::script`]).
    ///
    /// Each segment is then broken into runs of maximal sequences of character clusters for which
    /// `select_font` returns the same font.
    ///
    /// If `produce_safe_to_concat_flags` is `true`, shaping records which shaped clusters are [safe
    /// to concatenate before](super::ShapedCluster::is_safe_to_concat_before), and
    /// [`ShapedText::has_safe_to_concat_flags`] will be `true`. These flags can be used to perform
    /// bounded reshapes with the result remaining fully correct, but producing them increases
    /// shaping time under some fonts. Note that a font examining a neighboring character clears the
    /// flag, even if the resulting glyph or kerning was unaffected. For fonts like Roboto, that can
    /// result in entire lines needing reshaping. Reshaping from the nearest
    /// [`ShapedCluster::is_safe_to_break_before`](super::ShapedCluster::is_safe_to_break_before)
    /// cluster can be much cheaper, and almost always gives the same result.
    ///
    /// # Panics
    ///
    /// Panics if `items` does not cover the entire source text, or the font returned by
    /// `select_font` is malformed.
    pub fn shape_text<'options>(
        &mut self,
        text: &str,
        analysis: &Analysis,
        // TODO: rename to something like `user_data` (s.t. we don't assume it's a style per se).
        char_style_indices: &[u16],
        items: impl IntoIterator<Item = Item<'options>>,
        mut select_font: impl FontSelector,
        produce_safe_to_concat_flags: bool,
        shaped_text: &mut ShapedText,
    ) {
        shaped_text.clear();
        shaped_text.has_safe_to_concat_flags = produce_safe_to_concat_flags;
        shaped_text.reserve(text.len());

        let char_count = analysis.char_info().len();
        debug_assert_eq!(
            char_style_indices.len(),
            char_count,
            "The number of character style indices must be equal to the character count"
        );

        let mut previous_item_end = 0;
        let mut itemizer = analysis.itemize(text);

        for item in items {
            assert!(
                item.char_end > previous_item_end,
                "item ends must be strictly increasing"
            );
            assert!(
                item.char_end as usize <= char_count,
                "items must not span past the text"
            );

            let mut is_item_start = true;
            loop {
                let segment = itemizer
                    .next(
                        #[inline(always)]
                        |text_range| text_range.char_range.end == item.char_end as usize,
                    )
                    .expect("A segment must be yielded, given items tile the full text exactly");

                if shape_segment(
                    self,
                    text,
                    &segment,
                    is_item_start,
                    &item.options,
                    &mut select_font,
                    analysis.char_info(),
                    char_style_indices,
                    shaped_text,
                )
                .is_err()
                {
                    // Abort on error. This happens iff `FontSelector::select_font` failed to return a
                    // font. By aborting we ensure `ShapedText` covers the source text contiguously (as
                    // we need a font to construct `ShapedRun`).
                    return;
                };

                debug_assert!(
                    segment.range.char_range.end <= item.char_end as usize,
                    "Segments must not span past the item."
                );
                if segment.range.char_range.end == item.char_end as usize {
                    break;
                }
                is_item_start = false;
            }

            previous_item_end = item.char_end;
        }

        assert_eq!(
            previous_item_end as usize, char_count,
            "`items` does not cover the entire source text"
        );
        debug_assert_eq!(
            shaped_text.characters().len(),
            char_count,
            "All characters must have been processed"
        );
    }
}

/// Shape one segment.
///
/// `is_item_start` is `true` iff the segment is the first of its [`Item`].
///
/// Returns `Err(())` if shaping should be aborted, which happens iff [`FontSelector::select_font`]
/// returned `None`.
fn shape_segment(
    scx: &mut Shaper,
    text: &str,
    segment: &Segment,
    is_item_start: bool,
    options: &ShapeOptions<'_>,
    select_font: &mut impl FontSelector,
    char_info: &[CharInfo],
    char_style_indices: &[u16],
    shaped_text: &mut ShapedText,
) -> Result<(), ()> {
    select_font.begin_segment(segment, options);

    let text_range = &segment.range.byte_range;
    let char_range = &segment.range.char_range;

    let segment_text = &text[text_range.clone()];

    // Only process current segment
    let segment_char_info = &char_info[char_range.start..char_range.end];
    let segment_char_style_indices = &char_style_indices[char_range.start..char_range.end];

    if segment_text.is_empty() {
        return Ok(()); // No clusters
    }

    let char_cluster = &mut scx.char_cluster;

    // Shaping inputs that are constant over the segment.
    let direction = if segment.bidi_level.is_rtl() {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    };
    let hb_script = script_to_harfrust(segment.script);
    let language = options
        .language
        .as_ref()
        .and_then(|lang| lang.as_str().parse::<harfrust::Language>().ok());
    scx.features.clear();
    scx.features.extend(options.features.iter().map(|feature| {
        harfrust::Feature::new(
            harfrust::Tag::new(&feature.tag.to_bytes()),
            feature.value as u32,
            ..,
        )
    }));

    let caps_scale = select_font.small_caps_scale(segment_char_style_indices[0], options.point_size);

    // Shape a run of the segment with a single font, appending it to `shaped_text`.
    let mut shape_run = |font: &FontInstance, range: TextRange, small: bool| {
        let ratio = if small { caps_scale.unwrap_or(1.) } else { 1. };
        // Create harfrust font instance
        let base_font = scx.shape_data_cache.entry(
            cache::ShapeDataKey::new(font.font.data.id(), font.font.index),
            || {
                let (data, _) = font.font.data.clone().into_raw_parts();
                // TODO: How do we want to handle errors like this?
                harfrust::Font::new(data, font.font.index).unwrap()
            },
        );
        let instance = scx.shape_instance_cache.entry(
            cache::ShapeInstanceKey::new(
                font.font.data.id(),
                font.font.index,
                &font.synthesis,
                Some(options.variations),
            ),
            || {
                base_font
                    .instance_builder()
                    .variations(variations_iter(&font.synthesis, options.variations))
                    .build()
            },
        );

        let shaper_plan = scx.shape_plan_cache.entry(
            cache::ShapePlanKey::new(
                font.font.data.id(),
                font.font.index,
                direction,
                hb_script,
                language.clone(),
                &scx.features,
                instance.normalized_coords(),
            ),
            || {
                harfrust::ShapePlan::new(
                    instance,
                    direction,
                    Some(hb_script),
                    language.as_ref(),
                    &scx.features,
                )
            },
        );

        // Prepare harfrust buffer
        let buffer = &mut scx.buffer;
        buffer.clear();
        buffer.set_cluster_level(harfrust::ClusterLevel::MonotoneCharacters);
        buffer.set_flags(if shaped_text.has_safe_to_concat_flags {
            harfrust::BufferFlags::PRODUCE_UNSAFE_TO_CONCAT
        } else {
            harfrust::BufferFlags::empty()
        });

        // Use the entire run text including newlines.
        let run_text = &text[range.byte_range.clone()];
        buffer.reserve(run_text.len());
        #[expect(clippy::cast_possible_truncation, reason = "Deferred")]
        for (i, ch) in run_text.chars().enumerate() {
            // Ensure that each cluster's index matches the index into `infos`. This is required
            // for efficient cluster lookup within `data.rs`.
            //
            // In other words, instead of using `buffer.push_str`, which iterates `run_text`
            // with `char_indices`, push each char individually via `.chars` with a cluster index
            // that matches its `infos` counterpart. This allows us to lookup `infos` via cluster
            // index in `data.rs`.
            // Krate patch: give a preserved tab an invisible space glyph.
            // Keep the tab in the input for selection, wrapping and tab stops.
            // Keep original byte offsets and grapheme boundaries for carets and
            // selection, including mappings that expand to multiple glyphs.
            if small && ch.is_lowercase() {
                if ch == 'i' && options.language.as_ref().is_some_and(|l| {
                    matches!(l.as_str().split('-').next(), Some("tr" | "az"))
                }) {
                    buffer.push('İ'.into(), i as u32);
                } else {
                    for upper in ch.to_uppercase() {
                        buffer.push(upper.into(), i as u32);
                    }
                }
                continue;
            }
            let glyph_char = if ch == '\t' { ' ' } else { ch };
            buffer.push(glyph_char.into(), i as u32);
        }

        buffer.set_pre_context(&text[..range.byte_range.start]);
        buffer.set_post_context(&text[range.byte_range.end..]);
        buffer.set_direction(direction);
        buffer.set_script(Some(hb_script));
        buffer.set_language(language.clone());

        // Krate patch: an integral design-unit advance loses the fractional
        // deltas of a variable face. Preserve six fractional bits until
        // conversion to CSS pixels. Apple tracking tables, on the other
        // hand, apply the tracking adjustment in whole design units.
        let shaper = harfrust::ShaperFont::new(instance);
        #[cfg(target_os = "macos")]
        let fractional = {
            use skrifa::raw::TableProvider as _;
            instance.normalized_coords().iter().any(|v| v.to_bits() != 0)
                && instance.tables().trak().is_err()
        };
        #[cfg(not(target_os = "macos"))]
        let fractional = false;
        let scale = if fractional { 64 } else { 1 };
        let shaper = if fractional {
            shaper.with_scale(i32::from(instance.units_per_em()) * scale)
        } else {
            shaper
        };
        harfrust::shape(
            &shaper,
            buffer,
            HarfShapeOptions::new()
                .plan(Some(shaper_plan))
                .features(&scx.features)
                .point_size(Some(options.point_size * ratio)),
        )
        .expect("buffer direction and script match the shape plan");

        shaped_text.push_run(
            text,
            range,
            segment,
            is_item_start,
            options,
            char_info,
            char_style_indices,
            font,
            buffer,
            scale as f32,
            options.font_size * ratio,
            instance.normalized_coords(),
        );
    };

    // This is the run being accumulated, i.e., consecutive graphemes for which `select_font`
    // returns the same font, or a single inline object.
    let mut run: Option<(FontInstance, TextRange)> = None;
    let mut run_is_inline_object = false;
    let caps = caps_scale.is_some()
        && matches!(&segment.script.to_bytes(), b"Latn" | b"Grek" | b"Cyrl");
    let all_caps = caps && options.features.iter().any(|f| {
        f.tag.to_bytes() == *b"c2sc" && f.value != 0
    });
    let mut synthesize = false;
    let mut run_small = false;
    let mut run_uppercase = false;

    // The segment's characters with their analysis data and style indices.
    let mut chars = segment_text
        .chars()
        .zip(segment_char_info)
        .zip(segment_char_style_indices)
        .map(|((ch, &info), &style_index)| (ch, info, style_index));

    // The lengths of the segment's graphemes in characters.
    let grapheme_lengths = segment_char_info
        .chunk_by(|_, info| !info.is_grapheme_start())
        .map(<[_]>::len);

    // The end of the previous grapheme.
    let mut byte_end = text_range.start;
    let mut char_end = char_range.start;

    for grapheme_length in grapheme_lengths {
        let (byte_start, char_start) = (byte_end, char_end);
        char_cluster.fill(chars.by_ref().take(grapheme_length), &mut byte_end);
        char_end += grapheme_length;
        let grapheme = TextRange {
            byte_range: byte_start..byte_end,
            char_range: char_start..char_end,
        };

        // An object is shaped as a run of its own, to ensure it becomes its own shaped cluster. It
        // doesn't need a font of its own, so it takes the current run's.
        let is_inline_object = char_info[char_start].is_inline_object();
        if is_inline_object && let Some((run_font, run_range)) = run.take() {
            shape_run(&run_font, run_range, run_small);
            run_small = false;
            run = Some((run_font, grapheme));
            run_is_inline_object = true;
            continue;
        }

        let font = select_font
            .select_font(segment, options, char_cluster)
            .ok_or(())?;

        let same_font = run.as_ref().is_some_and(|(f, _)| f.as_ref() == font);
        if caps && !same_font {
            synthesize = !has_small_caps(font);
        }
        let uppercase = synthesize
            && !is_inline_object
            && text[byte_start..byte_end].starts_with(char::is_lowercase);
        let small = uppercase || (synthesize && all_caps && !is_inline_object);
        if let Some((_, run_range)) = &mut run
            && same_font
            && run_small == small
            && run_uppercase == uppercase
            && !run_is_inline_object
        {
            run_range.byte_range.end = byte_end;
            run_range.char_range.end = char_end;
        } else {
            if let Some((run_font, run_range)) = run.take() {
                shape_run(&run_font, run_range, run_small);
            }
            run = Some((font.into(), grapheme));
            run_small = small;
            run_uppercase = uppercase;
            run_is_inline_object = is_inline_object;
        }
    }
    if let Some((run_font, run_range)) = run {
        shape_run(&run_font, run_range, run_small);
    }

    Ok(())
}

#[inline]
fn variations_iter<'a>(
    synthesis: &'a fontique::Synthesis,
    item: &'a [FontVariation],
) -> impl Iterator<Item = harfrust::font::Variation> + 'a {
    synthesis
        .variation_settings()
        .iter()
        .map(|(tag, value)| harfrust::font::Variation {
            tag: *tag,
            value: *value,
        })
        .chain(item.iter().map(|variation| harfrust::font::Variation {
            tag: harfrust::Tag::new(&variation.tag.to_bytes()),
            value: variation.value,
        }))
}

pub(crate) fn script_to_harfrust(script: fontique::Script) -> harfrust::Script {
    harfrust::Script::from_iso15924_tag(harfrust::Tag::new(&script.to_bytes()))
        .unwrap_or(harfrust::Script::UNKNOWN)
}

// Prefer a face's designed capitals to scaled uppercase glyphs.
fn has_small_caps(font: FontInstanceRef<'_>) -> bool {
    use skrifa::raw::TableProvider as _;
    let Ok(face) = skrifa::FontRef::from_index(font.data.as_ref(), font.index) else {
        return false;
    };
    let Ok(features) = face.gsub().and_then(|g| g.feature_list()) else {
        return false;
    };
    features
        .feature_records()
        .iter()
        .any(|record| record.feature_tag().to_be_bytes() == *b"smcp")
}

/// Implements font selection for shaping.
pub trait FontSelector {
    /// Scale for synthetic capitals, or None to disable synthesis.
    fn small_caps_scale(&self, _style: u16, _size: f32) -> Option<f32> {
        None
    }

    /// Called when a new segment starts.
    ///
    /// This can be useful to inspect, e.g., the segment's script.
    fn begin_segment(&mut self, segment: &Segment, options: &ShapeOptions<'_>) {
        let _ = (segment, options);
    }

    /// Called once per character cluster within the current segment.
    ///
    /// A character cluster will usually be a grapheme, though if text direction or script changes
    /// mid-grapheme, it will be split over segments.
    ///
    /// Shaping is aborted if this returns `None`; [`ShapedText`] then contains a partial result.
    fn select_font(
        &mut self,
        segment: &Segment,
        options: &ShapeOptions<'_>,
        cluster: &mut CharCluster,
    ) -> Option<FontInstanceRef<'_>>;
}
