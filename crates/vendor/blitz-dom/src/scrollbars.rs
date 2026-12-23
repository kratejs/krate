//! Krate patch: scrollbars as the platform has them. Classic bars are always
//! there and take room in layout; overlay bars show while scrolling and take
//! none. `::-webkit-scrollbar` bars take room on every platform, as in
//! Chromium and WebKitGTK. Sizes of the standard bars are Chromium's.

use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use blitz_traits::node_id::NodeId;
use kurbo::Rect;
use style::properties::ComputedValues;
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc;
use style::shared_lock::StylesheetGuards;
use style::stylist::RuleInclusion;
use style::values::computed::{Overflow, ScrollbarWidth};
use style::values::specified::box_::ScrollbarGutter;
use stylo_taffy::{CopyStyleGetters as _, ScrollbarRoom};
use taffy::AbsoluteAxis;
use web_time::Instant;

use crate::node::{Node, ScrollbarRef};
use crate::stylo::BlitzNode;
use crate::{BaseDocument, local_name};

/// What bars the system gives a page that styles none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarPlatform {
    #[default]
    Overlay,
    Classic,
}

/// Set once a style sheet names a `::-webkit-scrollbar` part.
static WEBKIT_STYLED: AtomicBool = AtomicBool::new(false);

fn webkit_styled() -> bool {
    WEBKIT_STYLED.load(Ordering::Relaxed)
}

/// Style sheet text as Stylo is to read it. It knows no pseudo-class after a
/// pseudo-element, so the hovered parts get names of their own.
pub(crate) fn rewrite_css(css: &str) -> Cow<'_, str> {
    crate::counters::note_css(css);
    if !css.contains("-webkit-scrollbar") {
        return Cow::Borrowed(css);
    }
    WEBKIT_STYLED.store(true, Ordering::Relaxed);
    let mut css = Cow::Borrowed(css);
    for part in ["thumb", "track"] {
        let hover = format!("::-webkit-scrollbar-{part}:hover");
        if css.contains(&hover) {
            let name = format!("::-krate-scrollbar-{part}-hover");
            css = Cow::Owned(css.replace(&hover, &name));
        }
    }
    css
}

/// What a box keeps between layouts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BarState {
    /// `overflow: auto` with more content than fits.
    pub auto_x: bool,
    pub auto_y: bool,
    /// The thicknesses `::-webkit-scrollbar` gives the vertical and the
    /// horizontal bar.
    pub custom: Option<(f32, f32)>,
}

/// What the layout of all nodes reads and writes.
#[derive(Debug, Default)]
pub struct TreeScrollbars {
    classic: AtomicBool,
    /// Scroll containers laid out since the bars were last checked.
    pub(crate) laid_out: Mutex<Vec<NodeId>>,
    /// Text areas, whose text changes without them being laid out.
    text_areas: Mutex<Vec<NodeId>>,
}

impl TreeScrollbars {
    fn platform(&self) -> ScrollbarPlatform {
        if self.classic.load(Ordering::Relaxed) {
            ScrollbarPlatform::Classic
        } else {
            ScrollbarPlatform::Overlay
        }
    }
}

/// The bars of the viewport.
#[derive(Debug, Default)]
pub(crate) struct ViewportBars {
    state: BarState,
    /// The room taken on the right and at the bottom, in CSS px.
    room: (f32, f32),
}

/// A part of a bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbarPart {
    ButtonBack,
    TrackBack,
    Thumb,
    TrackForward,
    ButtonForward,
}

/// Where the parts of one bar are, in CSS px relative to the border box of
/// its scroll container, or to the viewport for the page's bar.
#[derive(Clone, Copy, Debug)]
pub struct ScrollbarGeometry {
    /// Takes room and is drawn always, with a track.
    pub classic: bool,
    pub bar: Rect,
    /// The arrows of a standard classic bar.
    pub buttons: Option<[Rect; 2]>,
    pub track: Rect,
    /// None where there is nothing to scroll.
    pub thumb: Option<Rect>,
    /// The square both bars leave, on the geometry of the vertical one.
    pub corner: Option<Rect>,
}

impl ScrollbarGeometry {
    fn part_at(&self, axis: AbsoluteAxis, x: f64, y: f64) -> Option<ScrollbarPart> {
        let point = kurbo::Point::new(x, y);
        if let Some(thumb) = self.thumb
            && thumb.contains(point)
        {
            return Some(ScrollbarPart::Thumb);
        }
        if !self.classic || !self.bar.contains(point) {
            return None;
        }
        if let Some([back, forward]) = self.buttons {
            if back.contains(point) {
                return Some(ScrollbarPart::ButtonBack);
            }
            if forward.contains(point) {
                return Some(ScrollbarPart::ButtonForward);
            }
        }
        let before = |thumb: Rect| match axis {
            AbsoluteAxis::Vertical => y < thumb.center().y,
            AbsoluteAxis::Horizontal => x < thumb.center().x,
        };
        Some(match self.thumb {
            Some(thumb) if before(thumb) => ScrollbarPart::TrackBack,
            _ => ScrollbarPart::TrackForward,
        })
    }
}

/// A scrollbar under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarHit {
    pub scrollbar: ScrollbarRef,
    pub part: ScrollbarPart,
    pub classic: bool,
}

/// The styles of the parts of a `::-webkit-scrollbar` bar.
#[derive(Default)]
pub struct WebkitLook {
    pub bar: Option<Arc<ComputedValues>>,
    pub track: Option<Arc<ComputedValues>>,
    pub track_hover: Option<Arc<ComputedValues>>,
    pub thumb: Option<Arc<ComputedValues>>,
    pub thumb_hover: Option<Arc<ComputedValues>>,
    pub corner: Option<Arc<ComputedValues>>,
}

/// A press on the track or on an arrow, which repeats while it lasts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollbarPress {
    pub(crate) scrollbar: ScrollbarRef,
    pub(crate) part: ScrollbarPart,
    /// The pointer in the coordinates of the geometry.
    pub(crate) at: (f64, f64),
    pub(crate) next: Instant,
}

// Chromium: how long a press lasts before it repeats, and how often it does.
const REPEAT_DELAY: Duration = Duration::from_millis(250);
const REPEAT_EVERY: Duration = Duration::from_millis(50);
/// What an arrow scrolls by.
const LINE_STEP: f64 = 40.0;

/// One box or the viewport, as far as its bars go.
struct Frame {
    /// Where bars go: the box without its borders.
    port: Rect,
    /// The thickness of each bar, zero for none.
    vertical: f64,
    horizontal: f64,
    left: bool,
    classic: bool,
    custom: bool,
    thin: bool,
    /// The visible length, the scroll range and the offset from its start.
    x: (f64, f64, f64),
    y: (f64, f64, f64),
}

impl Frame {
    fn geometry(&self, axis: AbsoluteAxis) -> Option<ScrollbarGeometry> {
        let vertical = axis == AbsoluteAxis::Vertical;
        let (visible, range, offset) = if vertical { self.y } else { self.x };
        let thickness = if vertical {
            self.vertical
        } else {
            self.horizontal
        };
        if !self.classic {
            return self.overlay(vertical, visible, range, offset);
        }
        if thickness <= 0.0 {
            return None;
        }
        let port = self.port;
        let bar = if vertical {
            let x0 = if self.left {
                port.x0
            } else {
                port.x1 - thickness
            };
            Rect::new(x0, port.y0, x0 + thickness, port.y1 - self.horizontal)
        } else {
            let (left, right) = if self.left {
                (self.vertical, 0.0)
            } else {
                (0.0, self.vertical)
            };
            Rect::new(
                port.x0 + left,
                port.y1 - thickness,
                port.x1 - right,
                port.y1,
            )
        };
        let length = if vertical { bar.height() } else { bar.width() }.max(0.0);
        let button = if self.custom {
            0.0
        } else {
            (thickness * 1.2).round().min(length / 2.0)
        };
        let span = |from: f64, to: f64| {
            if vertical {
                Rect::new(bar.x0, bar.y0 + from, bar.x1, bar.y0 + to)
            } else {
                Rect::new(bar.x0 + from, bar.y0, bar.x0 + to, bar.y1)
            }
        };
        let buttons = (button > 0.0).then(|| [span(0.0, button), span(length - button, length)]);
        let room = length - 2.0 * button;
        let minimum = if self.custom {
            thickness
        } else {
            (thickness * 1.15).round()
        };
        let thumb = (range > 0.5 && room >= minimum).then(|| {
            let len = (room * visible / (visible + range)).round().max(minimum);
            let start = button + (room - len) * (offset / range).clamp(0.0, 1.0);
            let thumb = span(start, start + len);
            if self.custom {
                return thumb;
            }
            let margin = if self.thin { 2.0 } else { 3.0 };
            if vertical {
                thumb.inset((-margin, 0.0))
            } else {
                thumb.inset((0.0, -margin))
            }
        });
        let corner = (vertical && self.horizontal > 0.0)
            .then(|| Rect::new(bar.x0, bar.y1, bar.x1, port.y1));
        Some(ScrollbarGeometry {
            classic: true,
            bar,
            buttons,
            track: span(button, length - button),
            thumb,
            corner,
        })
    }

    /// Chromium's overlay thumb in its interactive state.
    fn overlay(
        &self,
        vertical: bool,
        visible: f64,
        range: f64,
        offset: f64,
    ) -> Option<ScrollbarGeometry> {
        const MARGIN: f64 = 2.0;
        const MIN_LENGTH: f64 = 32.0;
        if range <= 0.5 || (if vertical { self.vertical } else { self.horizontal }) < 0.0 {
            return None;
        }
        let thickness = if self.thin { 6.0 } else { 10.0 };
        let port = self.port;
        let len = (visible * visible / (visible + range))
            .max(MIN_LENGTH)
            .min(visible);
        // A sub-pixel displacement moves the thumb a whole pixel, so that
        // any scroll shows.
        let start = match (offset / range).clamp(0.0, 1.0) * (visible - len) {
            start if start > 0.0 && start < 1.0 => 1.0,
            start => start,
        };
        let (bar, thumb) = if vertical {
            let x1 = port.x1 - MARGIN;
            (
                Rect::new(x1 - thickness, port.y0, x1, port.y1),
                Rect::new(
                    x1 - thickness,
                    port.y0 + start,
                    x1,
                    port.y0 + start + len,
                ),
            )
        } else {
            let y1 = port.y1 - MARGIN;
            (
                Rect::new(port.x0, y1 - thickness, port.x1, y1),
                Rect::new(
                    port.x0 + start,
                    y1 - thickness,
                    port.x0 + start + len,
                    y1,
                ),
            )
        };
        Some(ScrollbarGeometry {
            classic: false,
            bar,
            buttons: None,
            track: bar,
            thumb: Some(thumb),
            corner: None,
        })
    }
}

fn standard_thickness(width: ScrollbarWidth) -> f32 {
    match width {
        ScrollbarWidth::Auto => 15.0,
        ScrollbarWidth::Thin => 10.0,
        ScrollbarWidth::None => 0.0,
    }
}

/// Whether `::-webkit-scrollbar` styles count: Chromium drops them where
/// the standard properties are set.
fn takes_webkit(style: &ComputedValues) -> bool {
    webkit_styled()
        && style.clone_scrollbar_width() == ScrollbarWidth::Auto
        && matches!(
            style.get_inherited_ui().scrollbar_color,
            style::values::generics::ui::ScrollbarColor::Auto
        )
}

/// The thickness of the vertical and horizontal bar of a box, zero where the
/// platform's bar takes no room.
fn thicknesses(
    style: &ComputedValues,
    state: BarState,
    platform: ScrollbarPlatform,
) -> (f32, f32) {
    if let Some(custom) = state.custom {
        return custom;
    }
    match platform {
        ScrollbarPlatform::Overlay => (0.0, 0.0),
        ScrollbarPlatform::Classic => {
            let t = standard_thickness(style.clone_scrollbar_width());
            (t, t)
        }
    }
}

/// The room the bars of a box take in its layout.
fn room(
    style: &ComputedValues,
    (ox, oy): (Overflow, Overflow),
    state: BarState,
    platform: ScrollbarPlatform,
) -> Option<ScrollbarRoom> {
    if !ox.is_scrollable() && !oy.is_scrollable() {
        return None;
    }
    let (vertical, horizontal) = thicknesses(style, state, platform);
    let bar_x = horizontal > 0.0 && (ox == Overflow::Scroll || (ox == Overflow::Auto && state.auto_x));
    let bar_y = vertical > 0.0 && (oy == Overflow::Scroll || (oy == Overflow::Auto && state.auto_y));
    let gutter = *style.get_box().get_scrollbar_gutter();
    let stable = vertical > 0.0 && gutter.intersects(ScrollbarGutter::STABLE);
    let bar_y = bar_y || stable;
    if !bar_x && !bar_y {
        return Some(ScrollbarRoom::default());
    }
    // Taffy has one width for both bars: the thinner, and the rest is extra.
    let width = match (bar_x, bar_y) {
        (true, true) => vertical.min(horizontal),
        (_, true) => vertical,
        _ => horizontal,
    };
    let mut extra = ScrollbarRoom::default().extra;
    let padding = style.get_padding();
    let rtl = style.clone_direction() == style::computed_values::direction::T::Rtl;
    // A percentage cannot take more: such a side gets no extra room.
    let takes = |side: &style::values::computed::NonNegativeLengthPercentage, more: f32| {
        if side.0.to_length().is_some() { more } else { 0.0 }
    };
    let both_edges = stable && gutter.intersects(ScrollbarGutter::BOTH_EDGES);
    if bar_y {
        let second = if both_edges { vertical } else { 0.0 };
        let (left, right) = if rtl {
            (vertical - width, second)
        } else {
            (second, vertical - width)
        };
        extra.left = takes(&padding.padding_left, left);
        extra.right = takes(&padding.padding_right, right);
    }
    if bar_x {
        extra.bottom = takes(&padding.padding_bottom, horizontal - width);
    }
    Some(ScrollbarRoom {
        width,
        horizontal: bar_x,
        vertical: bar_y,
        extra,
    })
}

impl Node {
    /// The scroll range of a text area's text and how far it is scrolled.
    fn text_area_scroll(&self) -> Option<(f64, f64)> {
        let input = self.element_data()?.text_input_data()?;
        if !input.is_multiline {
            return None;
        }
        let layout = self.final_layout();
        let range = input.max_scroll_offset(
            layout.content_box_width(),
            layout.content_box_height(),
        ) as f64;
        Some((range, (input.scroll_offset as f64).min(range)))
    }

    fn is_root_element(&self) -> bool {
        self.parent
            .is_some_and(|parent| self.tree()[parent].parent.is_none())
    }

    /// Whether the node's `overflow` is the viewport's and not its own.
    pub(crate) fn overflow_is_viewports(&self) -> bool {
        if self.is_root_element() {
            return true;
        }
        let Some(parent) = self.parent.map(|p| &self.tree()[p]) else {
            return false;
        };
        self.data
            .downcast_element()
            .is_some_and(|el| el.name.local == local_name!("body"))
            && parent.is_root_element()
            && parent.primary_styles().is_some_and(|style| {
                style.clone_overflow_x() == Overflow::Visible
                    && style.clone_overflow_y() == Overflow::Visible
            })
    }

    /// The room of the bars as `Layout::scrollbar_size` has it.
    pub(crate) fn scrollbar_size(&self) -> taffy::Size<f32> {
        let room = self
            .primary_styles()
            .and_then(|style| self.scrollbar_room(&style))
            .unwrap_or_default();
        taffy::Size {
            width: if room.vertical { room.width } else { 0.0 },
            height: if room.horizontal { room.width } else { 0.0 },
        }
    }

    /// The room of the bars that `Layout::scrollbar_size` does not have:
    /// across and down.
    pub fn extra_scrollbar_room(&self) -> (f32, f32) {
        let room = self
            .primary_styles()
            .and_then(|style| self.scrollbar_room(&style));
        room.map_or((0.0, 0.0), |room| {
            (
                room.extra.left + room.extra.right,
                room.extra.top + room.extra.bottom,
            )
        })
    }

    /// A text area is `overflow: auto`, without computing to it: a computed
    /// value other than `visible` would move its baseline.
    fn is_text_area(&self) -> bool {
        self.data
            .downcast_element()
            .is_some_and(|el| el.name.local == local_name!("textarea"))
    }

    pub(crate) fn scroll_overflow(&self, style: &ComputedValues) -> (Overflow, Overflow) {
        let (x, y) = (style.clone_overflow_x(), style.clone_overflow_y());
        if x == Overflow::Visible && y == Overflow::Visible && self.is_text_area() {
            return (Overflow::Auto, Overflow::Auto);
        }
        (x, y)
    }

    /// Whether the node can have bars of its own.
    pub fn has_scrollbars(&self) -> bool {
        self.primary_styles().is_some_and(|style| {
            let (x, y) = self.scroll_overflow(&style);
            x.is_scrollable() || y.is_scrollable()
        })
    }

    /// The room this node's bars take, for its layout.
    pub(crate) fn scrollbar_room(&self, style: &ComputedValues) -> Option<ScrollbarRoom> {
        let overflow = self.scroll_overflow(style);
        if !overflow.0.is_scrollable() && !overflow.1.is_scrollable() {
            return None;
        }
        if self.overflow_is_viewports() {
            return None;
        }
        room(
            style,
            overflow,
            self.scrollbar_state.get(),
            self.tree().scrollbars.platform(),
        )
    }

    fn bar_frame(&self) -> Option<Frame> {
        let style = self.primary_styles()?;
        let (ox, oy) = self.scroll_overflow(&style);
        if (!ox.is_scrollable() && !oy.is_scrollable()) || self.overflow_is_viewports() {
            return None;
        }
        let state = self.scrollbar_state.get();
        let platform = self.tree().scrollbars.platform();
        let layout = self.final_layout();
        let port = Rect::new(
            layout.border.left as f64,
            layout.border.top as f64,
            (layout.size.width - layout.border.right) as f64,
            (layout.size.height - layout.border.bottom) as f64,
        );
        let classic = platform == ScrollbarPlatform::Classic || state.custom.is_some();
        let room = room(&style, (ox, oy), state, platform);
        let (vertical, horizontal) = thicknesses(&style, state, platform);
        let (vertical, horizontal) = if classic {
            (
                room.filter(|r| r.vertical && (oy == Overflow::Scroll || state.auto_y))
                    .map_or(0.0, |_| vertical),
                room.filter(|r| r.horizontal)
                    .map_or(0.0, |_| horizontal),
            )
        } else {
            // Overlay bars: which exist, not how wide they are.
            let shows = |overflow: Overflow, scrolls: bool| {
                if style.clone_scrollbar_width() == ScrollbarWidth::None
                    || !(overflow == Overflow::Scroll || (overflow == Overflow::Auto && scrolls))
                {
                    -1.0
                } else {
                    0.0
                }
            };
            (
                shows(
                    oy,
                    layout.scroll_height() > 0.5
                        || self.text_area_scroll().is_some_and(|(range, _)| range > 0.5),
                ),
                shows(ox, layout.scroll_width() > 0.5),
            )
        };
        let (min, max) = self.scroll_range();
        let offset = self.scroll_offset();
        // A text area scrolls its text and not boxes.
        let (range_y, offset_y) = self
            .text_area_scroll()
            .unwrap_or((max.y - min.y, offset.y - min.y));
        Some(Frame {
            port,
            vertical: vertical as f64,
            horizontal: horizontal as f64,
            left: style.clone_direction() == style::computed_values::direction::T::Rtl,
            classic,
            custom: state.custom.is_some(),
            thin: style.clone_scrollbar_width() == ScrollbarWidth::Thin,
            x: (
                if classic {
                    self.client_width() as f64
                } else {
                    port.width()
                },
                max.x - min.x,
                offset.x - min.x,
            ),
            y: (
                if classic {
                    self.client_height() as f64
                } else {
                    port.height()
                },
                range_y,
                offset_y,
            ),
        })
    }

    /// Which bar of this node the point, relative to its border box, is on.
    pub(crate) fn scrollbar_at_local(&self, x: f64, y: f64) -> Option<ScrollbarHit> {
        if !cfg!(feature = "scrollbars") {
            return None;
        }
        hit_frame(&self.bar_frame()?, self.id, x, y)
    }
}

fn hit_frame(frame: &Frame, node_id: NodeId, x: f64, y: f64) -> Option<ScrollbarHit> {
    for axis in [AbsoluteAxis::Vertical, AbsoluteAxis::Horizontal] {
        let Some(geometry) = frame.geometry(axis) else {
            continue;
        };
        let corner = geometry.corner.is_some_and(|c| c.contains((x, y)));
        let part = geometry
            .part_at(axis, x, y)
            // The corner is the bar's, not the content's.
            .or(corner.then_some(ScrollbarPart::TrackForward));
        if let Some(part) = part {
            return Some(ScrollbarHit {
                scrollbar: ScrollbarRef { node_id, axis },
                part,
                classic: geometry.classic,
            });
        }
    }
    None
}

impl BaseDocument {
    /// What bars the system has. Changing it lays everything out again.
    pub fn set_scrollbar_platform(&mut self, platform: ScrollbarPlatform) {
        let classic = platform == ScrollbarPlatform::Classic;
        if self.nodes.scrollbars.classic.swap(classic, Ordering::Relaxed) == classic {
            return;
        }
        let ids: Vec<NodeId> = self.nodes.iter().map(|(id, _)| id).collect();
        for id in ids {
            self.nodes[id].invalidate_layout_cache();
        }
        self.resolved_geometry = None;
    }

    pub fn scrollbar_platform(&self) -> ScrollbarPlatform {
        self.nodes.scrollbars.platform()
    }

    /// The room the page's bars take on the right and at the bottom, in CSS px.
    pub fn viewport_bar_room(&self) -> (f32, f32) {
        self.viewport_bars.room
    }

    /// The viewport without the page's bars: the initial containing block,
    /// `documentElement.clientWidth`.
    pub fn viewport_client_size(&self) -> (f64, f64) {
        let viewport = self.viewport();
        let scale = viewport.scale_f64();
        let (right, bottom) = self.viewport_bars.room;
        (
            (viewport.window_size.0 as f64 / scale - right as f64).max(0.0),
            (viewport.window_size.1 as f64 / scale - bottom as f64).max(0.0),
        )
    }

    /// The element whose styles say what the page's bars are.
    fn viewport_overflow(&self) -> Option<(Arc<ComputedValues>, Overflow, Overflow)> {
        let root = self.try_root_element()?;
        let style = root.primary_styles()?.clone();
        let (mut x, mut y) = (style.clone_overflow_x(), style.clone_overflow_y());
        if x == Overflow::Visible && y == Overflow::Visible {
            let body = self
                .find_body_node()
                .and_then(|body| body.primary_styles());
            if let Some(body) = body {
                (x, y) = (body.clone_overflow_x(), body.clone_overflow_y());
            }
        }
        let auto = |o| match o {
            Overflow::Visible => Overflow::Auto,
            Overflow::Clip => Overflow::Hidden,
            o => o,
        };
        Some((style, auto(x), auto(y)))
    }

    fn viewport_frame(&self) -> Option<Frame> {
        let (style, ox, oy) = self.viewport_overflow()?;
        let root = self.try_root_element()?;
        let state = self.viewport_bars.state;
        let platform = self.scrollbar_platform();
        let classic = platform == ScrollbarPlatform::Classic || state.custom.is_some();
        let viewport = self.viewport();
        let scale = viewport.scale_f64();
        let (width, height) = (
            viewport.window_size.0 as f64 / scale,
            viewport.window_size.1 as f64 / scale,
        );
        let (client_w, client_h) = self.viewport_client_size();
        let content = (
            root.final_layout().size.width.max(root.scroll_width()) as f64,
            root.final_layout().size.height.max(root.scroll_height()) as f64,
        );
        let range = (
            (content.0 - client_w).max(0.0),
            (content.1 - client_h).max(0.0),
        );
        let offset = self.viewport_scroll();
        let (vertical, horizontal) = thicknesses(&style, state, platform);
        let shows = |overflow: Overflow, auto: bool, scrolls: bool, thickness: f32| {
            if classic {
                let bar = overflow == Overflow::Scroll || (overflow == Overflow::Auto && auto);
                if bar { thickness as f64 } else { 0.0 }
            } else if style.clone_scrollbar_width() == ScrollbarWidth::None
                || overflow == Overflow::Hidden
                || !scrolls
            {
                -1.0
            } else {
                0.0
            }
        };
        Some(Frame {
            port: Rect::new(0.0, 0.0, width, height),
            vertical: shows(oy, state.auto_y, range.1 > 0.5, vertical),
            horizontal: shows(ox, state.auto_x, range.0 > 0.5, horizontal),
            left: false,
            classic,
            custom: state.custom.is_some(),
            thin: style.clone_scrollbar_width() == ScrollbarWidth::Thin,
            x: (client_w, range.0, offset.x),
            y: (client_h, range.1, offset.y),
        })
    }

    fn is_viewport_bar(&self, node_id: NodeId) -> bool {
        self.try_root_element()
            .is_some_and(|root| root.id == node_id)
    }

    /// Where the parts of a bar are, see [`ScrollbarGeometry`]. The page's
    /// bar goes by the id of the root element.
    pub fn scrollbar_geometry(&self, scrollbar: ScrollbarRef) -> Option<ScrollbarGeometry> {
        self.frame_of(scrollbar.node_id)?.geometry(scrollbar.axis)
    }

    /// The page's bar under a point of the viewport.
    pub(crate) fn viewport_scrollbar_at(&self, x: f64, y: f64) -> Option<ScrollbarHit> {
        if !cfg!(feature = "scrollbars") {
            return None;
        }
        let root = self.try_root_element()?.id;
        hit_frame(&self.viewport_frame()?, root, x, y)
    }

    /// The color scheme a box's bars are drawn in: dark where the box allows
    /// it and the user prefers it, or where it only allows dark.
    pub fn scrollbar_dark(&self, node_id: NodeId) -> bool {
        use style::values::specified::color::ColorSchemeFlags;
        let Some(style) = self.get_node(node_id).and_then(|n| n.primary_styles()) else {
            return false;
        };
        let bits = style.get_inherited_ui().color_scheme.bits;
        let prefers = self.viewport().color_scheme == blitz_traits::shell::ColorScheme::Dark;
        bits.contains(ColorSchemeFlags::DARK)
            && (prefers || !bits.contains(ColorSchemeFlags::LIGHT))
    }

    /// The `::-webkit-scrollbar` styles of a box, if it has any that count.
    pub fn webkit_scrollbar(&self, node_id: NodeId) -> Option<WebkitLook> {
        let node = self.get_node(node_id)?;
        let style = node.primary_styles()?.clone();
        if !takes_webkit(&style) {
            return None;
        }
        let guard = self.guard.read();
        let guards = StylesheetGuards::same(&guard);
        let element = BlitzNode(node);
        let part = |pseudo: PseudoElement| {
            self.stylist.lazily_compute_pseudo_element_style(
                &guards,
                element,
                &pseudo,
                RuleInclusion::All,
                &style,
                true,
                None,
            )
        };
        let look = WebkitLook {
            bar: part(PseudoElement::WebkitScrollbar),
            track: part(PseudoElement::WebkitScrollbarTrack),
            track_hover: part(PseudoElement::WebkitScrollbarTrackHover),
            thumb: part(PseudoElement::WebkitScrollbarThumb),
            thumb_hover: part(PseudoElement::WebkitScrollbarThumbHover),
            corner: part(PseudoElement::WebkitScrollbarCorner),
        };
        (look.bar.is_some() || look.thumb.is_some() || look.track.is_some()).then_some(look)
    }

    /// The thicknesses `::-webkit-scrollbar` asks for.
    fn webkit_thickness(&self, node_id: NodeId) -> Option<(f32, f32)> {
        if !webkit_styled() {
            return None;
        }
        let look = self.webkit_scrollbar(node_id)?;
        let Some(bar) = look.bar else {
            return Some((15.0, 15.0));
        };
        if bar.clone_display().is_none() {
            return Some((0.0, 0.0));
        }
        let position = bar.get_position();
        let px = |size: &style::values::computed::Size| match size {
            style::values::computed::Size::LengthPercentage(value) => value
                .0
                .to_length()
                .map_or(15.0, |length| length.px().max(0.0)),
            _ => 15.0,
        };
        Some((px(&position.width), px(&position.height)))
    }

    /// What the bars of a box should be after the layout it just had. In the
    /// first pass a bar that is not needed goes; later ones only add, so that
    /// content that fits only beside a bar does not make it come and go.
    fn wanted_bars(
        &self,
        state: BarState,
        overflow: (Overflow, Overflow),
        range: (f32, f32),
        room: (f32, f32),
        first: bool,
    ) -> (bool, bool) {
        let want = |overflow: Overflow, had: bool, range: f32, cross: f32| {
            if overflow != Overflow::Auto {
                return false;
            }
            if first {
                // Would it overflow with the other bar gone too?
                range > 0.5 + cross
            } else {
                had || range > 0.5
            }
        };
        (
            want(overflow.0, state.auto_x, range.0, room.0),
            want(overflow.1, state.auto_y, range.1, room.1),
        )
    }

    /// Gives the boxes of the last layout the bars their content calls for.
    /// Returns whether any changed, and layout has to run again.
    pub(crate) fn update_scrollbars(&mut self, pass: usize) -> bool {
        let first = pass == 0;
        let mut ids = std::mem::take(&mut *self.nodes.scrollbars.laid_out.lock().unwrap());
        ids.extend_from_slice(&self.nodes.scrollbars.text_areas.lock().unwrap());
        ids.sort_unstable();
        ids.dedup();
        let platform = self.scrollbar_platform();
        let mut changed = false;
        for id in ids {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            if node.text_area_scroll().is_some() {
                let mut areas = self.nodes.scrollbars.text_areas.lock().unwrap();
                if !areas.contains(&id) {
                    areas.push(id);
                }
            }
            if node.overflow_is_viewports() {
                continue;
            }
            let Some(style) = node.primary_styles().map(|s| s.clone()) else {
                continue;
            };
            let old = node.scrollbar_state.get();
            let mut new = BarState {
                custom: self.webkit_thickness(id),
                ..old
            };
            let (vertical, horizontal) = thicknesses(&style, new, platform);
            if vertical > 0.0 || horizontal > 0.0 {
                let layout = node.final_layout();
                let overflow = node.scroll_overflow(&style);
                let used = room(&style, overflow, old, platform);
                let cross = used.map_or((0.0, 0.0), |r| {
                    (
                        if r.vertical { r.width + r.extra.left + r.extra.right } else { 0.0 },
                        if r.horizontal { r.width + r.extra.bottom } else { 0.0 },
                    )
                });
                (new.auto_x, new.auto_y) = self.wanted_bars(
                    old,
                    overflow,
                    (
                        layout.scroll_width(),
                        node.text_area_scroll()
                            .map_or_else(|| layout.scroll_height(), |(range, _)| range as f32),
                    ),
                    cross,
                    first,
                );
            } else {
                (new.auto_x, new.auto_y) = (false, false);
            }
            if new == old {
                continue;
            }
            node.scrollbar_state.set(new);
            // Room that did not change needs no layout.
            let overflow = node.scroll_overflow(&style);
            if room(&style, overflow, new, platform) != room(&style, overflow, old, platform) {
                let mut at = Some(id);
                while let Some(id) = at {
                    let node = &mut self.nodes[id];
                    node.invalidate_layout_cache();
                    at = node.layout_parent.get().or(node.parent);
                }
                changed = true;
            }
        }
        changed | self.update_viewport_scrollbars(first)
    }

    fn update_viewport_scrollbars(&mut self, first: bool) -> bool {
        let Some((style, ox, oy)) = self.viewport_overflow() else {
            return false;
        };
        let Some(root) = self.try_root_element() else {
            return false;
        };
        let root_id = root.id;
        let platform = self.scrollbar_platform();
        let old = self.viewport_bars.state;
        let mut state = BarState {
            custom: self.webkit_thickness(root_id),
            ..old
        };
        let (vertical, horizontal) = thicknesses(&style, state, platform);
        let (client_w, client_h) = self.viewport_client_size();
        let content = (
            root.final_layout().size.width.max(root.scroll_width()),
            root.final_layout().size.height.max(root.scroll_height()),
        );
        let cross = self.viewport_bars.room;
        (state.auto_x, state.auto_y) = self.wanted_bars(
            old,
            (ox, oy),
            (
                content.0 - client_w as f32,
                content.1 - client_h as f32,
            ),
            cross,
            first,
        );
        let gutter = *style.get_box().get_scrollbar_gutter();
        let bar_y = vertical > 0.0
            && (oy == Overflow::Scroll || state.auto_y || gutter.intersects(ScrollbarGutter::STABLE));
        let bar_x = horizontal > 0.0 && (ox == Overflow::Scroll || state.auto_x);
        let room = (
            if bar_y { vertical } else { 0.0 },
            if bar_x { horizontal } else { 0.0 },
        );
        self.viewport_bars.state = state;
        if room == self.viewport_bars.room {
            return false;
        }
        self.viewport_bars.room = room;
        self.nodes[root_id].invalidate_layout_cache();
        true
    }

    /// Whether a text area's text has grown past it, or shrunk back, since
    /// its bar was decided.
    pub(crate) fn text_area_bars_outdated(&self) -> bool {
        self.nodes.scrollbars.text_areas.lock().unwrap().iter().any(|&id| {
            self.nodes.get(id).is_some_and(|node| {
                let state = node.scrollbar_state.get();
                let classic = self.scrollbar_platform() == ScrollbarPlatform::Classic
                    || state.custom.is_some();
                classic
                    && node
                        .text_area_scroll()
                        .is_some_and(|(range, _)| (range > 0.5) != state.auto_y)
            })
        })
    }

    fn frame_of(&self, node_id: NodeId) -> Option<Frame> {
        if self.is_viewport_bar(node_id) {
            self.viewport_frame()
        } else {
            self.get_node(node_id)?.bar_frame()
        }
    }

    /// Scrolls towards the end by `delta` CSS px. A bar moves its own box
    /// only: nothing is left over for the boxes around it.
    pub(crate) fn scroll_bar_by(&mut self, node_id: NodeId, axis: AbsoluteAxis, delta: f64) -> bool {
        let Some(frame) = self.frame_of(node_id) else {
            return false;
        };
        let (_, range, offset) = match axis {
            AbsoluteAxis::Horizontal => frame.x,
            AbsoluteAxis::Vertical => frame.y,
        };
        let delta = delta.clamp(-offset.max(0.0), (range - offset).max(0.0));
        if delta == 0.0 {
            return false;
        }
        let (dx, dy) = match axis {
            AbsoluteAxis::Horizontal => (-delta, 0.0),
            AbsoluteAxis::Vertical => (0.0, -delta),
        };
        self.scroll_chain_by(Some(node_id), dx, dy)
    }

    /// Content px scrolled per thumb px dragged.
    pub(crate) fn scrollbar_drag_ratio(&self, scrollbar: ScrollbarRef) -> f64 {
        let Some(geometry) = self.scrollbar_geometry(scrollbar) else {
            return 0.0;
        };
        let Some(thumb) = geometry.thumb else {
            return 0.0;
        };
        let Some(frame) = self.frame_of(scrollbar.node_id) else {
            return 0.0;
        };
        let (range, play) = match scrollbar.axis {
            AbsoluteAxis::Horizontal => (frame.x.1, geometry.track.width() - thumb.width()),
            AbsoluteAxis::Vertical => (frame.y.1, geometry.track.height() - thumb.height()),
        };
        if play <= 0.0 { 0.0 } else { range / play }
    }

    /// How far the bar's box is scrolled from its start.
    pub(crate) fn scrollbar_offset(&self, scrollbar: ScrollbarRef) -> f64 {
        self.frame_of(scrollbar.node_id)
            .map_or(0.0, |frame| match scrollbar.axis {
                AbsoluteAxis::Horizontal => frame.x.2,
                AbsoluteAxis::Vertical => frame.y.2,
            })
    }

    /// Whether dragging a thumb far off its bar puts it back where the drag
    /// began, as on Windows.
    pub fn set_scrollbar_snap_back(&mut self, snap: bool) {
        self.snap_back = snap;
    }

    /// Follows the pointer while a thumb is dragged.
    pub(crate) fn drag_scrollbar(
        &mut self,
        drag: &crate::events::ScrollbarDragState,
        x: f32,
        y: f32,
    ) -> bool {
        let scrollbar = drag.scrollbar;
        let Some(geometry) = self.scrollbar_geometry(scrollbar) else {
            return false;
        };
        let horizontal = scrollbar.axis == AbsoluteAxis::Horizontal;
        let at = self.bar_local(scrollbar.node_id, x, y);
        // Chromium's: three thicknesses off the ends, eight off the sides.
        let off = self.snap_back && geometry.classic && {
            let bar = geometry.bar;
            let thickness = if horizontal { bar.height() } else { bar.width() };
            let (along, across) = (3.0 * thickness, 8.0 * thickness);
            let (dx, dy) = if horizontal {
                (along, across)
            } else {
                (across, along)
            };
            !geometry.track.inflate(dx, dy).contains(kurbo::Point::new(at.0, at.1))
        };
        let moved = (if horizontal { x } else { y } - drag.start_pos) as f64;
        let target = if off {
            drag.start_offset
        } else {
            drag.start_offset + moved * self.scrollbar_drag_ratio(scrollbar)
        };
        let delta = target - self.scrollbar_offset(scrollbar);
        self.scroll_bar_by(scrollbar.node_id, scrollbar.axis, delta)
    }

    /// The pointer relative to the border box of a bar's box (or the
    /// viewport), from a point in page coordinates.
    fn bar_local(&self, node_id: NodeId, x: f32, y: f32) -> (f64, f64) {
        if self.is_viewport_bar(node_id) {
            let scroll = self.viewport_scroll();
            return (x as f64 - scroll.x, y as f64 - scroll.y);
        }
        let Some(node) = self.get_node(node_id) else {
            return (0.0, 0.0);
        };
        let at = node.absolute_position(0.0, 0.0);
        ((x - at.x) as f64, (y - at.y) as f64)
    }

    /// One step of a press on a track or an arrow.
    fn step_scrollbar(&mut self, press: &ScrollbarPress) -> bool {
        let ScrollbarRef { node_id, axis } = press.scrollbar;
        let Some(geometry) = self.scrollbar_geometry(press.scrollbar) else {
            return false;
        };
        let visible = match axis {
            AbsoluteAxis::Horizontal => geometry.bar.width(),
            AbsoluteAxis::Vertical => geometry.bar.height(),
        };
        // Chromium's page step.
        let page = (visible * 0.875).max(visible - 40.0);
        let (x, y) = press.at;
        // Paging stops when the thumb is under the pointer.
        let under = geometry.thumb.is_some_and(|t| match axis {
            AbsoluteAxis::Horizontal => x >= t.x0 && x < t.x1,
            AbsoluteAxis::Vertical => y >= t.y0 && y < t.y1,
        });
        let delta = match press.part {
            ScrollbarPart::ButtonBack => -LINE_STEP,
            ScrollbarPart::ButtonForward => LINE_STEP,
            ScrollbarPart::TrackBack if !under => -page,
            ScrollbarPart::TrackForward if !under => page,
            _ => return false,
        };
        self.scroll_bar_by(node_id, axis, delta)
    }

    /// A press of the main button on a bar, at a point in page coordinates.
    /// Returns what the pointer drags from now on.
    pub(crate) fn press_scrollbar(
        &mut self,
        hit: ScrollbarHit,
        x: f32,
        y: f32,
        jump: bool,
    ) -> Option<ScrollbarPress> {
        let ScrollbarRef { node_id, axis } = hit.scrollbar;
        let at = self.bar_local(node_id, x, y);
        let press = ScrollbarPress {
            scrollbar: hit.scrollbar,
            part: hit.part,
            at,
            next: Instant::now() + REPEAT_DELAY,
        };
        if hit.part == ScrollbarPart::Thumb {
            return Some(press);
        }
        // A shift-click brings the thumb to the pointer, which then drags it.
        if jump
            && matches!(hit.part, ScrollbarPart::TrackBack | ScrollbarPart::TrackForward)
            && let Some(thumb) = self.scrollbar_geometry(hit.scrollbar).and_then(|g| g.thumb)
        {
            let off = match axis {
                AbsoluteAxis::Horizontal => at.0 - thumb.center().x,
                AbsoluteAxis::Vertical => at.1 - thumb.center().y,
            };
            let delta = off * self.scrollbar_drag_ratio(hit.scrollbar);
            self.scroll_bar_by(node_id, axis, delta);
            return Some(ScrollbarPress {
                part: ScrollbarPart::Thumb,
                ..press
            });
        }
        self.step_scrollbar(&press);
        Some(press)
    }

    /// Repeats a press that lasts.
    pub(crate) fn advance_scrollbar_press(&mut self) {
        use crate::events::DragMode;
        let DragMode::ScrollbarPress(mut press) = self.drag_mode else {
            return;
        };
        let now = Instant::now();
        if now < press.next {
            return;
        }
        press.next = now + REPEAT_EVERY;
        self.drag_mode = DragMode::ScrollbarPress(press);
        if self.step_scrollbar(&press) {
            self.shell_provider.request_redraw();
        }
    }

    /// Follows the pointer while a bar is pressed.
    pub(crate) fn move_scrollbar_press(&mut self, x: f32, y: f32) {
        use crate::events::DragMode;
        let DragMode::ScrollbarPress(press) = self.drag_mode else {
            return;
        };
        let at = self.bar_local(press.scrollbar.node_id, x, y);
        self.drag_mode = DragMode::ScrollbarPress(ScrollbarPress { at, ..press });
    }
}
