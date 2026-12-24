//! Places on the screen. AppKit counts points up from the lower left corner of the
//! main screen, the renderer pixels of the device down from its upper left.

/// The upper left corner of a rectangle of AppKit, in pixels of a window with
/// `scale`. `main` is the height of the main screen.
pub fn corner((x, y): (f64, f64), height: f64, main: f64, scale: f64) -> (i32, i32) {
    let px = |v: f64| (v * scale).round() as i32;
    (px(x), px(main - y - height))
}

/// A rectangle in pixels from the corner of the content, in points of a view that
/// counts from its top.
pub fn points([x, y, width, height]: [f64; 4], scale: f64) -> [f64; 4] {
    [x / scale, y / scale, width / scale, height / scale]
}

/// The size of a view in pixels. A view in between has a point more or less than
/// it has room for, never none.
pub fn pixels((width, height): (f64, f64), scale: f64) -> (u32, u32) {
    let px = |v: f64| (v * scale).round().max(0.0) as u32;
    (px(width), px(height))
}

/// Where the picture of what is dragged lies in a view, in points: `hot` of its
/// pixels is under the pointer.
pub fn drag_frame(
    at: (f64, f64),
    hot: (i32, i32),
    size: (u32, u32),
    scale: f64,
) -> [f64; 4] {
    [
        at.0 - f64::from(hot.0) / scale,
        at.1 - f64::from(hot.1) / scale,
        f64::from(size.0) / scale,
        f64::from(size.1) / scale,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_is_turned_over() {
        // A window of 400 by 300 points at the upper left of a screen of 900.
        assert_eq!(corner((0.0, 600.0), 300.0, 900.0, 1.0), (0, 0));
        assert_eq!(corner((10.0, 580.0), 300.0, 900.0, 2.0), (20, 40));
        // On a screen above and to the left of the main one.
        assert_eq!(corner((-500.0, 1000.0), 300.0, 900.0, 1.0), (-500, -400));
    }

    #[test]
    fn the_dragged_picture_keeps_its_place_under_the_pointer() {
        let frame = drag_frame((100.0, 50.0), (20, 10), (80, 40), 2.0);
        assert_eq!(frame, [90.0, 45.0, 40.0, 20.0]);
    }

    #[test]
    fn pixels_and_points() {
        assert_eq!(pixels((400.0, 300.5), 2.0), (800, 601));
        assert_eq!(pixels((0.0, -1.0), 2.0), (0, 0));
        assert_eq!(
            points([20.0, 40.0, 2.0, 36.0], 2.0),
            [10.0, 20.0, 1.0, 18.0]
        );
    }
}
