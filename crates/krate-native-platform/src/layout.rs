//! How the views of a window share its space: a tree of splits.
//!
//! The tree is generic over the name of a view, because pages use ids and the
//! platform its own references. All arithmetic is here, so that systems
//! without a split widget of their own only place rectangles.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The deepest nesting of splits.
pub const MAX_DEPTH: usize = 16;

/// How the halves of a split sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// Side by side.
    #[default]
    Horizontal,
    /// One above the other.
    Vertical,
}

/// A pane that shows one view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pane<V> {
    pub view: V,
    #[serde(default)]
    pub min_width: i32,
    #[serde(default)]
    pub min_height: i32,
    /// A fixed size along the split the pane is a half of. It keeps that size
    /// when the window changes, and the split has no divider.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub width: i32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: i32,
}

fn is_zero(n: &i32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Split<V> {
    #[serde(rename = "direction")]
    pub axis: Axis,
    /// The share of the first half; 0 means one half.
    pub ratio: f64,
    /// The left or upper half.
    pub first: Layout<V>,
    pub second: Layout<V>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, try_from = "Either<V>")]
#[serde(bound(deserialize = "V: Deserialize<'de>"))]
pub enum Layout<V> {
    Split(Box<Split<V>>),
    Pane(Pane<V>),
}

/// The keys of both forms. An untagged enum would do, but it reads no numbers
/// where a crate of the same program turns on `arbitrary_precision` of
/// `serde_json`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(bound(deserialize = "V: Deserialize<'de>"))]
struct Either<V> {
    view: Option<V>,
    #[serde(default)]
    min_width: i32,
    #[serde(default)]
    min_height: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
    #[serde(default)]
    direction: Axis,
    #[serde(default)]
    ratio: f64,
    first: Option<Box<Layout<V>>>,
    second: Option<Box<Layout<V>>>,
}

impl<V> TryFrom<Either<V>> for Layout<V> {
    type Error = &'static str;

    fn try_from(e: Either<V>) -> Result<Self, Self::Error> {
        match (e.view, e.first, e.second) {
            (_, Some(first), Some(second)) => Ok(Self::Split(Box::new(Split {
                axis: e.direction,
                ratio: e.ratio,
                first: *first,
                second: *second,
            }))),
            (Some(view), None, None) => Ok(Self::Pane(Pane {
                view,
                min_width: e.min_width,
                min_height: e.min_height,
                width: e.width,
                height: e.height,
            })),
            _ => Err("a layout has a view, or a first and a second half"),
        }
    }
}

/// Where a new view goes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Placement {
    pub axis: Axis,
    /// Puts the new view on the left or above.
    pub before: bool,
    /// The share of the new view; 0 means one half.
    pub share: f64,
    pub min_width: i32,
    pub min_height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// A divider the user can drag. The path leads to its split: `0` goes into
/// the first half, `1` into the second, and the root is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divider {
    pub path: String,
    pub axis: Axis,
    pub rect: Rect,
    /// The size of the first half.
    pub first: i32,
}

/// A layout in pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrangement<V> {
    pub panes: Vec<(V, Rect)>,
    pub dividers: Vec<Divider>,
}

impl<V> Arrangement<V> {
    /// The divider at a point. `slop` widens thin ones so that they are easy
    /// to grab.
    pub fn divider_at(&self, x: i32, y: i32, slop: i32) -> Option<&Divider> {
        self.dividers.iter().find(|d| {
            let r = d.rect;
            Rect::new(
                r.x - slop,
                r.y - slop,
                r.width + 2 * slop,
                r.height + 2 * slop,
            )
            .contains(x, y)
        })
    }
}

type Res<T> = Result<T, String>;

fn round(f: f64) -> i32 {
    // The sizes of a window are far below the limits of either type.
    f.round() as i32
}

/// Divides `total` between two halves with a divider in between. The minimum
/// sizes hold while there is room; without it they set the proportion.
pub(crate) fn divide(
    total: i32,
    divider: i32,
    ratio: f64,
    min_first: i32,
    min_second: i32,
) -> (i32, i32) {
    let room = total - divider;
    if room <= 0 {
        return (0, 0);
    }
    let first = if min_first + min_second <= room {
        round(ratio * f64::from(room)).clamp(min_first, room - min_second)
    } else {
        round(f64::from(room) * f64::from(min_first) / f64::from(min_first + min_second))
    };
    let first = first.clamp(0, room);
    (first, room - first)
}

impl<V> Pane<V> {
    pub fn new(view: V) -> Self {
        Self {
            view,
            min_width: 0,
            min_height: 0,
            width: 0,
            height: 0,
        }
    }

    fn fixed(&self, axis: Axis) -> i32 {
        match axis {
            Axis::Horizontal => self.width,
            Axis::Vertical => self.height,
        }
    }
}

/// Which half of a split has a fixed size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixed {
    First(i32),
    Second(i32),
}

impl<V> Split<V> {
    pub fn fixed_half(&self) -> Option<Fixed> {
        let size = |half: &Layout<V>| match half {
            Layout::Pane(p) => Some(p.fixed(self.axis)).filter(|s| *s > 0),
            Layout::Split(_) => None,
        };
        size(&self.first)
            .map(Fixed::First)
            .or_else(|| size(&self.second).map(Fixed::Second))
    }

    pub fn effective_ratio(&self) -> f64 {
        if self.ratio > 0.0 && self.ratio < 1.0 {
            self.ratio
        } else {
            0.5
        }
    }

    /// The halves and, unless one is fixed, the divider.
    fn rects(&self, r: Rect, divider: i32) -> (Rect, Rect, Option<Rect>) {
        let across = self.axis == Axis::Horizontal;
        let total = if across { r.width } else { r.height };
        let (first, second, gap) = match self.fixed_half() {
            Some(Fixed::First(size)) => {
                let size = size.clamp(0, total.max(0));
                (size, total - size, None)
            }
            Some(Fixed::Second(size)) => {
                let size = size.clamp(0, total.max(0));
                (total - size, size, None)
            }
            None => {
                let (a, b) = (self.first.min_size(divider), self.second.min_size(divider));
                let (a, b) = if across { (a.0, b.0) } else { (a.1, b.1) };
                let (first, second) = divide(total, divider, self.effective_ratio(), a, b);
                (first, second, Some(divider))
            }
        };
        let part = |start: i32, size: i32| {
            if across {
                Rect::new(r.x + start, r.y, size, r.height)
            } else {
                Rect::new(r.x, r.y + start, r.width, size)
            }
        };
        (
            part(0, first),
            part(first + gap.unwrap_or(0), second),
            gap.map(|g| part(first, g.min(total))),
        )
    }
}

impl<V> Layout<V> {
    pub fn pane(view: V) -> Self {
        Self::Pane(Pane::new(view))
    }

    pub fn split(axis: Axis, ratio: f64, first: Self, second: Self) -> Self {
        Self::Split(Box::new(Split {
            axis,
            ratio,
            first,
            second,
        }))
    }

    /// The panes, first halves before second ones.
    pub fn panes(&self) -> Vec<&Pane<V>> {
        match self {
            Self::Pane(p) => vec![p],
            Self::Split(s) => {
                let mut out = s.first.panes();
                out.extend(s.second.panes());
                out
            }
        }
    }

    /// The same tree with other names for the views.
    pub fn map<W, E>(self, name: &mut impl FnMut(V) -> Result<W, E>) -> Result<Layout<W>, E> {
        Ok(match self {
            Self::Pane(p) => Layout::Pane(Pane {
                view: name(p.view)?,
                min_width: p.min_width,
                min_height: p.min_height,
                width: p.width,
                height: p.height,
            }),
            Self::Split(s) => {
                Layout::split(s.axis, s.ratio, s.first.map(name)?, s.second.map(name)?)
            }
        })
    }

    fn depth(&self) -> usize {
        match self {
            Self::Pane(_) => 0,
            Self::Split(s) => 1 + s.first.depth().max(s.second.depth()),
        }
    }

    /// The smallest width and height the tree fits into.
    pub fn min_size(&self, divider: i32) -> (i32, i32) {
        match self {
            Self::Pane(p) => (p.min_width.max(p.width), p.min_height.max(p.height)),
            Self::Split(s) => {
                let (a, b) = (s.first.min_size(divider), s.second.min_size(divider));
                let divider = if s.fixed_half().is_some() { 0 } else { divider };
                match s.axis {
                    Axis::Horizontal => (a.0 + divider + b.0, a.1.max(b.1)),
                    Axis::Vertical => (a.0.max(b.0), a.1 + divider + b.1),
                }
            }
        }
    }

    fn at(&mut self, path: &str) -> Option<&mut Split<V>> {
        let mut node = self;
        for step in path.chars() {
            let Self::Split(s) = node else { return None };
            node = match step {
                '0' => &mut s.first,
                '1' => &mut s.second,
                _ => return None,
            };
        }
        match node {
            Self::Split(s) => Some(s),
            Self::Pane(_) => None,
        }
    }

    /// Sets the ratio of a split, as a divider of the system reports it.
    pub fn set_ratio(&mut self, path: &str, ratio: f64) -> Res<()> {
        let split = self
            .at(path)
            .ok_or_else(|| format!("layout: no split at {path:?}"))?;
        if !(ratio > 0.0 && ratio < 1.0) {
            return Err(format!("layout: ratio {ratio} must be between 0 and 1"));
        }
        split.ratio = ratio;
        Ok(())
    }

    /// Moves the divider at `path` to a pointer position (x for halves side by
    /// side, y otherwise). Both halves keep their minimum sizes.
    pub fn drag(&mut self, bounds: Rect, divider: i32, path: &str, to: i32) -> Res<()> {
        let mut region = bounds;
        let mut node = &*self;
        for step in path.chars() {
            let Self::Split(s) = node else { break };
            let (first, second, _) = s.rects(region, divider);
            (node, region) = if step == '0' {
                (&s.first, first)
            } else {
                (&s.second, second)
            };
        }
        let split = self
            .at(path)
            .ok_or_else(|| format!("layout: no split at {path:?}"))?;
        if split.fixed_half().is_some() {
            return Err(format!(
                "layout: the split at {path:?} has a fixed half and no divider"
            ));
        }
        let (a, b) = (
            split.first.min_size(divider),
            split.second.min_size(divider),
        );
        let (start, total, min_first, min_second) = match split.axis {
            Axis::Horizontal => (region.x, region.width, a.0, b.0),
            Axis::Vertical => (region.y, region.height, a.1, b.1),
        };
        let room = total - divider;
        if room > 0 && min_first + min_second <= room {
            let first = (to - start - divider / 2).clamp(min_first, room - min_second);
            // At an edge the ratio stays just inside its range: 0 and 1 are
            // no shares, and 0 would mean one half.
            split.ratio = (f64::from(first) / f64::from(room)).clamp(1e-6, 1.0 - 1e-6);
        }
        Ok(())
    }

    /// Makes every ratio the one that is seen, where a minimum size overruled
    /// it.
    pub fn settle(&mut self, bounds: Rect, divider: i32) {
        let Self::Split(s) = self else { return };
        let (first, second, gap) = s.rects(bounds, divider);
        let (a, b) = match s.axis {
            Axis::Horizontal => (first.width, second.width),
            Axis::Vertical => (first.height, second.height),
        };
        if gap.is_some() && a > 0 && b > 0 {
            s.ratio = f64::from(a) / f64::from(a + b);
        }
        s.first.settle(first, divider);
        s.second.settle(second, divider);
    }

    /// Forgets fixed sizes that a changed neighbourhood made meaningless.
    fn drop_stray_sizes(&mut self, parent: Option<Axis>) {
        match self {
            Self::Pane(p) => {
                if parent != Some(Axis::Horizontal) {
                    p.width = 0;
                }
                if parent != Some(Axis::Vertical) {
                    p.height = 0;
                }
            }
            Self::Split(s) => {
                s.first.drop_stray_sizes(Some(s.axis));
                s.second.drop_stray_sizes(Some(s.axis));
                if let (Some(Fixed::First(_)), Self::Pane(p)) = (s.fixed_half(), &mut s.second) {
                    match s.axis {
                        Axis::Horizontal => p.width = 0,
                        Axis::Vertical => p.height = 0,
                    }
                }
            }
        }
    }
}

impl<V: Clone + PartialEq + fmt::Display> Layout<V> {
    /// Checks that the tree makes sense and shows every one of `views` once.
    pub fn validate(&self, views: &[V]) -> Res<()> {
        if self.depth() > MAX_DEPTH {
            return Err(format!("layout: deeper than {MAX_DEPTH} splits"));
        }
        self.validate_sizes(None)?;
        let shown: Vec<&V> = self.panes().into_iter().map(|p| &p.view).collect();
        for (i, v) in shown.iter().enumerate() {
            if !views.contains(v) {
                return Err(format!("layout: view {v} is not in this window"));
            }
            if shown[..i].contains(v) {
                return Err(format!("layout: view {v} appears twice"));
            }
        }
        match views.iter().find(|v| !shown.contains(v)) {
            Some(v) => Err(format!("layout: view {v} is missing from the layout")),
            None => Ok(()),
        }
    }

    fn validate_sizes(&self, parent: Option<Axis>) -> Res<()> {
        match self {
            Self::Pane(p) => {
                if p.min_width < 0 || p.min_height < 0 || p.width < 0 || p.height < 0 {
                    return Err("layout: a pane has a negative size".into());
                }
                let stray = |what: &str, split: &str| {
                    Err(format!(
                        "layout: {what} fixes a pane's size in a {split} split; view {} is not a half of one",
                        p.view
                    ))
                };
                if p.width > 0 && parent != Some(Axis::Horizontal) {
                    return stray("width", "horizontal");
                }
                if p.height > 0 && parent != Some(Axis::Vertical) {
                    return stray("height", "vertical");
                }
                Ok(())
            }
            Self::Split(s) => {
                if !(0.0..1.0).contains(&s.ratio) {
                    return Err(format!("layout: ratio {} must be between 0 and 1", s.ratio));
                }
                if let (Layout::Pane(a), Layout::Pane(b)) = (&s.first, &s.second)
                    && a.fixed(s.axis) > 0
                    && b.fixed(s.axis) > 0
                {
                    return Err("layout: only one half of a split can have a fixed size".into());
                }
                s.first.validate_sizes(Some(s.axis))?;
                s.second.validate_sizes(Some(s.axis))
            }
        }
    }

    /// Places every pane inside `bounds`.
    pub fn arrange(&self, bounds: Rect, divider: i32) -> Arrangement<V> {
        let mut out = Arrangement {
            panes: Vec::new(),
            dividers: Vec::new(),
        };
        self.place(bounds, divider, String::new(), &mut out);
        out
    }

    fn place(&self, r: Rect, divider: i32, path: String, out: &mut Arrangement<V>) {
        match self {
            Self::Pane(p) => out.panes.push((p.view.clone(), r)),
            Self::Split(s) => {
                let (first, second, gap) = s.rects(r, divider);
                s.first.place(first, divider, format!("{path}0"), out);
                s.second.place(second, divider, format!("{path}1"), out);
                if let Some(rect) = gap {
                    out.dividers.push(Divider {
                        path,
                        axis: s.axis,
                        rect,
                        first: match s.axis {
                            Axis::Horizontal => first.width,
                            Axis::Vertical => first.height,
                        },
                    });
                }
            }
        }
    }

    /// The tree with `view` next to `beside`.
    pub fn with_view(&self, beside: &V, view: V, at: Placement) -> Res<Self> {
        if !(0.0..1.0).contains(&at.share) {
            return Err(format!(
                "layout: share {} must be between 0 and 1",
                at.share
            ));
        }
        let mut fresh = Some(Self::Pane(Pane {
            min_width: at.min_width,
            min_height: at.min_height,
            ..Pane::new(view)
        }));
        let share = if at.share == 0.0 { 0.5 } else { at.share };
        let mut out = self.clone().insert(beside, &mut fresh, at, share);
        if fresh.is_some() {
            return Err(format!("layout: view {beside} is not in the layout"));
        }
        if out.depth() > MAX_DEPTH {
            return Err(format!("layout: deeper than {MAX_DEPTH} splits"));
        }
        out.drop_stray_sizes(None);
        Ok(out)
    }

    fn insert(self, beside: &V, fresh: &mut Option<Self>, at: Placement, share: f64) -> Self {
        match self {
            Self::Pane(p) if p.view == *beside => match fresh.take() {
                Some(new) if at.before => Self::split(at.axis, share, new, Self::Pane(p)),
                Some(new) => Self::split(at.axis, 1.0 - share, Self::Pane(p), new),
                None => Self::Pane(p),
            },
            Self::Pane(p) => Self::Pane(p),
            Self::Split(s) => Self::split(
                s.axis,
                s.ratio,
                s.first.insert(beside, fresh, at, share),
                s.second.insert(beside, fresh, at, share),
            ),
        }
    }

    /// The tree without `view`; its sibling takes the space.
    pub fn without_view(&self, view: &V) -> Res<Self> {
        if !self.panes().iter().any(|p| p.view == *view) {
            return Err(format!("layout: view {view} is not in the layout"));
        }
        let mut out = self
            .clone()
            .prune(view)
            .ok_or("layout: cannot remove the only view")?;
        out.drop_stray_sizes(None);
        Ok(out)
    }

    fn prune(self, view: &V) -> Option<Self> {
        match self {
            Self::Pane(p) => (p.view != *view).then_some(Self::Pane(p)),
            Self::Split(s) => match (s.first.prune(view), s.second.prune(view)) {
                (Some(a), Some(b)) => Some(Self::split(s.axis, s.ratio, a, b)),
                (a, b) => a.or(b),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Axis::{Horizontal, Vertical};

    type L = Layout<u32>;

    fn sized(view: u32, width: i32, height: i32) -> L {
        Layout::Pane(Pane {
            width,
            height,
            ..Pane::new(view)
        })
    }

    /// A 40 px title bar over a sidebar and the content.
    fn title_bar() -> L {
        let side = Layout::Pane(Pane {
            min_width: 100,
            ..Pane::new(2)
        });
        L::split(
            Vertical,
            0.0,
            sized(1, 0, 40),
            L::split(Horizontal, 0.25, side, L::pane(3)),
        )
    }

    #[test]
    fn a_split_shares_the_space_beside_its_divider() {
        let a = L::split(Horizontal, 0.25, L::pane(1), L::pane(2))
            .arrange(Rect::new(0, 0, 406, 300), 6);
        assert_eq!(
            a.panes,
            [
                (1, Rect::new(0, 0, 100, 300)),
                (2, Rect::new(106, 0, 300, 300))
            ]
        );
        assert_eq!(a.dividers[0].rect, Rect::new(100, 0, 6, 300));
        assert_eq!(a.divider_at(98, 5, 3).map(|d| d.path.as_str()), Some(""));
        assert!(a.divider_at(90, 5, 3).is_none());
    }

    #[test]
    fn a_fixed_pane_keeps_its_size_and_has_no_divider() {
        let l = title_bar();
        assert_eq!(l.validate(&[1, 2, 3]), Ok(()));
        for (w, h) in [(800, 600), (1200, 900), (500, 300)] {
            let a = l.arrange(Rect::new(0, 0, w, h), 6);
            assert_eq!(a.panes[0].1, Rect::new(0, 0, w, 40));
            assert!(
                a.panes[1..]
                    .iter()
                    .all(|(_, r)| r.y == 40 && r.height == h - 40)
            );
            assert_eq!(
                a.dividers
                    .iter()
                    .map(|d| d.path.as_str())
                    .collect::<Vec<_>>(),
                ["1"]
            );
            assert!(a.divider_at(w / 2, 40, 3).is_none());
        }
        let tiny = l.arrange(Rect::new(0, 0, 300, 30), 6);
        assert_eq!((tiny.panes[0].1.height, tiny.panes[1].1.height), (30, 0));
        let second = L::split(Horizontal, 0.0, L::pane(1), sized(2, 250, 0))
            .arrange(Rect::new(10, 5, 1000, 400), 6);
        assert_eq!(
            second.panes,
            [
                (1, Rect::new(10, 5, 750, 400)),
                (2, Rect::new(760, 5, 250, 400))
            ]
        );
        assert_eq!(l.min_size(6), (106, 40));
    }

    #[test]
    fn dragging_keeps_the_minimum_sizes() {
        let bounds = Rect::new(0, 0, 800, 600);
        let mut l = title_bar();
        assert!(
            l.drag(bounds, 6, "", 100)
                .expect_err("fixed")
                .contains("fixed")
        );
        assert!(l.drag(bounds, 6, "10", 100).is_err() && l.drag(bounds, 6, "x", 1).is_err());
        for (to, width) in [(203, 200), (20, 100), (9000, 794), (400, 397)] {
            l.drag(bounds, 6, "1", to).expect("a divider");
            assert_eq!(
                l.arrange(bounds, 6).panes[1].1.width,
                width,
                "dragged to {to}"
            );
        }
        assert!(l.set_ratio("1", 1.0).is_err() && l.set_ratio("0", 0.5).is_err());
    }

    #[test]
    fn minimum_sizes_share_a_window_that_is_too_small() {
        assert_eq!(divide(306, 6, 0.5, 200, 400), (100, 200));
        assert_eq!(divide(306, 6, 0.5, 200, 50), (200, 100));
        assert_eq!(divide(4, 6, 0.5, 0, 0), (0, 0));
    }

    #[test]
    fn nonsense_is_refused() {
        let two = |axis, a, b| L::split(axis, 0.0, a, b);
        let deep = (3..40).fold(L::pane(1), |l, _| two(Vertical, l, L::pane(2)));
        for (l, want) in [
            (sized(1, 0, 40), "height fixes"),
            (two(Horizontal, sized(1, 0, 40), L::pane(2)), "height fixes"),
            (two(Vertical, sized(1, 40, 0), L::pane(2)), "width fixes"),
            (
                two(Vertical, sized(1, 0, 40), sized(2, 0, 40)),
                "only one half",
            ),
            (two(Vertical, sized(1, 0, -1), L::pane(2)), "negative"),
            (L::split(Vertical, 1.0, L::pane(1), L::pane(2)), "ratio 1"),
            (
                L::split(Vertical, f64::NAN, L::pane(1), L::pane(2)),
                "ratio NaN",
            ),
            (two(Vertical, L::pane(1), L::pane(1)), "twice"),
            (two(Vertical, L::pane(1), L::pane(9)), "not in this window"),
            (L::pane(1), "missing"),
            (deep, "deeper"),
        ] {
            let e = l.validate(&[1, 2]).expect_err(want);
            assert!(e.contains(want), "{e}");
        }
    }

    #[test]
    fn views_come_and_go() {
        let l = L::pane(1)
            .with_view(
                &1,
                2,
                Placement {
                    share: 0.25,
                    min_width: 50,
                    ..Placement::default()
                },
            )
            .expect("added");
        assert_eq!(
            l.arrange(Rect::new(0, 0, 400, 10), 0).panes[1],
            (2, Rect::new(300, 0, 100, 10))
        );
        let l = l
            .with_view(
                &2,
                3,
                Placement {
                    axis: Vertical,
                    before: true,
                    ..Placement::default()
                },
            )
            .expect("added");
        assert_eq!(
            l.panes().iter().map(|p| p.view).collect::<Vec<_>>(),
            [1, 3, 2]
        );
        assert_eq!(l.validate(&[1, 2, 3]), Ok(()));
        let l = l
            .without_view(&1)
            .expect("removed")
            .without_view(&3)
            .expect("removed");
        assert_eq!(l.panes()[0].min_width, 50);
        assert!(
            l.without_view(&2)
                .expect_err("the last")
                .contains("only view")
        );
        assert!(l.without_view(&7).is_err() && l.with_view(&7, 8, Placement::default()).is_err());
        assert!(
            l.with_view(
                &2,
                3,
                Placement {
                    share: 1.0,
                    ..Placement::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn a_fixed_size_goes_with_its_split() {
        let l = L::split(Vertical, 0.0, sized(1, 0, 40), L::pane(2));
        assert_eq!(l.without_view(&2), Ok(L::pane(1)));
        let across = l.with_view(&1, 3, Placement::default()).expect("added");
        assert_eq!(across.validate(&[1, 2, 3]), Ok(()));
    }

    #[test]
    fn pages_write_layouts_as_json() {
        let text = r#"{"direction":"vertical","ratio":0,"first":{"view":"title","minWidth":0,"minHeight":0,"height":40},"second":{"direction":"horizontal","ratio":0.3,"first":{"view":"side","minWidth":0,"minHeight":10,"width":240},"second":{"view":"main","minWidth":0,"minHeight":0}}}"#;
        let l: Layout<String> = serde_json::from_str(text).expect("a layout");
        assert_eq!(
            l.panes()
                .iter()
                .map(|p| p.view.as_str())
                .collect::<Vec<_>>(),
            ["title", "side", "main"]
        );
        let back: serde_json::Value = serde_json::to_value(&l).expect("json");
        let want: serde_json::Value = serde_json::from_str(text).expect("json");
        assert_eq!(back["second"]["first"], want["second"]["first"]);
        assert_eq!(back["first"]["height"], 40);
        let short: Layout<String> =
            serde_json::from_str(r#"{"first":{"view":"a"},"second":{"view":"b"}}"#)
                .expect("defaults");
        assert_eq!(
            short,
            Layout::split(
                Horizontal,
                0.0,
                Layout::pane("a".into()),
                Layout::pane("b".into())
            )
        );
        assert!(
            serde_json::from_str::<Layout<String>>(
                r#"{"direction":"up","first":{"view":"a"},"second":{"view":"b"}}"#
            )
            .is_err()
        );
        let ids = l.map(&mut |v: String| {
            if v == "side" {
                Err("gone")
            } else {
                Ok(v.len())
            }
        });
        assert_eq!(ids, Err("gone"));
    }

    #[test]
    fn a_settled_layout_tells_what_is_seen() {
        let mut layout = title_bar();
        layout.settle(Rect::new(0, 0, 210, 400), 10);
        let Layout::Split(top) = layout else { panic!() };
        assert_eq!(top.ratio, 0.0, "a fixed half has no ratio");
        let Layout::Split(below) = top.second else {
            panic!()
        };
        assert_eq!(below.ratio, 0.5, "the minimum of 100 of the 200 left");
    }
}
