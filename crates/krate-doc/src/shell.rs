//! What the document asks of the window it lives in. The document calls
//! these from inside event handling; the window collects them afterwards
//! with `Doc::take_effects`.

use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::shell::{ClipboardError, ShellProvider};
pub use cursor_icon::CursorIcon;
use crate::editing::transfer::Format;
use std::sync::Mutex;

/// Requests the document made since they were last taken.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Effects {
    /// Something that is painted changed.
    pub redraw: bool,
    /// The cursor shape for the element under the pointer, when it changed.
    pub cursor: Option<CursorIcon>,
    /// Text to put on the clipboard (copy or cut).
    pub clipboard_write: Option<String>,
    /// The same with every format there is.
    pub clipboard_formats: Option<Vec<Format>>,
    /// The focused field wants the clipboard text (paste); answer with
    /// `Doc::paste`, or with every format by `Doc::paste_formats`.
    pub clipboard_read: bool,
    /// A file input was clicked: a dialog, answered with `Doc::choose_files`.
    pub pick_files: Option<blitz_dom::NodeId>,
    /// Only its text is wanted.
    pub clipboard_plain: bool,
    /// A drag has started that other programs can take.
    pub drag: bool,
    /// Whether a text field has the focus, when that changed.
    pub ime_enabled: Option<bool>,
    /// The caret rectangle in viewport coordinates: x, y, width, height.
    pub ime_area: Option<[f32; 4]>,
    /// Links that were followed, as URLs (`krate://site/...` for the site).
    pub navigate: Vec<String>,
    /// A closed select wants its list shown: the element.
    pub select_popup: Option<blitz_dom::NodeId>,
    /// The picker of a date or time field was asked for.
    pub date_popup: Option<blitz_dom::NodeId>,
    /// Selects whose choice the user changed: `input` and `change` are due.
    pub select_changed: Vec<blitz_dom::NodeId>,
    /// A context menu was asked for and no listener prevented it: the
    /// element and the point in the viewport.
    pub context_menu: Option<(blitz_dom::NodeId, f32, f32)>,
}

#[derive(Default)]
pub(crate) struct Shell {
    state: Mutex<Effects>,
}

impl Shell {
    pub(crate) fn take(&self) -> Effects {
        std::mem::take(&mut *self.lock())
    }

    pub(crate) fn drag_started(&self) {
        self.lock().drag = true;
    }

    pub(crate) fn mark_redraw(&self) {
        self.lock().redraw = true;
    }

    pub(crate) fn select_popup(&self, select: blitz_dom::NodeId) {
        self.lock().select_popup = Some(select);
    }

    pub(crate) fn select_changed(&self, select: blitz_dom::NodeId) {
        let mut state = self.lock();
        if !state.select_changed.contains(&select) {
            state.select_changed.push(select);
        }
        state.redraw = true;
    }

    pub(crate) fn context_menu(&self, target: blitz_dom::NodeId, x: f32, y: f32) {
        self.lock().context_menu = Some((target, x, y));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Effects> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ShellProvider for Shell {
    fn request_redraw(&self) {
        self.lock().redraw = true;
    }
    fn set_cursor(&self, icon: Option<CursorIcon>) {
        self.lock().cursor = Some(icon.unwrap_or_default());
    }
    fn set_ime_enabled(&self, is_enabled: bool) {
        self.lock().ime_enabled = Some(is_enabled);
    }
    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.lock().ime_area = Some([x, y, width, height]);
    }
    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        self.lock().clipboard_read = true;
        Ok(())
    }
    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.lock().clipboard_write = Some(text);
        Ok(())
    }
}

impl NavigationProvider for Shell {
    fn navigate_to(&self, options: NavigationOptions) {
        self.lock().navigate.push(options.url.to_string());
    }
}
