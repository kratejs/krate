//! Pixels that GDI copies into a window.
//!
//! They stay where they are between two pictures, so that only what changed is
//! drawn and copied, and a part of the window that has to come back is there. The
//! memory belongs to a section, which survives a change of the size: a window that
//! is being resized gets a new bitmap over the same pages for every step.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::null_mut;

use krate_native_platform::Result;
use krate_native_platform::layout::Rect;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CombineRgn, CreateCompatibleDC, CreateDIBSection,
    CreateRectRgn, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, RGN_OR,
    SRCCOPY, SelectClipRgn, SelectObject,
};
use windows::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};

use super::math::room;

pub struct Canvas {
    dc: HDC,
    /// What the device context had selected at first.
    first: HGDIOBJ,
    bitmap: HBITMAP,
    bits: *mut u32,
    size: (u32, u32),
    section: HANDLE,
    bytes: usize,
}

impl Canvas {
    pub fn new() -> Result<Self> {
        // SAFETY: a context for the screen that nobody else has.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(windows::core::Error::from_thread().into());
        }
        Ok(Self {
            dc,
            first: HGDIOBJ::default(),
            bitmap: HBITMAP::default(),
            bits: null_mut(),
            size: (0, 0),
            section: HANDLE::default(),
            bytes: 0,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    fn drop_bitmap(&mut self) {
        if self.bitmap.is_invalid() {
            return;
        }
        // SAFETY: both belong to this value. A bitmap can only be deleted when no
        // context has it.
        unsafe {
            SelectObject(self.dc, self.first);
            let _ = DeleteObject(self.bitmap.into());
        }
        self.bitmap = HBITMAP::default();
        self.bits = null_mut();
        self.size = (0, 0);
    }

    fn drop_section(&mut self) {
        self.drop_bitmap();
        if self.bytes > 0 {
            // SAFETY: the handle is this value's own and no bitmap uses it.
            let _ = unsafe { CloseHandle(self.section) };
            self.bytes = 0;
        }
    }

    /// Gives it a size above 0. True when the pixels are not those from before.
    pub fn resize(&mut self, size: (u32, u32)) -> Result<bool> {
        if self.size == size {
            return Ok(false);
        }
        self.drop_bitmap();
        let need = size.0 as usize * size.1 as usize * 4;
        let bytes = room(self.bytes, need);
        if bytes != self.bytes {
            self.drop_section();
            let (high, low) = ((bytes as u64 >> 32) as u32, bytes as u32);
            // SAFETY: a section of the page file without a name.
            self.section = unsafe {
                CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, high, low, None)?
            };
            self.bytes = bytes;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0.cast_signed(),
                // The first row is the upper one.
                biHeight: -size.1.cast_signed(),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut bits: *mut c_void = null_mut();
        // SAFETY: the section has room for the rows, each of which ends at 4 bytes
        // by itself. The bitmap lives until `drop_bitmap`.
        unsafe {
            let section = Some(self.section);
            self.bitmap = CreateDIBSection(
                Some(self.dc),
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                section,
                0,
            )?;
            self.first = SelectObject(self.dc, self.bitmap.into());
        }
        self.bits = bits.cast();
        self.size = size;
        Ok(true)
    }

    /// `0xAARRGGBB` from the upper left.
    pub fn pixels(&mut self) -> &mut [u32] {
        if self.bits.is_null() {
            return &mut [];
        }
        // SAFETY: the bitmap has this many pixels and stays while `self` is
        // borrowed. GDI has to finish what it does with them first.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.size.0 as usize * self.size.1 as usize)
        }
    }

    /// Copies parts to the same place in another context, all in one step, so that
    /// no picture of the display has only some of them.
    pub fn show(&self, to: HDC, parts: &[Rect]) {
        let Some(around) = parts.iter().copied().reduce(around) else {
            return;
        };
        // SAFETY: both contexts are there; the region is this function's own, and
        // the context has a copy.
        unsafe {
            if parts.len() > 1 {
                let all = CreateRectRgn(0, 0, 0, 0);
                for r in parts {
                    let one = CreateRectRgn(r.x, r.y, r.x + r.width, r.y + r.height);
                    CombineRgn(Some(all), Some(all), Some(one), RGN_OR);
                    let _ = DeleteObject(one.into());
                }
                SelectClipRgn(to, Some(all));
                let _ = DeleteObject(all.into());
            }
            let r = around;
            let from = Some(self.dc);
            if let Err(e) = BitBlt(to, r.x, r.y, r.width, r.height, from, r.x, r.y, SRCCOPY) {
                eprintln!("krate: a window could not be drawn: {e}");
            }
            if parts.len() > 1 {
                SelectClipRgn(to, None);
            }
        }
    }
}

fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Rect::new(x, y, right - x, bottom - y)
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.drop_section();
        // SAFETY: the context belongs to this value.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}
