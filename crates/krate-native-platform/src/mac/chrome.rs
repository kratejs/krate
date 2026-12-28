//! Title bars, the traffic lights, vibrancy, tabs, sheets and the dock.

use krate_native_proto::chrome::{TABBING_MODES, VIBRANCIES, value_of};
use krate_native_proto::manifest::PointSpec;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadOnly, Message, msg_send, sel};
use objc2_app_kit::{
    NSApplicationActivationPolicy, NSAutoresizingMaskOptions, NSColor, NSSharingServicePicker,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindowButton, NSWindowOrderingMode, NSWindowStyleMask, NSWindowTabbingMode,
    NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSMutableArray, NSObjectProtocol, NSRectEdge, NSString, NSURL, NSUserDefaults,
};
use objc2_web_kit::WKWebView;

use super::desk::Desk;
use super::window::{MacWindow, id_of};
use crate::chrome::{ActivationPolicy, ChromeState, Feature, Look, ShareItems, TitleBar};
use crate::{Error, Result, WindowRef};

/// What a window of macOS has around any page.
pub const FEATURES: [Feature; 6] = [
    Feature::TitleBar,
    Feature::TrafficLights,
    Feature::Drag,
    Feature::Document,
    Feature::Sheets,
    Feature::Tabs,
];

const BUTTONS: [NSWindowButton; 3] = [
    NSWindowButton::CloseButton,
    NSWindowButton::MiniaturizeButton,
    NSWindowButton::ZoomButton,
];

/// The page runs under a title bar that the app draws.
pub fn styled(style: NSWindowStyleMask, bar: TitleBar) -> NSWindowStyleMask {
    let full = NSWindowStyleMask::FullSizeContentView;
    if bar.is_custom() {
        style | full
    } else {
        style & !full
    }
}

impl MacWindow {
    pub fn dress(&self, look: &Look) -> Result<()> {
        let w = &self.frame;
        let bar = look.title_bar;
        let style = styled(w.styleMask(), bar);
        if style != w.styleMask() {
            w.setStyleMask(style);
        }
        w.setTitlebarAppearsTransparent(bar.is_custom());
        w.setTitleVisibility(if bar.is_custom() {
            NSWindowTitleVisibility::Hidden
        } else {
            NSWindowTitleVisibility::Visible
        });
        for button in BUTTONS {
            if let Some(button) = w.standardWindowButton(button) {
                button.setHidden(bar == TitleBar::None);
            }
        }
        self.set_vibrancy(look.vibrancy.as_deref())?;
        let glass = look.glass();
        w.setOpaque(!glass);
        let color = if glass {
            NSColor::clearColor()
        } else {
            NSColor::windowBackgroundColor()
        };
        w.setBackgroundColor(Some(&color));
        self.lights.replace(look.traffic_light.clone());
        self.place_lights();
        Ok(())
    }

    /// Puts a material behind the content, or takes it away.
    fn set_vibrancy(&self, name: Option<&str>) -> Result<()> {
        let Some(material) = name.and_then(|n| value_of(&VIBRANCIES, n)) else {
            if let Some(old) = self.effect.take() {
                old.removeFromSuperview();
            }
            return Ok(());
        };
        let material = NSVisualEffectMaterial(material as isize);
        if let Some(effect) = &*self.effect.borrow() {
            effect.setMaterial(material);
            return Ok(());
        }
        // SAFETY: the window keeps its frame view.
        let around = unsafe { self.content.superview() };
        let around = around.ok_or_else(|| Error::failed("the window has no frame view"))?;
        let mtm = self.frame.mtm();
        let effect =
            NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), around.bounds());
        effect.setMaterial(material);
        effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        effect.setState(NSVisualEffectState::Active);
        effect.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        let below = NSWindowOrderingMode::Below;
        around.addSubview_positioned_relativeTo(&effect, below, Some(&self.content));
        self.effect.replace(Some(effect));
        Ok(())
    }

    /// Moves the traffic lights. AppKit puts them back whenever it lays the
    /// title bar out.
    pub fn place_lights(&self) {
        let Some(PointSpec { x, y }) = self.lights.borrow().clone() else {
            return;
        };
        let w = &self.frame;
        if w.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return;
        }
        let buttons: Vec<_> = BUTTONS
            .iter()
            .filter_map(|b| w.standardWindowButton(*b))
            .collect();
        // SAFETY: the superviews live as long as the window.
        let bar = unsafe { buttons.first().and_then(|b| b.superview()?.superview()) };
        // SAFETY: as above.
        let around = unsafe { self.content.superview() };
        let (Some(bar), Some(around), [first, second, _]) = (bar, around, &buttons[..]) else {
            return;
        };
        if self.spacing.get() == 0.0 {
            let apart = second.frame().origin.x - first.frame().origin.x;
            self.spacing.set(if apart > 0.0 { apart } else { 20.0 });
        }
        // As high as it takes to have them in the middle.
        let height = first.frame().size.height + 2.0 * y as f64;
        let mut f = bar.frame();
        f.origin.y = around.frame().size.height - height;
        f.size.height = height;
        bar.setFrame(f);
        for (n, button) in buttons.iter().enumerate() {
            let mut at = button.frame().origin;
            at.x = x as f64 + n as f64 * self.spacing.get();
            at.y = y as f64;
            button.setFrameOrigin(at);
        }
    }

    pub fn read_chrome(&self, state: &mut ChromeState) {
        let w = &self.frame;
        state.document_edited = w.isDocumentEdited();
        state.represented_file = w.representedFilename().to_string();
        state.tabbing_id = w.tabbingIdentifier().to_string();
        state.tabs = self.tab_group().len().max(1);
        state.resizable = self.resizable;
    }

    pub fn set_edited(&self, on: bool) {
        self.frame.setDocumentEdited(on);
    }

    pub fn represent(&self, path: &str) {
        self.frame.setRepresentedFilename(&NSString::from_str(path));
    }

    pub fn set_tabbing(&self, id: &str, mode: &str) {
        if !id.is_empty() {
            self.frame.setTabbingIdentifier(&NSString::from_str(id));
        }
        let mode = value_of(&TABBING_MODES, mode).unwrap_or(0);
        self.frame
            .setTabbingMode(NSWindowTabbingMode(mode as isize));
    }

    pub fn merge_windows(&self) {
        self.frame.mergeAllWindows(None);
    }

    pub fn leave_tabs(&self) {
        self.frame.moveTabToNewWindow(None);
    }

    pub fn tab_group(&self) -> Vec<WindowRef> {
        let all = self.frame.tabbedWindows();
        all.map(|all| all.iter().filter_map(|w| id_of(&w)).collect())
            .unwrap_or_default()
    }

    pub fn begin_sheet(&self, child: &MacWindow) {
        child.frame.orderOut(None);
        self.frame.beginSheet_completionHandler(&child.frame, None);
    }

    pub fn end_sheet(&self, child: &MacWindow) {
        self.frame.endSheet(&child.frame);
    }

    /// What the user has chosen for a double click on a title bar. False for
    /// zooming, which the core does.
    pub fn double_click(&self) -> bool {
        let key = NSString::from_str("AppleActionOnDoubleClick");
        let chosen = NSUserDefaults::standardUserDefaults().stringForKey(&key);
        match chosen.map(|c| c.to_string()).as_deref() {
            Some("None") => true,
            Some("Minimize") => {
                self.frame.performMiniaturize(None);
                true
            }
            _ => false,
        }
    }
}

/// Stops a webview from painting white under its page, or lets it again.
pub fn set_clear(web: &WKWebView, clear: bool) {
    // SAFETY: the private setter takes one BOOL and is only sent where it
    // exists; the other is new in macOS 12.
    unsafe {
        if web.respondsToSelector(sel!(_setDrawsBackground:)) {
            let () = msg_send![web, _setDrawsBackground: !clear];
        }
        if web.respondsToSelector(sel!(setUnderPageBackgroundColor:)) {
            let color = clear.then(NSColor::clearColor);
            web.setUnderPageBackgroundColor(color.as_deref());
        }
    }
}

impl Desk {
    /// Moves a window with the button that is down.
    pub fn drag(&self, w: &MacWindow) -> Result<()> {
        // The page hears of a press in its own process and answers later, when
        // AppKit has other events in hand. Without a press the button is up.
        if let Some(press) = self.press.held() {
            w.frame.performWindowDragWithEvent(&press);
        }
        Ok(())
    }

    pub fn set_policy(&self, policy: ActivationPolicy) -> Result<()> {
        let native = match policy {
            ActivationPolicy::Regular => NSApplicationActivationPolicy::Regular,
            ActivationPolicy::Accessory => NSApplicationActivationPolicy::Accessory,
            ActivationPolicy::Prohibited => NSApplicationActivationPolicy::Prohibited,
        };
        if !self.app.setActivationPolicy(native) {
            return Err(Error::failed(format!(
                "macOS refused the activation policy {policy:?}"
            )));
        }
        if policy == ActivationPolicy::Regular {
            self.activate();
        }
        Ok(())
    }

    /// Shows the share menu, which runs a loop of its own.
    pub fn show_share(&self, w: &MacWindow, items: &ShareItems) {
        let all: Retained<NSMutableArray<AnyObject>> = NSMutableArray::new();
        let add = |object: &AnyObject| all.addObject(object);
        if !items.text.is_empty() {
            add(&NSString::from_str(&items.text));
        }
        let urls = items.urls.iter();
        let urls = urls.filter_map(|u| NSURL::URLWithString(&NSString::from_str(u)));
        let files = items.files.iter();
        let files =
            files.map(|f| NSURL::fileURLWithPath(&NSString::from_str(&f.to_string_lossy())));
        urls.chain(files).for_each(|url| add(&url));
        // SAFETY: strings and addresses can be shared.
        let picker =
            unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &all) };
        // It lives until the next one.
        self.picker.replace(Some(picker.retain()));
        let bounds = w.content.bounds();
        picker.showRelativeToRect_ofView_preferredEdge(bounds, &w.content, NSRectEdge::MinY);
    }
}
