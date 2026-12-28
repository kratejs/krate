//! The chrome of a window: what the app asked for, sheets and tabs.

use std::cell::{Cell, RefCell};

use super::{Core, Native, Window};
use crate::chrome::{
    ChromeChange, ChromeEventKind, ChromeState, Feature, Look, ThumbButton, TitleBar,
};
use crate::{Error, Event, Result, WindowCommand, WindowRef};

/// What a window has besides its views.
#[derive(Default)]
pub(crate) struct Chrome {
    pub look: RefCell<Look>,
    tabbing_mode: RefCell<String>,
    /// The window this one is a sheet of.
    sheet_of: Cell<Option<WindowRef>>,
    /// The ids of the buttons in the taskbar thumbnail, by slot.
    thumbs: RefCell<Vec<String>>,
}

impl Chrome {
    pub fn new(look: Look, tabbing_mode: &str) -> Self {
        Self {
            look: RefCell::new(look),
            tabbing_mode: RefCell::new(tabbing_mode.to_owned()),
            ..Self::default()
        }
    }
}

impl<N: Native> Core<N> {
    fn chrome_event(&self, window: WindowRef, kind: ChromeEventKind, id: String) {
        self.emit(Event::Chrome { window, kind, id });
    }

    pub(super) fn chrome_state(&self, w: &Window<N>) -> ChromeState {
        let mut state = w.chrome.look.borrow().state(self.native.features());
        state
            .tabbing_mode
            .clone_from(&w.chrome.tabbing_mode.borrow());
        state.sheet = w.chrome.sheet_of.get().is_some();
        state.thumb_buttons = w.chrome.thumbs.borrow().len();
        self.native.read_chrome(&w.handle, &mut state);
        state
    }

    fn set_look(&self, w: &Window<N>, look: Look) -> Result<()> {
        let old = w.chrome.look.replace(look.clone());
        if let Err(e) = self.native.set_look(&w.handle, &old, &look) {
            w.chrome.look.replace(old);
            return Err(e);
        }
        if old.glass() != look.glass() {
            for webview in w.webviews() {
                self.native.set_clear(&webview, look.glass());
            }
            self.native.dividers_moved(&w.handle);
        }
        // The views may have gained or lost the space of the bar.
        self.arrange(w);
        Ok(())
    }

    pub(super) fn set_decorated(&self, w: &Window<N>, on: bool) -> Result<()> {
        let bar = if on { TitleBar::Native } else { TitleBar::None };
        self.change(w, ChromeChange::TitleBar(bar))
    }

    fn toggle_maximize(&self, w: &Window<N>) {
        let command = if self.native.state(&w.handle).maximized {
            WindowCommand::Restore
        } else {
            WindowCommand::Maximize
        };
        self.native.command(&w.handle, &command);
    }

    pub(super) fn change(&self, w: &Window<N>, change: ChromeChange) -> Result<()> {
        use ChromeChange as C;
        let features = self.native.features();
        let look = w.chrome.look.borrow().with(&change, &features, N::OVERLAYS);
        if let Some(look) = look {
            return self.set_look(w, look?);
        }
        if !features.contains(&change.feature()) {
            return Err(change.feature().missing());
        }
        match change {
            C::ToggleMaximize => self.toggle_maximize(w),
            C::DoubleClick => {
                if !self.native.title_bar_double_click(&w.handle) {
                    self.toggle_maximize(w);
                }
            }
            C::AttachSheet(child) => self.attach_sheet(w, child)?,
            C::EndSheet => self.end_sheet(w),
            C::Tabbing { id, mode } => {
                self.native.set_tabbing(&w.handle, &id, &mode);
                w.chrome
                    .tabbing_mode
                    .replace(if mode.is_empty() { "auto".into() } else { mode });
            }
            C::MergeWindows | C::MoveTabToNewWindow => {
                self.native.change_chrome(&w.handle, &change)?;
                self.chrome_event(w.id, ChromeEventKind::TabsChanged, String::new());
            }
            C::ThumbButtons(buttons) => {
                ThumbButton::validate(&buttons).map_err(Error::Failed)?;
                self.native.set_thumbs(&w.handle, &buttons)?;
                let ids = buttons.into_iter().map(|b| b.id).collect();
                w.chrome.thumbs.replace(ids);
            }
            change => self.native.change_chrome(&w.handle, &change)?,
        }
        Ok(())
    }

    // Sheets.

    fn attach_sheet(&self, w: &Window<N>, child: WindowRef) -> Result<()> {
        if child == w.id {
            return Err(Error::failed("a window cannot be a sheet of itself"));
        }
        let child = self.window(child)?;
        if child.chrome.sheet_of.get().is_some() {
            return Err(Error::failed("the window is already a sheet"));
        }
        if self.sheet_on(w.id).is_some() {
            return Err(Error::failed("the window already has a sheet"));
        }
        child.chrome.sheet_of.set(Some(w.id));
        self.native.begin_sheet(&w.handle, &child.handle);
        self.visible_changed(child.id, true);
        Ok(())
    }

    /// The sheet of a window.
    fn sheet_on(&self, parent: WindowRef) -> Option<std::rc::Rc<Window<N>>> {
        let windows = self.windows.borrow();
        let mut all = windows.values();
        all.find(|c| c.chrome.sheet_of.get() == Some(parent))
            .cloned()
    }

    /// Ends the sheet `w` is, if it is one. [`Self::sheet_ended`] follows.
    fn end_sheet(&self, w: &Window<N>) {
        let parent = w.chrome.sheet_of.get().and_then(|p| self.window(p).ok());
        if let Some(parent) = parent {
            self.native.end_sheet(&parent.handle, &w.handle);
        }
    }

    /// The toolkit closed the sheet of a window. The window that was the
    /// sheet is hidden again.
    pub fn sheet_ended(&self, parent: WindowRef) {
        let Some(child) = self.sheet_on(parent) else {
            return;
        };
        child.chrome.sheet_of.set(None);
        self.native.command(&child.handle, &WindowCommand::Hide);
        self.visible_changed(child.id, false);
        self.chrome_event(parent, ChromeEventKind::SheetEnded, String::new());
    }

    /// A window that closes takes its part in a sheet along: a parent would
    /// wait for a sheet that is gone.
    pub(super) fn leave_sheets(&self, w: &Window<N>) {
        if let Some(parent) = w.chrome.sheet_of.get() {
            self.end_sheet(w);
            // The toolkit may tell it only after the window is gone.
            self.sheet_ended(parent);
        }
        if let Some(child) = self.sheet_on(w.id) {
            self.end_sheet(&child);
            self.sheet_ended(w.id);
        }
    }

    // Events of the toolkit.

    pub fn new_tab(&self, id: WindowRef) {
        self.chrome_event(id, ChromeEventKind::NewTab, String::new());
    }

    pub fn thumb_clicked(&self, id: WindowRef, slot: usize) {
        let button = self
            .window(id)
            .ok()
            .and_then(|w| w.chrome.thumbs.borrow().get(slot).cloned());
        if let Some(button) = button {
            self.chrome_event(id, ChromeEventKind::ThumbClick, button);
        }
    }

    pub(super) fn tab_group(&self, w: &Window<N>) -> Result<Vec<WindowRef>> {
        if !self.native.features().contains(&Feature::Tabs) {
            return Err(Feature::Tabs.missing());
        }
        let tabs = self.native.tabs(&w.handle);
        Ok(if tabs.is_empty() { vec![w.id] } else { tabs })
    }
}
