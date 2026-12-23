//! Overlay scrollbar fading and css-scrollbars-1 style accessors for
//! [`Node`]. The geometry is in `crate::scrollbars`.

use blitz_traits::node_id::NodeId;
use stylo_taffy::CopyStyleGetters;
use taffy::AbsoluteAxis;
use web_time::Duration;

use super::Node;

/// How long overlay scrollbars stay fully opaque after their last activity
/// (a scroll, or the pointer leaving the thumb), and how long the fade-out
/// takes. Chromium's overlay values.
pub(crate) const FADE_DELAY: Duration = Duration::from_millis(500);
pub(crate) const FADE_DURATION: Duration = Duration::from_millis(200);

/// Overlay scrollbar opacity as a function of time since the scroll
/// container's last scrollbar activity: fully opaque through the fade
/// delay, then fading linearly to hidden.
pub(crate) fn opacity_at(elapsed: Duration) -> f32 {
    match elapsed.checked_sub(FADE_DELAY) {
        None => 1.0,
        Some(fading) => 1.0 - (fading.as_secs_f32() / FADE_DURATION.as_secs_f32()).min(1.0),
    }
}

/// A specific scrollbar: one axis of one scroll container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarRef {
    pub node_id: NodeId,
    pub axis: AbsoluteAxis,
}

/// The computed value of `scrollbar-width` (css-scrollbars-1).
pub use style::properties::generated::longhands::scrollbar_width::computed_value::T as ScrollbarWidth;

/// The computed value of `scrollbar-color` (css-scrollbars-1), with colors
/// fully resolved (no `currentColor`).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ScrollbarColor {
    #[default]
    Auto,
    Colors {
        thumb: style::color::AbsoluteColor,
        track: style::color::AbsoluteColor,
    },
}

impl Node {
    /// The node's computed `scrollbar-width`.
    pub fn scrollbar_width(&self) -> ScrollbarWidth {
        self.primary_styles()
            .map(|style| style.clone_scrollbar_width())
            .unwrap_or(ScrollbarWidth::Auto)
    }

    /// The node's computed `scrollbar-color`, with colors resolved against
    /// the element's computed `color`.
    pub fn scrollbar_color(&self) -> ScrollbarColor {
        let Some(style) = self.primary_styles() else {
            return ScrollbarColor::Auto;
        };
        let current_color = style.clone_color();
        match style.get_scrollbar_color() {
            style::values::computed::ScrollbarColor::Auto => ScrollbarColor::Auto,
            style::values::computed::ScrollbarColor::Colors { thumb, track } => {
                ScrollbarColor::Colors {
                    thumb: thumb.resolve_to_absolute(&current_color),
                    track: track.resolve_to_absolute(&current_color),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_holds_through_the_fade_delay_then_fades_out() {
        assert_eq!(opacity_at(Duration::ZERO), 1.0);
        assert_eq!(opacity_at(FADE_DELAY), 1.0);
        let mid_fade = opacity_at(FADE_DELAY + FADE_DURATION / 2);
        assert!((mid_fade - 0.5).abs() < 0.01, "got {mid_fade}");
        assert_eq!(opacity_at(FADE_DELAY + FADE_DURATION), 0.0);
        assert_eq!(opacity_at(Duration::from_secs(3600)), 0.0);
    }
}
