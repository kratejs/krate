//! The status item in the menu bar.
//!
//! With a menu AppKit opens that on every click and does not tell the button,
//! so the opening menu counts as the click.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSCellImagePosition, NSEventMask, NSEventType, NSImage, NSMenu, NSMenuDelegate,
    NSStatusBar, NSStatusBarButton, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSObjectProtocol, NSSize, NSString};

use super::menus::Target;
use super::{Mac, callback};
use crate::image::{Image, menu_bar_size};
use crate::tray::{TrayEventKind, TrayIcon};
use crate::{Error, Event, Result};

/// Larger images are refused.
const MAX_EDGE: u32 = 1024;

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateTrayTarget"]
    /// The target of the button and the delegate of the menu, neither of
    /// which holds on to it.
    struct Clicks;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Clicks {}

    // SAFETY: the method has the type of the protocol.
    unsafe impl NSMenuDelegate for Clicks {
        #[unsafe(method(menuWillOpen:))]
        fn will_open(&self, _: &NSMenu) {
            callback((), |core| {
                core.emit(Event::Tray(TrayEventKind::Click.into()));
            });
        }
    }

    impl Clicks {
        #[unsafe(method(krateTray:))]
        fn clicked(&self, _: Option<&AnyObject>) {
            let event = NSApplication::sharedApplication(self.mtm()).currentEvent();
            let kind = match event {
                Some(e) if e.r#type() == NSEventType::RightMouseUp => TrayEventKind::RightClick,
                Some(e) if e.r#type() == NSEventType::LeftMouseUp && e.clickCount() >= 2 => {
                    TrayEventKind::DoubleClick
                }
                _ => TrayEventKind::Click,
            };
            callback((), |core| core.emit(Event::Tray(kind.into())));
        }
    }
);

pub struct Tray {
    item: Retained<NSStatusItem>,
    clicks: Retained<Clicks>,
    /// What the items of the menu call.
    target: Option<Retained<Target>>,
}

impl Drop for Tray {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

impl Tray {
    fn new(mtm: MainThreadMarker) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        // SAFETY: the initializer of NSObject.
        let clicks: Retained<Clicks> = unsafe { msg_send![Clicks::alloc(mtm), init] };
        if let Some(button) = item.button(mtm) {
            // SAFETY: the target has the action, and lives as long as the
            // item.
            unsafe {
                button.setTarget(Some(&clicks));
                button.setAction(Some(sel!(krateTray:)));
            }
            button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        }
        Self {
            item,
            clicks,
            target: None,
        }
    }

    fn change(&mut self, mtm: MainThreadMarker, icon: &TrayIcon, image: Option<&NSImage>) {
        let text = NSString::from_str;
        if let Some(button) = self.item.button(mtm) {
            button.setImage(image);
            button.setTitle(&text(&icon.title));
            button.setImagePosition(match (image, icon.title.is_empty()) {
                (Some(_), false) => NSCellImagePosition::ImageLeft,
                (Some(_), true) => NSCellImagePosition::ImageOnly,
                (None, _) => NSCellImagePosition::NoImage,
            });
            let tip = (!icon.tooltip.is_empty()).then(|| text(&icon.tooltip));
            button.setToolTip(tip.as_deref());
            name(&button, icon);
        }
        if icon.menu.is_empty() {
            self.item.setMenu(None);
            self.target = None;
            return;
        }
        let menu = NSMenu::new(mtm);
        let target = Target::for_tray(mtm, &icon.menu);
        target.fill(&menu, &icon.menu);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*self.clicks)));
        self.item.setMenu(Some(&menu));
        // The old target may only go when its menu has.
        self.target = Some(target);
    }
}

/// What VoiceOver says.
fn name(button: &NSStatusBarButton, icon: &TrayIcon) {
    let (title, tip) = icon.labels();
    let (title, tip) = (NSString::from_str(title), NSString::from_str(tip));
    // SAFETY: every view has these setters, which copy the text.
    unsafe {
        let _: () = msg_send![button, setAccessibilityLabel: &*title];
        let _: () = msg_send![button, setAccessibilityHelp: &*tip];
    }
}

/// An image of one tone is drawn in the color of the menu bar.
fn image(png: &[u8]) -> Result<Option<Retained<NSImage>>> {
    if png.is_empty() {
        return Ok(None);
    }
    let pixels = Image::decode(png, MAX_EDGE).map_err(Error::Failed)?;
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png))
        .ok_or_else(|| Error::failed("AppKit cannot read the tray icon"))?;
    let (width, height) = menu_bar_size(pixels.width, pixels.height);
    image.setSize(NSSize::new(width, height));
    image.setTemplate(pixels.single_tone());
    Ok(Some(image))
}

impl Mac {
    pub fn show_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        let Some(icon) = icon else {
            drop(self.tray.take());
            return Ok(());
        };
        if icon.png.is_empty() && icon.title.is_empty() {
            return Err(Error::failed(
                "a tray icon needs an image or a title: without both it has no width",
            ));
        }
        let image = image(&icon.png)?;
        let old = self.tray.take();
        let mut tray = old.unwrap_or_else(|| Tray::new(self.mtm));
        tray.change(self.mtm, icon, image.as_deref());
        self.tray.replace(Some(tray));
        Ok(())
    }
}
