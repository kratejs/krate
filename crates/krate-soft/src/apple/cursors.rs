//! The cursors of macOS for those of CSS.

use std::ffi::CStr;

use krate_doc::CursorIcon;

/// Class methods of `NSCursor` that give a cursor, the best first. A system may
/// lack those with an underscore, which WebKit uses too. None at all is the arrow.
pub fn methods(icon: CursorIcon) -> &'static [&'static CStr] {
    use CursorIcon as C;
    match icon {
        C::Pointer => &[c"pointingHandCursor"],
        C::Text => &[c"IBeamCursor"],
        C::VerticalText => &[c"IBeamCursorForVerticalLayout"],
        C::Crosshair => &[c"crosshairCursor"],
        C::Grab => &[c"openHandCursor"],
        C::Grabbing => &[c"closedHandCursor"],
        C::NotAllowed | C::NoDrop => &[c"operationNotAllowedCursor"],
        C::Copy => &[c"dragCopyCursor"],
        C::Alias => &[c"dragLinkCursor"],
        C::ContextMenu => &[c"contextualMenuCursor"],
        C::Help => &[c"_helpCursor"],
        C::Move | C::AllScroll => &[c"_moveCursor", c"openHandCursor"],
        C::Cell => &[c"_cellCursor", c"crosshairCursor"],
        C::ZoomIn => &[c"zoomInCursor", c"_zoomInCursor"],
        C::ZoomOut => &[c"zoomOutCursor", c"_zoomOutCursor"],
        C::Wait | C::Progress => &[c"busyButClickableCursor"],
        C::ColResize => &[c"columnResizeCursor", c"resizeLeftRightCursor"],
        C::RowResize => &[c"rowResizeCursor", c"resizeUpDownCursor"],
        C::EResize | C::WResize | C::EwResize => {
            &[c"_windowResizeEastWestCursor", c"resizeLeftRightCursor"]
        }
        C::NResize | C::SResize | C::NsResize => {
            &[c"_windowResizeNorthSouthCursor", c"resizeUpDownCursor"]
        }
        C::NeResize | C::SwResize | C::NeswResize => {
            &[c"_windowResizeNorthEastSouthWestCursor", c"crosshairCursor"]
        }
        C::NwResize | C::SeResize | C::NwseResize => {
            &[c"_windowResizeNorthWestSouthEastCursor", c"crosshairCursor"]
        }
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_cursor_has_a_public_one_behind_it() {
        use CursorIcon as C;
        for icon in [
            C::EwResize,
            C::NsResize,
            C::NwseResize,
            C::NeswResize,
            C::Move,
        ] {
            let last = methods(icon).last().expect("a cursor").to_bytes();
            assert!(!last.starts_with(b"_"), "{icon:?}");
        }
        assert!(methods(C::Default).is_empty());
    }
}
