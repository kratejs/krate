//! The badge and the progress on the icon in the dock.

use std::cell::{Cell, RefCell};

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSImageView, NSProgressIndicator, NSProgressIndicatorStyle, NSRequestUserAttentionType, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::desk::Desk;
use crate::badge::{BadgeChange, Progress, ProgressState};

/// The edge of the tile, in which the system scales everything.
const TILE: f64 = 128.0;

#[derive(Default)]
pub struct Tile {
    /// The icon with a bar, which takes the place of the icon.
    bar: RefCell<Option<(Retained<NSView>, Retained<NSProgressIndicator>)>>,
    /// The number of the request for attention.
    asked: Cell<Option<isize>>,
}

impl Desk {
    pub fn change_tile(&self, change: &BadgeChange) {
        match change {
            BadgeChange::Text(text) => {
                let label = (!text.is_empty()).then(|| NSString::from_str(text));
                self.app.dockTile().setBadgeLabel(label.as_deref());
            }
            BadgeChange::Progress(progress) => self.show_progress(*progress),
            // It bounces until the app is active, which ends the request.
            BadgeChange::Urgent(on) => {
                if let Some(old) = self.tile.asked.take() {
                    self.app.cancelUserAttentionRequest(old);
                }
                if *on {
                    let critical = NSRequestUserAttentionType::CriticalRequest;
                    let asked = self.app.requestUserAttention(critical);
                    self.tile.asked.set(Some(asked));
                }
            }
        }
    }

    fn new_bar(&self) -> (Retained<NSView>, Retained<NSProgressIndicator>) {
        let whole = NSRect::new(NSPoint::ZERO, NSSize::new(TILE, TILE));
        let tile = NSView::initWithFrame(NSView::alloc(self.mtm), whole);
        let icon = NSImageView::initWithFrame(NSImageView::alloc(self.mtm), whole);
        icon.setImage(self.app.applicationIconImage().as_deref());
        let place = NSRect::new(NSPoint::new(6.0, 4.0), NSSize::new(TILE - 12.0, 14.0));
        let bar = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(self.mtm), place);
        bar.setStyle(NSProgressIndicatorStyle::Bar);
        bar.setMinValue(0.0);
        bar.setMaxValue(1.0);
        tile.addSubview(&icon);
        tile.addSubview(&bar);
        (tile, bar)
    }

    fn show_progress(&self, progress: Progress) {
        let tile = self.app.dockTile();
        if progress.state == ProgressState::None {
            self.tile.bar.take();
            tile.setContentView(None);
            tile.display();
            return;
        }
        let made = self.tile.bar.take().unwrap_or_else(|| self.new_bar());
        let (view, bar) = &made;
        bar.setIndeterminate(!progress.has_value());
        bar.setDoubleValue(progress.value);
        tile.setContentView(Some(view));
        // The dock draws the tile only when it is told to.
        tile.display();
        self.tile.bar.replace(Some(made));
    }
}
