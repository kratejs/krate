//! The displays of the machine, in the units positions of windows have:
//! points on macOS, pixels of the screen on Windows, those of GDK on Linux.

use serde::Serialize;

use crate::layout::Rect;

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    /// The same as long as no display comes or goes.
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// What docks, taskbars and menu bars leave free.
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: i32,
    pub work_height: i32,
    pub scale: f64,
    pub primary: bool,
    /// 0 when it is not known.
    pub refresh_hz: f64,
}

impl Display {
    #[cfg_attr(
        not(any(windows, target_os = "macos", target_os = "linux")),
        allow(dead_code)
    )]
    pub(crate) fn placed(bounds: Rect, work: Rect) -> Self {
        Self {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
            work_x: work.x,
            work_y: work.y,
            work_width: work.width,
            work_height: work.height,
            scale: 1.0,
            ..Self::default()
        }
    }

    /// How much of it a rectangle covers.
    fn covered(&self, r: Rect) -> i64 {
        let shared = |a: i32, an: i32, b: i32, bn: i32| {
            i64::from((a.saturating_add(an)).min(b.saturating_add(bn)) - a.max(b)).max(0)
        };
        shared(self.x, self.width, r.x, r.width) * shared(self.y, self.height, r.y, r.height)
    }

    /// The square of the distance of a point.
    fn distance(&self, x: i32, y: i32) -> i64 {
        let off = |from: i32, size: i32, at: i32| {
            (i64::from(from) - i64::from(at))
                .max(i64::from(at) - i64::from(from) - i64::from(size))
                .max(0)
        };
        off(self.x, self.width, x).pow(2) + off(self.y, self.height, y).pow(2)
    }

    /// Where a window of this size is in the middle of the free space. One
    /// that is larger starts at its corner, so that the title bar can be
    /// reached.
    pub fn center(&self, width: i32, height: i32) -> (i32, i32) {
        let middle = |at: i32, space: i32, size: i32| at + (space - size).max(0) / 2;
        (
            middle(self.work_x, self.work_width, width),
            middle(self.work_y, self.work_height, height),
        )
    }
}

/// The display that most of a rectangle is on, or the nearest one. `None`
/// only when there are none.
pub fn display_of(displays: &[Display], r: Rect) -> Option<&Display> {
    let (x, y) = (r.x + r.width / 2, r.y + r.height / 2);
    // The first of equals wins.
    let rank = |d: &&Display| (-d.covered(r), d.distance(x, y));
    displays.iter().min_by_key(rank)
}

/// Puts the primary display first. Without one the first is it.
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn primary_first(mut displays: Vec<Display>) -> Vec<Display> {
    match displays.iter().position(|d| d.primary) {
        Some(at) => displays[..=at].rotate_right(1),
        None => displays.iter_mut().take(1).for_each(|d| d.primary = true),
    }
    displays
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: &str, x: i32, width: i32) -> Display {
        let bounds = Rect::new(x, 0, width, 1000);
        Display {
            id: id.into(),
            ..Display::placed(bounds, Rect::new(x, 30, width, 970))
        }
    }

    #[test]
    fn a_window_is_where_most_of_it_is() {
        let all = [display("left", -1000, 1000), display("right", 0, 2000)];
        let on = |x, y, w, h| {
            let found = display_of(&all, Rect::new(x, y, w, h));
            found.expect("a display").id.clone()
        };
        assert_eq!(on(-900, 0, 500, 500), "left");
        assert_eq!(on(-100, 0, 500, 500), "right");
        assert_eq!(on(-5000, 0, 10, 10), "left", "off every display");
        assert_eq!(on(500, 9000, 10, 10), "right");
        assert_eq!(on(i32::MAX - 20, 0, 10, 10), "right");
        assert_eq!(display_of(&[], Rect::default()), None);
    }

    #[test]
    fn the_middle_is_that_of_the_free_space() {
        let d = display("d", 100, 1000);
        assert_eq!(d.center(400, 370), (400, 330));
        assert_eq!(d.center(4000, 4000), (100, 30), "larger than the display");
    }

    #[test]
    fn the_primary_display_comes_first() {
        let ids = |all: &[Display]| -> Vec<String> { all.iter().map(|d| d.id.clone()).collect() };
        let mut all = vec![display("a", 0, 1), display("b", 0, 1), display("c", 0, 1)];
        let first = primary_first(all.clone());
        assert!(first[0].primary);
        assert_eq!(ids(&first), ["a", "b", "c"]);
        all[2].primary = true;
        assert_eq!(ids(&primary_first(all)), ["c", "a", "b"]);
        assert_eq!(primary_first(Vec::new()), []);
    }

    #[test]
    fn displays_as_pages_see_them() {
        let json = serde_json::to_string(&display("m0", 0, 10)).expect("json");
        assert!(json.contains(r#""workX":0,"workY":30"#), "{json}");
        assert!(json.contains(r#""refreshHz":0"#), "{json}");
    }
}
