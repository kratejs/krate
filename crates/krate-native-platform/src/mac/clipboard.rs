//! The general pasteboard.

use bytes::Bytes;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};

use crate::clipboard::{self, Entry, FILES};
use crate::macclip::{self, type_name};
use crate::{Error, Result};

/// The files of a copy in the Finder. Each is an item of its own.
fn files(board: &NSPasteboard) -> Option<Bytes> {
    let kind = NSString::from_str(type_name(FILES));
    let items = board.pasteboardItems()?;
    let paths: Vec<std::path::PathBuf> = items
        .iter()
        .filter_map(|item| {
            // The address may name the file by a number, which only the
            // system can turn into a path.
            let url = NSURL::URLWithString(&*item.stringForType(&kind)?)?;
            Some(url.path()?.to_string().into())
        })
        .collect();
    (!paths.is_empty()).then(|| clipboard::uri_list(&paths).into())
}

pub fn read(format: &str) -> Option<Bytes> {
    read_board(&NSPasteboard::generalPasteboard(), format)
}

/// A format of any pasteboard, such as that of a drag.
pub(super) fn read_board(board: &NSPasteboard, format: &str) -> Option<Bytes> {
    if format == FILES {
        return files(board);
    }
    let kind = NSString::from_str(type_name(format));
    if format == clipboard::TEXT {
        // The system converts the text of old programs.
        let text = board.stringForType(&kind)?;
        return Some(text.to_string().into_bytes().into());
    }
    Some(board.dataForType(&kind)?.to_vec().into())
}

pub fn formats() -> Vec<String> {
    let types = NSPasteboard::generalPasteboard().types();
    let types: Vec<String> = types
        .map(|t| t.iter().map(|t| t.to_string()).collect())
        .unwrap_or_default();
    macclip::formats(&types)
}

pub fn write(entries: &[Entry]) -> Result<()> {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // The files make the items; everything else belongs to the first one.
    if let Some(list) = entries.iter().find(|e| e.format == FILES) {
        let paths = clipboard::local_paths(&String::from_utf8_lossy(&list.data));
        let urls: Vec<_> = paths
            .iter()
            // Not `fileURLWithPath`, which takes the accents off their letters.
            .filter_map(|p| NSURL::URLWithString(&NSString::from_str(&clipboard::file_uri(p))))
            .map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained)
            .collect();
        if !board.writeObjects(&NSArray::from_retained_slice(&urls)) {
            return Err(Error::failed("the files could not be copied"));
        }
    }
    for e in entries.iter().filter(|e| e.format != FILES) {
        let kind = NSString::from_str(type_name(&e.format));
        if !board.setData_forType(Some(&NSData::with_bytes(&e.data)), &kind) {
            return Err(Error::failed(format!("{} could not be copied", e.format)));
        }
    }
    Ok(())
}
