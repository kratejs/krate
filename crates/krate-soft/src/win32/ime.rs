//! Input methods, through IMM.
//!
//! IMM and not TSF: every input method of Windows still works through it, the ones
//! made for TSF by a layer of the system, and what TSF adds, reading the text around
//! the caret, is what the renderer cannot give yet.
#![allow(unsafe_code)]

use std::cell::Cell;

use krate_native_renderer::window::Ime;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, CPS_COMPLETE, GCS_COMPATTR,
    GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR, HIMC, IACE_DEFAULT, IME_COMPOSITION_STRING,
    ISC_SHOWUICOMPOSITIONWINDOW, ImmAssociateContextEx, ImmGetCompositionStringW, ImmGetContext,
    ImmNotifyIME, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
    NI_COMPOSITIONSTR,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_SETCONTEXT,
    WM_IME_STARTCOMPOSITION,
};

use super::compose::preedit;

/// The input context of a window while something is done with it.
struct Context(HWND, HIMC);

impl Context {
    fn of(w: HWND) -> Option<Self> {
        // SAFETY: called on the thread of the window.
        let context = unsafe { ImmGetContext(w) };
        (!context.is_invalid()).then_some(Self(w, context))
    }

    fn bytes(&self, what: IME_COMPOSITION_STRING) -> Vec<u8> {
        // SAFETY: the first call asks for the length, the second fills as much.
        unsafe {
            let size = ImmGetCompositionStringW(self.1, what, None, 0);
            let Ok(size @ 1..) = usize::try_from(size) else {
                return Vec::new();
            };
            let mut out = vec![0u8; size];
            let to = Some(out.as_mut_ptr().cast());
            let size = ImmGetCompositionStringW(self.1, what, to, size as u32);
            out.truncate(usize::try_from(size).unwrap_or(0));
            out
        }
    }

    fn text(&self, what: IME_COMPOSITION_STRING) -> Vec<u16> {
        let bytes = self.bytes(what);
        let units = bytes.as_chunks::<2>().0.iter();
        units.map(|b| u16::from_le_bytes(*b)).collect()
    }

    /// Shows the candidates below the caret and not over it.
    fn place(&self, [x, y, width, height]: [f64; 4]) {
        let (x, y) = (x.round() as i32, y.round() as i32);
        let (width, height) = (width.ceil().max(1.0) as i32, height.ceil().max(1.0) as i32);
        let area = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        let candidates = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_EXCLUDE,
            ptCurrentPos: POINT { x, y },
            rcArea: area,
        };
        let composition = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: POINT { x, y },
            rcArea: area,
        };
        // SAFETY: the structures are complete. Some methods look at one of them,
        // some at the other.
        unsafe {
            let _ = ImmSetCandidateWindow(self.1, &raw const candidates);
            let _ = ImmSetCompositionWindow(self.1, &raw const composition);
        }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: goes with the call that got it.
        let _ = unsafe { ImmReleaseContext(self.0, self.1) };
    }
}

#[derive(Default)]
pub struct Composing {
    caret: Cell<Option<[f64; 4]>>,
    composing: Cell<bool>,
}

impl Composing {
    /// A new window has no text field, and its keys are no text.
    pub fn new(w: HWND) -> Self {
        // SAFETY: called on the thread of the window.
        let _ = unsafe { ImmAssociateContextEx(w, HIMC::default(), 0) };
        Self::default()
    }

    /// Whether keys go to a text field, and where its caret is.
    pub fn set_caret(&self, w: HWND, caret: Option<[f64; 4]>) {
        let before = self.caret.replace(caret);
        match (before, caret) {
            (None, Some(_)) => {
                // SAFETY: as above.
                let _ = unsafe { ImmAssociateContextEx(w, HIMC::default(), IACE_DEFAULT) };
            }
            (Some(_), None) => {
                if let Some(context) = Context::of(w).filter(|_| self.composing.get()) {
                    // What was composed stays in the field that had it.
                    // SAFETY: the context is that of the window.
                    let _ = unsafe { ImmNotifyIME(context.1, NI_COMPOSITIONSTR, CPS_COMPLETE, 0) };
                }
                // SAFETY: as above.
                let _ = unsafe { ImmAssociateContextEx(w, HIMC::default(), 0) };
            }
            _ => {}
        }
        if let (Some(caret), Some(context)) = (caret, Context::of(w)) {
            context.place(caret);
        }
    }

    /// Handles a message of an input method. `None` for others.
    pub fn handle(
        &self,
        w: HWND,
        message: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> Option<(LRESULT, Vec<Ime>)> {
        let mut said = Vec::new();
        let done = LRESULT(0);
        match message {
            WM_IME_SETCONTEXT => {
                // The page shows the composition, Windows the candidates.
                let shows = lp.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize);
                // SAFETY: the arguments of the message, with one bit less.
                let answer = unsafe { DefWindowProcW(w, message, wp, LPARAM(shows)) };
                return Some((answer, said));
            }
            WM_IME_STARTCOMPOSITION => {
                self.composing.set(true);
                if let (Some(caret), Some(context)) = (self.caret.get(), Context::of(w)) {
                    context.place(caret);
                }
            }
            WM_IME_COMPOSITION => {
                let what = lp.0 as u32;
                let context = Context::of(w)?;
                if what & GCS_RESULTSTR.0 != 0 {
                    let text = String::from_utf16_lossy(&context.text(GCS_RESULTSTR));
                    said.push(Ime::Commit(text));
                    // The end that follows brings nothing new.
                    self.composing.set(false);
                }
                if what & GCS_COMPSTR.0 != 0 {
                    let units = context.text(GCS_COMPSTR);
                    let clauses = context.bytes(GCS_COMPATTR);
                    // SAFETY: only asks for a number.
                    let caret =
                        unsafe { ImmGetCompositionStringW(context.1, GCS_CURSORPOS, None, 0) };
                    let caret = usize::try_from(caret & 0xffff).unwrap_or(0);
                    let (text, marked) = preedit(&units, &clauses, caret);
                    self.composing.set(!text.is_empty());
                    said.push(Ime::Preedit(text, marked));
                } else if what == 0 {
                    // It was given up.
                    said.push(Ime::Preedit(String::new(), None));
                }
            }
            WM_IME_ENDCOMPOSITION => {
                if self.composing.replace(false) {
                    said.push(Ime::Preedit(String::new(), None));
                }
            }
            _ => return None,
        }
        Some((done, said))
    }
}
