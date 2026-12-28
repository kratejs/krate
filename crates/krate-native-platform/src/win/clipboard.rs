//! The clipboard. Windows keeps it as blocks of memory with a number for each
//! format; [`crate::winclip`] has the bytes of each.

use bytes::Bytes;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardOwner, OpenClipboard, RegisterClipboardFormatW, IsClipboardFormatAvailable, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP, SHCreateMemStream};

use super::desk::{Desk, messages};
use super::wide;
use crate::clipboard::{self, Entry, FILES, HTML, PNG, RTF, TEXT};
use crate::image::Image;
use crate::winclip::{
    decode_bitmap, decode_html, decode_utf16, encode_files, encode_html, encode_text, mime_name, registered_name,
    trim_nul,
};
use crate::{Error, Result};

/// The clipboard while this program has it.
struct Open;

impl Open {
    fn new() -> Result<Self> {
        // Another program may have it for a moment.
        for _ in 0..20 {
            // SAFETY: the window belongs to this thread.
            if unsafe { OpenClipboard(Some(messages())) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(Error::failed("another program is using the clipboard"))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it is open.
        let _ = unsafe { CloseClipboard() };
    }
}

fn number(name: &str) -> u32 {
    // SAFETY: Windows copies the name. The same name has the same number.
    unsafe { RegisterClipboardFormatW(&wide(name)) }
}

fn get(_: &Open, format: u32) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open, so the block stays while it is copied.
    unsafe {
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(block).cast::<u8>();
        if start.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(start, GlobalSize(block)).to_vec();
        let _ = GlobalUnlock(block);
        Some(out)
    }
}

fn put(_: &Open, format: u32, data: &[u8]) -> Result<()> {
    // SAFETY: the block is as large as the data. The clipboard owns it once
    // SetClipboardData succeeds.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1))?;
        let start = GlobalLock(block).cast::<u8>();
        if start.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(Error::failed("no memory for the clipboard"));
        }
        start.copy_from_nonoverlapping(data.as_ptr(), data.len());
        let _ = GlobalUnlock(block);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(block.0))) {
            let _ = GlobalFree(Some(block));
            return Err(e.into());
        }
    }
    Ok(())
}

/// The files of a copy in the file manager.
fn files(_: &Open) -> Option<Vec<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    // SAFETY: the clipboard is open and owns the handle; the buffers have the
    // lengths that are asked for.
    unsafe {
        let drop = HDROP(GetClipboardData(u32::from(CF_HDROP.0)).ok()?.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let path = |i| {
            let length = DragQueryFileW(drop, i, None) as usize;
            let mut text = vec![0u16; length + 1];
            let length = DragQueryFileW(drop, i, Some(&mut text)) as usize;
            std::ffi::OsString::from_wide(&text[..length]).into()
        };
        Some((0..count).map(path).collect())
    }
}

pub fn read(format: &str) -> Result<Option<Bytes>> {
    let open = Open::new()?;
    let named = |mime: &str| get(&open, number(registered_name(mime)));
    let data = match format {
        TEXT => get(&open, u32::from(CF_UNICODETEXT.0)).map(|d| decode_utf16(&d).into_bytes()),
        HTML => named(HTML).map(|d| decode_html(&d).into_bytes()),
        RTF => named(RTF).map(|d| trim_nul(&d).to_vec()),
        FILES => files(&open).map(|f| clipboard::uri_list(&f).into_bytes()),
        other => named(other),
    };
    Ok(data.map(Bytes::from))
}

pub fn formats() -> Result<Vec<String>> {
    let _open = Open::new()?;
    let mut out: Vec<String> = Vec::new();
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open; the buffer has the length given.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            return Ok(out);
        }
        let is =
            |known: windows::Win32::System::Ole::CLIPBOARD_FORMAT| u32::from(known.0) == format;
        let name = if is(CF_UNICODETEXT) || is(CF_TEXT) || is(CF_OEMTEXT) {
            TEXT.to_owned()
        } else if is(CF_HDROP) {
            FILES.to_owned()
        } else {
            let mut text = [0u16; 256];
            // SAFETY: as above. The system's own formats have no name.
            let length = unsafe { GetClipboardFormatNameW(format, &mut text) };
            let name = String::from_utf16_lossy(&text[..length.max(0) as usize]);
            mime_name(&name).to_owned()
        };
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
}

/// The pixels of an image, for programs that want a bitmap.
fn to_bitmap(png: &[u8]) -> Result<Vec<u8>> {
    // SAFETY: COM is initialized on this thread; the buffer has the size of
    // the image.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = SHCreateMemStream(Some(png)).ok_or(Error::failed("no memory"))?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &decoder.GetFrame(0)?,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&raw mut width, &raw mut height)?;
        let size = u64::from(width) * u64::from(height) * 4;
        if size > 1 << 30 {
            return Err(Error::failed("the image is too large"));
        }
        let mut pixels = vec![0u8; size as usize];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        crate::wv2::bitmap(width, height, &pixels).ok_or(Error::failed("the image is empty"))
    }
}

pub fn write(entries: &[Entry]) -> Result<()> {
    // Decoded first: a bad image must not empty the clipboard.
    let image = entries.iter().find(|e| e.format == PNG);
    let bitmap = image.map(|e| to_bitmap(&e.data)).transpose()?;
    let open = Open::new()?;
    fill(&open, entries)?;
    if let Some(bitmap) = bitmap {
        put(&open, u32::from(CF_DIBV5.0), &bitmap)?;
    }
    Ok(())
}

fn fill(open: &Open, entries: &[Entry]) -> Result<()> {
    // SAFETY: the clipboard is open.
    unsafe { EmptyClipboard()? };
    let ended = |data: &[u8]| [data, &[0]].concat();
    for e in entries {
        let named = number(registered_name(&e.format));
        match e.format.as_str() {
            TEXT => {
                let text = encode_text(&String::from_utf8_lossy(&e.data));
                put(open, u32::from(CF_UNICODETEXT.0), &text)?;
            }
            HTML => {
                let html = encode_html(&String::from_utf8_lossy(&e.data));
                put(open, named, &ended(&html))?;
            }
            RTF => put(open, named, &ended(&e.data))?,
            FILES => {
                let paths = clipboard::local_paths(&String::from_utf8_lossy(&e.data));
                put(open, u32::from(CF_HDROP.0), &encode_files(&paths))?;
                // DROPEFFECT_COPY: pasting copies the files.
                put(open, number("Preferred DropEffect"), &1u32.to_le_bytes())?;
            }
            _ => put(open, named, &e.data)?,
        }
    }
    Ok(())
}

/// The clipboard for a renderer without a webview: an image of a program that
/// copies only bitmaps is a PNG too, and the bitmap of an own one is made when
/// somebody pastes it.
impl Desk {
    pub fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        let found = read(format)?;
        if found.is_some() || format != PNG {
            return Ok(found);
        }
        let bitmap = {
            let open = Open::new()?;
            let kinds = [CF_DIBV5, CF_DIB].into_iter();
            { kinds }.find_map(|kind| get(&open, u32::from(kind.0)))
        };
        let Some((width, height, rgba)) = bitmap.and_then(|b| decode_bitmap(&b)) else {
            return Ok(None);
        };
        let image = Image {
            width,
            height,
            rgba,
        };
        Ok(Some(image.encode().map_err(Error::Failed)?.into()))
    }

    pub fn clipboard_formats(&self) -> Result<Vec<String>> {
        let mut all = formats()?;
        // SAFETY: only asks. The system makes one kind of the other.
        let bitmap = unsafe { IsClipboardFormatAvailable(u32::from(CF_DIB.0)) }.is_ok();
        if bitmap && !all.iter().any(|f| f == PNG) {
            all.push(PNG.to_owned());
        }
        Ok(all)
    }

    pub fn write_clipboard(&self, entries: &[Entry]) -> Result<()> {
        let image = entries.iter().find(|e| e.format == PNG);
        if let Some(image) = image {
            // A bad image must not empty the clipboard.
            crate::Picture::of_png(image.data.clone())
                .map_err(|_| Error::failed("the image is not a PNG"))?;
        }
        let open = Open::new()?;
        // Emptying it tells this window to forget the promise before.
        fill(&open, entries)?;
        if let Some(image) = image {
            self.promised.replace(Some(image.data.clone()));
            // SAFETY: the clipboard is open. Without data it is a promise, which
            // WM_RENDERFORMAT asks to keep. The answer is the null handle.
            let _ = unsafe { SetClipboardData(u32::from(CF_DIBV5.0), None) };
        }
        Ok(())
    }

    /// `WM_RENDERFORMAT`: somebody pastes what was promised. The clipboard is
    /// open already, by whoever pastes.
    pub(super) fn keep_promise(&self, format: u32) {
        let image = self.promised.borrow().clone();
        let Some(image) = image.filter(|_| format == u32::from(CF_DIBV5.0)) else {
            return;
        };
        let theirs = std::mem::ManuallyDrop::new(Open);
        if let Err(e) = to_bitmap(&image).and_then(|b| put(&theirs, format, &b)) {
            eprintln!("krate: a copied image could not be made a bitmap: {e}");
        }
    }

    /// `WM_RENDERALLFORMATS`: the app ends and its image stays.
    pub(super) fn keep_promises(&self) {
        if self.promised.borrow().is_none() {
            return;
        }
        let Ok(_open) = Open::new() else { return };
        // SAFETY: only asks.
        if unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == messages()) {
            self.keep_promise(u32::from(CF_DIBV5.0));
        }
    }
}
