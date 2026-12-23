//! What OLE drags: reading it from another program, and offering our own.
#![allow(unsafe_code)]

use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, ReleaseStgMedium};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP, SHCreateDataObject};

use super::wide;
use crate::clipboard::{self, Entry, FILES, HTML, PNG, TEXT};
use crate::winclip::{decode_html, encode_files, encode_html, encode_text};

/// The address a browser drags, which is not a list of files.
const URL: &str = "UniformResourceLocatorW";

fn number(name: &str) -> u16 {
    // SAFETY: Windows copies the name. The same name has the same number.
    unsafe { RegisterClipboardFormatW(&wide(name)) as u16 }
}

fn format(kind: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: kind,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has(data: &IDataObject, kind: u16) -> bool {
    let asked = format(kind);
    // SAFETY: the description lives over the call.
    unsafe { data.QueryGetData(&raw const asked) }.is_ok()
}

/// The bytes of a format that comes as a block of memory.
fn bytes(data: &IDataObject, kind: u16) -> Option<Vec<u8>> {
    let asked = format(kind);
    // SAFETY: the medium is the block that was asked for, copied while it is
    // locked and released once.
    unsafe {
        let mut medium = data.GetData(&raw const asked).ok()?;
        let block = medium.u.hGlobal;
        let start = GlobalLock(block).cast::<u8>();
        let out = (!start.is_null())
            .then(|| std::slice::from_raw_parts(start, GlobalSize(block)).to_vec());
        let _ = GlobalUnlock(block);
        ReleaseStgMedium(&raw mut medium);
        out
    }
}

/// UTF-16 up to its NUL.
fn utf16(data: &[u8]) -> String {
    let units = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
    String::from_utf16_lossy(&units.take_while(|u| *u != 0).collect::<Vec<_>>())
}

fn files(data: &IDataObject) -> Option<String> {
    let asked = format(CF_HDROP.0);
    // SAFETY: the medium is that of the format and is released once; the buffers
    // have the lengths that are asked for.
    unsafe {
        let mut medium = data.GetData(&raw const asked).ok()?;
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let path = |i| {
            let length = DragQueryFileW(drop, i, None) as usize;
            let mut text = vec![0u16; length + 1];
            let length = DragQueryFileW(drop, i, Some(&mut text)) as usize;
            std::path::PathBuf::from(std::ffi::OsString::from_wide(&text[..length]))
        };
        let paths: Vec<_> = (0..count).map(path).collect();
        ReleaseStgMedium(&raw mut medium);
        (!paths.is_empty()).then(|| clipboard::uri_list(&paths))
    }
}

/// The formats of what is dragged, by their MIME names.
pub fn types(data: &IDataObject) -> Vec<String> {
    let known = [
        (FILES, CF_HDROP.0),
        (FILES, number(URL)),
        (HTML, number("HTML Format")),
        (TEXT, CF_UNICODETEXT.0),
        (PNG, number("PNG")),
    ];
    let mut out: Vec<String> = Vec::new();
    for (name, kind) in known {
        if has(data, kind) && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

/// What is dropped, once it is.
pub fn entries(data: &IDataObject) -> Vec<Entry> {
    let mut out = Vec::new();
    let url = || bytes(data, number(URL)).map(|d| utf16(&d));
    if let Some(list) = files(data).or_else(url) {
        out.push(Entry::new(FILES, list.into_bytes()));
    }
    if let Some(html) = bytes(data, number("HTML Format")) {
        out.push(Entry::new(HTML, decode_html(&html).into_bytes()));
    }
    if let Some(text) = bytes(data, CF_UNICODETEXT.0) {
        out.push(Entry::new(TEXT, utf16(&text).into_bytes()));
    }
    if let Some(png) = bytes(data, number("PNG")) {
        out.push(Entry::new(PNG, png));
    }
    out
}

fn put(data: &IDataObject, kind: u16, content: &[u8]) -> windows::core::Result<()> {
    // SAFETY: the block is as large as the content, and belongs to the object
    // once it has taken it.
    unsafe {
        let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, content.len().max(1))?;
        let start = GlobalLock(block).cast::<u8>();
        if start.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(windows::core::Error::from_thread());
        }
        start.copy_from_nonoverlapping(content.as_ptr(), content.len());
        let _ = GlobalUnlock(block);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: block },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        let kind = format(kind);
        if let Err(e) = data.SetData(&raw const kind, &raw const medium, true) {
            let _ = GlobalFree(Some(block));
            return Err(e);
        }
    }
    Ok(())
}

/// The object other programs get of what a page drags.
pub fn object(entries: &[Entry]) -> windows::core::Result<IDataObject> {
    // SAFETY: an object of no folder, which only holds what is put in it.
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None::<&IDataObject>)? };
    for e in entries {
        let text = || String::from_utf8_lossy(&e.data);
        match e.format.as_str() {
            TEXT => put(&data, CF_UNICODETEXT.0, &encode_text(&text()))?,
            HTML => {
                let html = [encode_html(&text()), vec![0]].concat();
                put(&data, number("HTML Format"), &html)?;
            }
            FILES => {
                let paths = clipboard::local_paths(&text());
                if !paths.is_empty() {
                    put(&data, CF_HDROP.0, &encode_files(&paths))?;
                } else if let Some(first) = text().lines().find(|l| !l.starts_with('#')) {
                    put(&data, number(URL), &encode_text(first))?;
                }
            }
            PNG => put(&data, number("PNG"), &e.data)?,
            other => put(&data, number(other), &e.data)?,
        }
    }
    Ok(data)
}
