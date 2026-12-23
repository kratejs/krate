//! The dialogs of the system. Each runs an event loop until the user is done.

use objc2::rc::Retained;
use objc2::{ClassType, MainThreadMarker, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponseOK, NSOpenPanel, NSSavePanel,
};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::dialog::{Chosen, FileDialog, FileMode, MessageDialog, MessageKind, Pressed};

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

pub fn files(mtm: MainThreadMarker, o: &FileDialog) -> Chosen {
    let path = |url: &NSURL| Some(url.path()?.to_string().into());
    if o.mode == FileMode::Save {
        let Some(panel) = save_panel(mtm) else {
            return Vec::new();
        };
        prepare(&panel, o);
        if !o.name.is_empty() {
            panel.setNameFieldStringValue(&NSString::from_str(&o.name));
        }
        if panel.runModal() != NSModalResponseOK {
            return Vec::new();
        }
        return panel.URL().and_then(|u| path(&u)).into_iter().collect();
    }
    let Some(panel) = open_panel(mtm) else {
        return Vec::new();
    };
    prepare(&panel, o);
    panel.setCanChooseFiles(o.mode == FileMode::Open);
    panel.setCanChooseDirectories(o.mode == FileMode::Folder);
    panel.setAllowsMultipleSelection(o.multiple);
    if panel.runModal() != NSModalResponseOK {
        return Vec::new();
    }
    panel.URLs().iter().filter_map(|u| path(&u)).collect()
}

pub fn message(mtm: MainThreadMarker, o: &MessageDialog) -> Pressed {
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
    let ok = ["OK".to_owned()];
    let labels = if o.buttons.is_empty() {
        &ok[..]
    } else {
        &o.buttons
    };
    for (i, label) in labels.iter().enumerate() {
        let button = alert.addButtonWithTitle(&NSString::from_str(label));
        // The first button has the Return key unless it is taken away, and
        // one called "Cancel" has Escape.
        if i == o.default {
            button.setKeyEquivalent(&NSString::from_str("\r"));
        } else if i == 0 {
            button.setKeyEquivalent(&NSString::from_str(""));
        }
    }
    let index = alert.runModal() - NSAlertFirstButtonReturn;
    // A quitting app ends the dialog without a button.
    usize::try_from(index).ok().filter(|i| *i < labels.len())
}
