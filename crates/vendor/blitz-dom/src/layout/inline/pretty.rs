//! Krate patch: use shaped advances to score possible line breaks.
//! Balance scores all lines in short paragraphs. Pretty keeps earlier
//! lines intact and avoids a short final word on the last four lines.

use parley::{BreakReason, Layout, style::Brush};

const LINES: usize = 6;
const MAX_BREAKS: usize = 64;

/// The end of the previous word and the start after hanging spaces.
#[derive(Clone, Copy, Default)]
struct Boundary {
    end: f32,
    text_end: f32,
    start: f32,
    score_end: f32,
    score_start: f32,
}

#[derive(Clone, Copy)]
struct Plan {
    cost: f32,
    widths: [f32; LINES],
}

pub(super) fn reflow<B: Brush>(
    layout: &mut Layout<B>,
    text: &str,
    width: f32,
    balance: bool,
    joined: Option<&Layout<B>>,
) -> bool {
    let count = layout.len();
    let first = if balance {
        0
    } else {
        // Reshaping every potential break may itself move the last word.
        // Check for a short final line in the original paragraph.
        let last = joined
            .filter(|l| l.len() == count)
            .unwrap_or(layout)
            .get(count - 1)
            .unwrap();
        let Some(tail) = text.get(last.text_range()) else {
            return false;
        };
        let metrics = last.metrics();
        // Compare in layout units, reserving the full measured advance.
        let unit = layout.scale() / 64.0;
        if ((metrics.advance - metrics.hanging_advance) / unit).ceil()
            >= (width / (3.0 * unit)).floor()
            || tail.split_whitespace().count() != 1
        {
            return false;
        }
        count.saturating_sub(4)
    };
    let Some((boundaries, pos)) = candidates(layout, text, first, joined.filter(|_| !balance)) else {
        return false;
    };
    // A three-word paragraph would still leave one word alone.
    if boundaries.len() < 4 {
        return false;
    }
    // Minimize squared unused space on the preceding lines, retaining
    // the original line count. Only balance scores the final line.
    let end = boundaries.len() - 1;
    let tolerance = layout.scale() / 64.0;
    let mut best = vec![None; end + 1];
    best[0] = Some(Plan {
        cost: 0.0,
        widths: [0.0; LINES],
    });
    for i in 0..count - first - 1 {
        // Descending order lets us reuse the previous row of scores.
        for j in (0..=end).rev() {
            best[j] = None;
            for k in (0..j).rev() {
                let text_width = boundaries[j].score_end - boundaries[k].score_start;
                // Neither the original score nor the temporary glyphs may
                // overrun the measure. The final break may restore a glyph.
                let trial_width = boundaries[j].text_end - boundaries[k].start;
                if text_width.max(trial_width) > width + tolerance {
                    break;
                }
                let Some(mut plan) = best[k] else { continue };
                // Scoring can fit a closing edge past the measure. Keep the
                // greedy layout if that would reduce the number of lines.
                if i + 2 < count - first && pos.score_end - boundaries[j].score_start <= width + tolerance
                {
                    return false;
                }
                plan.cost += (width - text_width).powi(2);
                if best[j].is_none_or(|prev| plan.cost < prev.cost) {
                    plan.widths[i] = boundaries[j].end - boundaries[k].start;
                    best[j] = Some(plan);
                }
            }
        }
    }
    // A lone final word is preferable to a large hole on a preceding
    // line. Chromium's measured penalties are 50,000 squared CSS pixels
    // for pretty, and 10,000 when also balancing the final line.
    let mut chosen: Option<Plan> = None;
    // A split adds an opportunity inside the last word. The best final
    // line can now begin more than one boundary before the last break.
    let earliest = if balance || joined.is_some() { 0 } else { end - 1 };
    for j in (earliest..=end).rev() {
        let final_width = pos.score_end - boundaries[j].score_start;
        if final_width.max(pos.text_end - boundaries[j].start) > width + tolerance {
            break;
        }
        let Some(mut plan) = best[j] else {
            continue;
        };
        if j == end {
            plan.cost += if balance { 10_000.0 } else { 50_000.0 } * layout.scale().powi(2);
        }
        if balance {
            plan.cost += (width - final_width).powi(2);
        }
        if chosen.is_none_or(|prev| plan.cost < prev.cost) {
            plan.widths[count - first - 1] = (pos.end - boundaries[j].start).max(width);
            chosen = Some(plan);
        }
    }
    let Some(plan) = chosen else { return false };
    let mut breaker = layout.break_lines();
    // A closing edge can overhang the measure. Reserve room only while
    // breaking. The caller aligns the lines against the original width.
    breaker
        .state_mut()
        .set_layout_max_advance(plan.widths.iter().copied().fold(width, f32::max));
    for i in 0..=count {
        let limit = if (first..count).contains(&i) {
            plan.widths[i - first]
        } else {
            width
        };
        breaker.state_mut().set_line_max_advance(limit);
        if breaker.break_next().is_none() {
            break;
        }
    }
    breaker.finish();
    if layout.len() != count
        || layout
            .lines()
            .any(|l| l.break_reason() == BreakReason::Emergency)
    {
        layout.break_all_lines(Some(width));
        return false;
    }
    true
}

// A closing inline edge contributes to the width reserved for the box and
// to the start of the next word. Like a trailing space, it contributes no
// text to the score for a break at this position. Atomic boxes still count.
fn candidates<B: Brush>(
    layout: &Layout<B>,
    text: &str,
    first: usize,
    joined: Option<&Layout<B>>,
) -> Option<(Vec<Boundary>, Boundary)> {
    // A trial shapes punctuation separately at each possible break. Score
    // intact spans with their original advances. Inside a ligature, measure
    // the prefix as drawn, but the next candidate from the glyph origin.
    // Keep the actual trial advances for the line breaker below.
    let mut ligatures = Vec::new();
    if let Some(original) = joined {
        for line in original.lines() {
            for run in line.runs() {
                for c in run.clusters() {
                    if c.is_ligature_start() {
                        ligatures.push((c.text_range(), c.advance()));
                    } else if c.is_ligature_continuation() {
                        let (range, advance) = ligatures.last_mut()?;
                        if range.end != c.text_range().start {
                            return None;
                        }
                        range.end = c.text_range().end;
                        *advance += c.advance();
                    }
                }
            }
        }
    }
    // Only punctuation may have been reshaped by reshape_at_break.
    ligatures.retain(|(span, _)| {
        text.get(span.clone()).is_some_and(|s| s.as_bytes().iter().all(u8::is_ascii_punctuation))
    });
    let mut next = ligatures.into_iter().peekable();
    let mut delta = 0.0;
    let mut partial = 0.0;
    let mut boundaries = vec![Boundary::default()];
    let mut pos = Boundary::default();
    let unit = layout.scale() / 64.0;
    let mut style = None;
    let has_boxes = layout.inline_boxes().len() != 0;
    let mut edges = layout
        .inline_boxes()
        .filter(|b| super::strut::decode_box_id(b.id).1.is_some())
        .peekable();
    for line in layout.lines().skip(first) {
        if line.metrics().indent != 0.0 {
            return None;
        }
        for run in line.runs() {
            if run.is_rtl() {
                return None;
            }
            for cluster in run.clusters() {
                let range = cluster.text_range();
                let content = text.get(range.clone())?;
                // Match the space Parley reserves for completed spans. If
                // we use raw glyph advances the chosen line can wrap early.
                if content != "\u{fffc}" && content != super::strut::JOINER_STR {
                    if style.is_some_and(|prev| prev != cluster.style_index()) {
                        pos.start = (pos.start / unit).next_down().ceil() * unit;
                    }
                    style = Some(cluster.style_index());
                }
                if content == "\t" {
                    // Its advance depends on the chosen line.
                    return None;
                }
                if pos.end > 0.0 && cluster.is_wrap_opportunity() {
                    if boundaries.len() == MAX_BREAKS {
                        return None;
                    }
                    boundaries.push(Boundary {
                        score_end: pos.text_end + delta,
                        score_start: pos.start + delta - partial,
                        ..pos
                    });
                }
                while next.peek().is_some_and(|(span, _)| span.end <= range.start) {
                    next.next();
                }
                if let Some((span, advance)) = next.peek()
                    && span.start <= range.start
                {
                    partial += cluster.advance();
                    if span.end == range.end {
                        delta += *advance - partial;
                        partial = 0.0;
                    }
                }
                let is_edge = if content == "\u{fffc}" {
                    let index = range.start;
                    while edges.peek().is_some_and(|e| e.index < index) {
                        edges.next();
                    }
                    edges.peek().is_some_and(|e| e.index == index)
                } else {
                    false
                };
                pos.start += if has_boxes && content != "\u{fffc}" {
                    run.fit_advance(cluster.advance())
                } else {
                    cluster.advance()
                };
                if content != " " {
                    pos.end = pos.start;
                    if !is_edge && content != super::strut::JOINER_STR {
                        pos.text_end = pos.start;
                    }
                }
            }
        }
    }
    pos.score_end = pos.text_end + delta;
    Some((boundaries, pos))
}
