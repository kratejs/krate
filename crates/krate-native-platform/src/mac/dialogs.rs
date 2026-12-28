//! The dialogs of the system. Each runs an event loop until the user is done, but
//! for the sheets.

use std::cell::Cell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, Message, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSSavePanel, NSTextField, NSWindow,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};

use super::desk::soon;
use crate::dialog::{Answer, Chosen, FileDialog, FileMode, MessageDialog, MessageKind, Pressed};

/// `*.png` is the extension `png`. A pattern that is anything else allows
/// every file.
fn extensions(dialog: &FileDialog) -> Vec<&str> {
    let mut out = Vec::new();
    for pattern in dialog.filters.iter().flat_map(|f| &f.patterns) {
        match pattern.strip_prefix("*.") {
            Some(e) if !e.is_empty() && !e.contains(['*', '?', '[']) => out.push(e),
            _ => return Vec::new(),
        }
    }
    out
}

fn prepare(panel: &NSSavePanel, o: &FileDialog) {
    if !o.title.is_empty() {
        // A panel has no title bar; the message is where users look.
        panel.setMessage(Some(&NSString::from_str(&o.title)));
        panel.setTitle(Some(&NSString::from_str(&o.title)));
    }
    if !o.dir.is_empty() {
        let dir = NSURL::fileURLWithPath(&NSString::from_str(&o.dir));
        panel.setDirectoryURL(Some(&dir));
    }
    panel.setShowsHiddenFiles(o.show_hidden);
    panel.setCanCreateDirectories(true);
    let extensions = extensions(o);
    if !extensions.is_empty() && o.mode != FileMode::Folder {
        let list: Vec<_> = extensions.iter().map(|e| NSString::from_str(e)).collect();
        // The replacement needs macOS 11 and knows no extension that no
        // program has claimed.
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&list)));
    }
}

/// The panel to open files with. The bindings take it for granted, but the
/// system gives none when its service for panels does not run.
pub fn open_panel(_: MainThreadMarker) -> Option<Retained<NSOpenPanel>> {
    // SAFETY: the method takes nothing and gives a panel or null.
    let panel: Option<Retained<NSOpenPanel>> =
        unsafe { msg_send![NSOpenPanel::class(), openPanel] };
    told(panel)
}

fn save_panel(_: MainThreadMarker) -> Option<Retained<NSSavePanel>> {
    // SAFETY: as above.
    let panel: Option<Retained<NSSavePanel>> =
        unsafe { msg_send![NSSavePanel::class(), savePanel] };
    told(panel)
}

fn told<T>(panel: Option<T>) -> Option<T> {
    if panel.is_none() {
        eprintln!("krate: macOS gave no file dialog, which counts as cancelled");
    }
    panel
}

/// A panel for what is asked, ready to be shown.
enum Panel {
    Save(Retained<NSSavePanel>),
    Open(Retained<NSOpenPanel>),
}

impl Panel {
    fn new(mtm: MainThreadMarker, o: &FileDialog) -> Option<Self> {
        if o.mode == FileMode::Save {
            let panel = save_panel(mtm)?;
            prepare(&panel, o);
            if !o.name.is_empty() {
                panel.setNameFieldStringValue(&NSString::from_str(&o.name));
            }
            return Some(Self::Save(panel));
        }
        let panel = open_panel(mtm)?;
        prepare(&panel, o);
        panel.setCanChooseFiles(o.mode == FileMode::Open);
        panel.setCanChooseDirectories(o.mode == FileMode::Folder);
        panel.setAllowsMultipleSelection(o.multiple);
        Some(Self::Open(panel))
    }

    fn panel(&self) -> &NSSavePanel {
        match self {
            Self::Save(p) => p,
            Self::Open(p) => p,
        }
    }

    /// What was chosen when it ended with this answer.
    fn chosen(&self, answer: NSModalResponse) -> Chosen {
        let path = |url: &NSURL| Some(url.path()?.to_string().into());
        if answer != NSModalResponseOK {
            return Vec::new();
        }
        match self {
            Self::Save(p) => p.URL().and_then(|u| path(&u)).into_iter().collect(),
            Self::Open(p) => p.URLs().iter().filter_map(|u| path(&u)).collect(),
        }
    }
}

pub fn files(mtm: MainThreadMarker, o: &FileDialog) -> Chosen {
    let Some(panel) = Panel::new(mtm, o) else {
        return Vec::new();
    };
    let answer = panel.panel().runModal();
    panel.chosen(answer)
}

/// The same as a sheet of a window. This returns at once.
pub fn files_on(window: &NSWindow, o: &FileDialog, answer: Answer<Chosen>) {
    let Some(panel) = Panel::new(window.mtm(), o) else {
        return answer(Vec::new());
    };
    let shown: Retained<NSSavePanel> = panel.panel().retain();
    let waiting = Cell::new(Some((panel, answer)));
    let done = RcBlock::new(move |response: NSModalResponse| {
        if let Some((panel, answer)) = waiting.take() {
            let chosen = panel.chosen(response);
            // The app hears of it when the sheet is gone.
            soon(move || answer(chosen));
        }
    });
    shown.beginSheetModalForWindow_completionHandler(window, &done);
}

fn labels(o: &MessageDialog) -> Vec<String> {
    if o.buttons.is_empty() {
        vec!["OK".to_owned()]
    } else {
        o.buttons.clone()
    }
}

fn alert(mtm: MainThreadMarker, o: &MessageDialog) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    let main = if o.message.is_empty() {
        &o.title
    } else {
        &o.message
    };
    alert.setMessageText(&NSString::from_str(main));
    if !o.detail.is_empty() {
        alert.setInformativeText(&NSString::from_str(&o.detail));
    }
    // An alert has no title; a screen reader still reads that of its window.
    alert.window().setTitle(&NSString::from_str(&o.title));
    alert.setAlertStyle(match o.kind {
        MessageKind::Info => NSAlertStyle::Informational,
        MessageKind::Warning | MessageKind::Question => NSAlertStyle::Warning,
        MessageKind::Error => NSAlertStyle::Critical,
    });
    for (i, label) in labels(o).iter().enumerate() {
        let button = alert.addButtonWithTitle(&NSString::from_str(label));
        // The first button has the Return key unless it is taken away, and
        // one called "Cancel" has Escape.
        if i == o.default {
            button.setKeyEquivalent(&NSString::from_str("\r"));
        } else if i == 0 {
            button.setKeyEquivalent(&NSString::from_str(""));
        }
    }
    alert
}

/// The button an alert ended with. A quitting app ends it without one.
fn pressed(answer: NSModalResponse, count: usize) -> Pressed {
    let index = answer - NSAlertFirstButtonReturn;
    usize::try_from(index).ok().filter(|i| *i < count)
}

pub fn message(mtm: MainThreadMarker, o: &MessageDialog) -> Pressed {
    pressed(alert(mtm, o).runModal(), labels(o).len())
}

/// The same as a sheet of a window. This returns at once.
pub fn message_on(window: &NSWindow, o: &MessageDialog, answer: Answer<Pressed>) {
    let (alert, count) = (alert(window.mtm(), o), labels(o).len());
    let waiting = Cell::new(Some(answer));
    let done = RcBlock::new(move |response: NSModalResponse| {
        if let Some(answer) = waiting.take() {
            soon(move || answer(pressed(response, count)));
        }
    });
    alert.beginSheetModalForWindow_completionHandler(window, Some(&done));
}

/// An alert with a text field, and what is in that at the end.
pub fn prompt(mtm: MainThreadMarker, o: &MessageDialog, text: &str) -> (Pressed, String) {
    let alert = alert(mtm, o);
    let place = NSRect::new(NSPoint::ZERO, NSSize::new(230.0, 24.0));
    let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), place);
    field.setStringValue(&NSString::from_str(text));
    alert.setAccessoryView(Some(&field));
    // Typing replaces the text it starts with.
    alert.layout();
    alert.window().setInitialFirstResponder(Some(&field));
    let answer = pressed(alert.runModal(), labels(o).len());
    (answer, field.stringValue().to_string())
}
