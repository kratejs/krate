//! Files that are dragged into a window.

use std::path::PathBuf;

use objc2::ClassType;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_app_kit::{
    NSDraggingInfo, NSPasteboardTypeFileURL, NSPasteboardURLReadingFileURLsOnlyKey, NSView,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSURL};

/// Files may be dropped on a view, which then hears of them.
pub fn take_files(view: &NSView) {
    // SAFETY: a constant of AppKit.
    let kinds = NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]);
    view.registerForDraggedTypes(&kinds);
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
