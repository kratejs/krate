//! Printing, finding text, zoom and pictures with WebView2.

use std::path::Path;

use bytes::Bytes;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{CapturePreviewCompletedHandler, PrintToPdfCompletedHandler};
use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{HSTRING, Interface, Result as ComResult};

use super::webview::Webview;
use super::{Win, com};
use crate::dialog::Answer;
use crate::page::PdfOptions;
use crate::{Error, Result};

fn missing(what: &str) -> Error {
    Error::Unsupported(format!("{what} in this WebView2"))
}

/// Reads a stream from its start.
fn read(stream: &IStream) -> ComResult<Vec<u8>> {
    let mut all = Vec::new();
    let mut part = vec![0_u8; 64 << 10];
    // SAFETY: the buffer has the length given, and the calls write the numbers.
    unsafe {
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        loop {
            let mut n = 0;
            let room = part.len() as u32;
            stream
                .Read(part.as_mut_ptr().cast(), room, Some(&raw mut n))
                .ok()?;
            if n == 0 {
                return Ok(all);
            }
            all.extend_from_slice(&part[..n as usize]);
        }
    }
}

impl Webview {
    pub fn zoom(&self) -> Result<f64> {
        let mut zoom = 1.0;
        // SAFETY: called on the main thread, like everything here.
        unsafe { self.controller.ZoomFactor(&raw mut zoom)? };
        Ok(zoom)
    }

    pub fn zoom_to(&self, zoom: f64) -> Result<()> {
        // SAFETY: as above.
        Ok(unsafe { self.controller.SetZoomFactor(zoom)? })
    }

    pub fn capture(&self, answer: Answer<Result<Bytes>>) -> Result<()> {
        // SAFETY: as above.
        let stream = unsafe { SHCreateMemStream(None) };
        let stream = stream.ok_or_else(|| Error::failed("there is no memory for a picture"))?;
        let into = stream.clone();
        let done = CapturePreviewCompletedHandler::create(Box::new(move |status| {
            com(|_| {
                let png = status.and_then(|()| read(&into));
                let png = png.map_err(Error::from).and_then(|png| {
                    let whole = png.starts_with(b"\x89PNG");
                    let empty = || Error::failed("the picture of the page is not a PNG");
                    whole.then(|| Bytes::from(png)).ok_or_else(empty)
                });
                answer(png);
                Ok(())
            })
        }));
        let format = COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        // SAFETY: as above; WebView2 holds the stream.
        Ok(unsafe { self.page.CapturePreview(format, &stream, &done)? })
    }

    pub fn print_dialog(&self) -> Result<()> {
        match self.page.cast::<ICoreWebView2_16>() {
            // SAFETY: as above.
            Ok(page) => Ok(unsafe { page.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM)? }),
            // An older runtime has the command of the page.
            Err(_) => {
                self.run("window.print()", None);
                Ok(())
            }
        }
    }

    pub fn print_file(
        &self,
        native: &Win,
        o: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        let none = |_| missing("printing to a PDF");
        let page = self.page.cast::<ICoreWebView2_7>().map_err(none)?;
        let how = native.print_settings(o)?;
        let done = PrintToPdfCompletedHandler::create(Box::new(move |status, printed| {
            com(|_| {
                let failed = || Error::failed("WebView2 could not print the page");
                let end = status.map_err(Error::from);
                answer(end.and_then(|()| printed.then_some(()).ok_or_else(failed)));
                Ok(())
            })
        }));
        // SAFETY: as above; the path is copied.
        Ok(unsafe { page.PrintToPdf(&HSTRING::from(to.as_os_str()), &how, &done)? })
    }
}

impl Win {
    fn print_settings(&self, o: &PdfOptions) -> Result<ICoreWebView2PrintSettings> {
        let environment = self.environment.borrow().clone();
        let environment = environment.and_then(|e| e.cast::<ICoreWebView2Environment6>().ok());
        let environment = environment.ok_or_else(|| missing("printing to a PDF"))?;
        // SAFETY: as above.
        unsafe {
            let s = environment.CreatePrintSettings()?;
            s.SetOrientation(if o.landscape {
                COREWEBVIEW2_PRINT_ORIENTATION_LANDSCAPE
            } else {
                COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT
            })?;
            s.SetPageWidth(o.width)?;
            s.SetPageHeight(o.height)?;
            s.SetMarginTop(o.margins.top)?;
            s.SetMarginRight(o.margins.right)?;
            s.SetMarginBottom(o.margins.bottom)?;
            s.SetMarginLeft(o.margins.left)?;
            s.SetShouldPrintBackgrounds(o.backgrounds)?;
            s.SetShouldPrintHeaderAndFooter(false)?;
            Ok(s)
        }
    }
}
