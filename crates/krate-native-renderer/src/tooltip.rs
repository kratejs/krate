//! The tooltip of a window: the `title` of what the pointer rests on. A system
//! with tooltips of its own shows it itself; otherwise it is drawn in a surface.

use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::Scheme;
use krate_native_platform::layout::Rect;

use crate::input::Win;
use crate::native::core;
use crate::popup::{self, Sheet};
use crate::window::SurfaceKind;

/// How long the pointer rests before the tooltip shows, as in browsers.
const DELAY: Duration = Duration::from_millis(500);
/// The widest one, in the pixels of a page.
const WIDEST: u32 = 360;

#[derive(Default)]
pub struct Tip {
    /// What it says for where the pointer is, also after it was put away.
    text: Option<String>,
    due: Option<Instant>,
    shown: Option<Sheet>,
}

impl Win {
    /// The pointer is over something with this text, or with none.
    pub fn tip_over(&self, text: Option<String>) {
        if self.os.tooltip(text.as_deref()) {
            return;
        }
        let mut tip = self.tip.borrow_mut();
        if tip.text != text {
            tip.shown = None;
            tip.due = text.as_ref().map(|_| Instant::now() + DELAY);
            tip.text = text;
        }
    }

    /// Something else happens: it goes, and stays away until the pointer is over
    /// something else.
    pub fn tip_away(&self) {
        let mut tip = self.tip.borrow_mut();
        tip.shown = None;
        tip.due = None;
    }

    /// Shows it when its time has come. The result is when that is.
    pub fn tip_tick(&self, now: Instant) -> Option<Instant> {
        let text = {
            let mut tip = self.tip.borrow_mut();
            match tip.due {
                Some(due) if due <= now => tip.due = None,
                due => return due,
            }
            tip.text.clone()?
        };
        let sheet = self.tip_sheet(&text);
        self.tip.borrow_mut().shown = sheet;
        None
    }

    fn tip_sheet(&self, text: &str) -> Option<Sheet> {
        let core = core()?;
        let (x, y) = core.native.toolkit.pointer()?;
        let area = popup::work_area(x, y);
        let scale = self.os.scale() as f32;
        let scheme = core.native.scheme();
        let max = (
            ((area[2] as f32 / scale) as u32).clamp(64, WIDEST),
            ((area[3] as f32 / scale) as u32).max(64),
        );
        let mut doc = popup::load(&html(text, scheme), max, scale, scheme);
        let node = doc.select("#t")?;
        let rect = doc.rect(node)?;
        let width = (rect[2].ceil() as u32).clamp(1, max.0);
        let height = (rect[3].ceil() as u32).clamp(1, max.1);
        doc.set_viewport(width, height);
        let size = (
            (width as f32 * scale).round() as u32,
            (height as f32 * scale).round() as u32,
        );
        let below = (20.0 * scale) as i32;
        let pos = place((x, y), size, below, area);
        let at = Rect::new(pos.0, pos.1, size.0.cast_signed(), size.1.cast_signed());
        let os = core
            .native
            .toolkit
            .surface(SurfaceKind::Tip, Some(&*self.os), at, "")?;
        let mut sheet = Sheet {
            os: Rc::clone(&os),
            pos,
            size,
            scale,
            doc,
        };
        sheet.paint();
        Some(sheet)
    }

    /// The system lost what the surface showed.
    pub fn tip_paint(&self, surface: u64) {
        if let Some(sheet) = &mut self.tip.borrow_mut().shown
            && sheet.os.id() == surface
        {
            sheet.paint();
        }
    }
}

fn html(text: &str, scheme: Scheme) -> String {
    let p = popup::palette(scheme);
    let mut escaped = String::new();
    popup::esc(text, &mut escaped);
    format!(
        "<!doctype html><style>html,body{{margin:0;padding:0;overflow:hidden;background:{bg}}}\
body{{font:12px/16px system-ui,sans-serif;color:{fg}}}\
#t{{display:inline-block;box-sizing:border-box;padding:3px 8px;border:1px solid {border};\
white-space:pre-wrap;overflow-wrap:anywhere}}</style><div id=t>{escaped}</div>",
        bg = p.bg,
        fg = p.fg,
        border = p.border,
    )
}

/// Under the pointer, or above it when there is no room, and inside the screen.
fn place((x, y): (i32, i32), size: (u32, u32), below: i32, area: [i32; 4]) -> (i32, i32) {
    let (w, h) = (size.0.cast_signed(), size.1.cast_signed());
    let [left, top, width, height] = area;
    let x = x.min(left + width - w).max(left);
    let under = y + below;
    let y = if under + h > top + height {
        y - h - 4
    } else {
        under
    };
    (x, y.max(top))
}

#[cfg(test)]
mod tests {
    use super::place;

    #[test]
    fn it_stays_on_the_screen() {
        let area = [0, 0, 800, 600];
        assert_eq!(place((10, 10), (100, 20), 20, area), (10, 30));
        assert_eq!(place((790, 590), (100, 20), 20, area), (700, 566));
    }
}
