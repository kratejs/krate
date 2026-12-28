//! What is dragged into a window, and what a page drags elsewhere.

use std::path::PathBuf;

use objc2::ClassType;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_app_kit::{
    NSDraggingInfo, NSPasteboardItem, NSPasteboardURLReadingFileURLsOnlyKey, NSPasteboardWriting,
    NSView,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString, NSURL};

use super::clipboard::read_board;
use crate::clipboard::{self, Entry, FILES, HTML, PNG, TEXT};
use crate::macclip::{self, type_name};

/// The address a browser drags, which is not a file.
const URL: &str = "public.url";

/// A view takes what is dragged over it, and then hears of it.
pub fn take_drops(view: &NSView) {
    let kinds: Vec<_> = [FILES, TEXT, HTML, PNG]
        .into_iter()
        .map(type_name)
        .chain([URL])
        .map(NSString::from_str)
        .collect();
    view.registerForDraggedTypes(&NSArray::from_retained_slice(&kinds));
}

/// The formats of what is dragged, by their MIME names.
pub fn drag_types(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<String> {
    let types = info.draggingPasteboard().types();
    let types: Vec<String> = types
        .map(|t| t.iter().map(|t| t.to_string()).collect())
        .unwrap_or_default();
    let mut out = macclip::formats(&types);
    out.retain(|f| f != URL);
    if types.iter().any(|t| t == URL) && !out.iter().any(|f| f == FILES) {
        out.push(FILES.to_owned());
    }
    out
}

/// What is dropped, once it is.
pub fn drag_entries(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<Entry> {
    let board = info.draggingPasteboard();
    let mut out: Vec<Entry> = [FILES, HTML, TEXT, PNG]
        .into_iter()
        .filter_map(|f| Some(Entry::new(f, read_board(&board, f)?)))
        .collect();
    if !out.iter().any(|e| e.format == FILES)
        && let Some(url) = board.stringForType(&NSString::from_str(URL))
    {
        out.push(Entry::new(FILES, url.to_string().into_bytes()));
    }
    out
}

/// The items of a drag of our own: each file is one, the rest is one more.
pub fn drag_items(entries: &[Entry]) -> Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
    let mut out = Vec::new();
    let item = NSPasteboardItem::new();
    let mut filled = false;
    for e in entries {
        if e.format == FILES {
            let list = String::from_utf8_lossy(&e.data);
            let paths = clipboard::local_paths(&list);
            for path in &paths {
                let uri = NSString::from_str(&clipboard::file_uri(path));
                if let Some(url) = NSURL::URLWithString(&uri) {
                    out.push(ProtocolObject::from_retained(url));
                }
            }
            if paths.is_empty()
                && let Some(first) = list.lines().find(|l| !l.starts_with('#'))
            {
                let (url, kind) = (NSString::from_str(first), NSString::from_str(URL));
                filled |= item.setString_forType(&url, &kind);
            }
            continue;
        }
        let kind = NSString::from_str(type_name(&e.format));
        filled |= item.setData_forType(&NSData::with_bytes(&e.data), &kind);
    }
    if filled {
        out.push(ProtocolObject::from_retained(item));
    }
    out
}

/// The files somebody drags.
pub fn dropped(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    // SAFETY: the options have the type the key asks for.
    let found = unsafe {
        let classes = NSArray::from_slice(&[NSURL::class()]);
        let yes = NSNumber::new_bool(true);
        let yes: &AnyObject = &yes;
        let options = NSDictionary::from_slices(&[NSPasteboardURLReadingFileURLsOnlyKey], &[yes]);
        info.draggingPasteboard()
            .readObjectsForClasses_options(&classes, Some(&options))
    };
    let Some(found) = found else {
        return Vec::new();
    };
    let urls = found.iter().filter_map(|o| o.downcast::<NSURL>().ok());
    urls.filter_map(|u| Some(u.path()?.to_string().into()))
        .collect()
}
