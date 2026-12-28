//! Message dialogs the renderer draws itself: a small document on a surface that
//! belongs to a window.
//!
//! A dialog has a message, an optional detail, buttons, and for `prompt` a text
//! field. Tab and the arrows move between the buttons, Enter and Space press the
//! one that has the focus, at first the default one, and Escape and the close
//! button dismiss it. While a dialog is open its window takes no input.
//!
//! `alert`, `confirm` and `prompt` of a page open the same dialog and wait for it
//! on the main thread ([`of_page`]).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use krate_doc::ax::Action as Asked;
use krate_doc::{MOD_SHIFT, NodeId, Scheme};
use krate_native_platform::dialog::{Answer, MessageDialog, MessageKind, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::{ViewRef, WindowRef};

use crate::access::Shown;
use crate::input::Win;
use crate::native::{Events, core, run_jobs};
use crate::popup::{
    Sheet, entry_at, entry_of, entry_rects, esc, load, palette, set_class, work_area,
};
use crate::window::{SurfaceEvent, SurfaceKind};

/// In pixels of a page.
const WIDTH: u32 = 440;
/// How often the main thread looks at its jobs while a page waits.
const STEP: Duration = Duration::from_millis(50);

struct Spec<'a> {
    kind: MessageKind,
    title: &'a str,
    message: &'a str,
    detail: &'a str,
    buttons: Vec<String>,
    default: usize,
    /// The text a `prompt` starts with.
    prompt: Option<&'a str>,
}

/// Who waits for a dialog.
enum Waiting {
    App(Answer<Pressed>),
    /// The page looks here.
    Page(Option<(Pressed, String)>),
}

struct Dialog {
    sheet: Sheet,
    window: Option<WindowRef>,
    waiting: Waiting,
    count: usize,
    focus: usize,
    rects: Vec<Option<[f64; 4]>>,
    prompt: bool,
}

thread_local! {
    static DIALOGS: RefCell<Vec<Dialog>> = const { RefCell::new(Vec::new()) };
}

fn with_all<T>(f: impl FnOnce(&mut Vec<Dialog>) -> T) -> T {
    DIALOGS.with(|d| f(&mut d.borrow_mut()))
}

fn html(spec: &Spec, buttons: &[String], focus: usize, scheme: Scheme) -> String {
    let p = palette(scheme);
    let accent = match spec.kind {
        MessageKind::Warning => "#e5a50a",
        MessageKind::Error => "#c01c28",
        _ => "#3584e4",
    };
    let glyph = match spec.kind {
        MessageKind::Warning | MessageKind::Error => "!",
        MessageKind::Question => "?",
        _ => "i",
    };
    let mut out = format!(
        "<!doctype html><html><head><style>\
html,body{{margin:0;padding:0;background:{bg};overflow:hidden}}\
body{{font:13px/18px system-ui,sans-serif;color:{fg}}}\
#m{{box-sizing:border-box;width:100%;padding:18px 18px 14px}}\
.row{{display:flex;align-items:flex-start}}\
.icon{{flex:none;width:32px;height:32px;border-radius:50%;background:{accent};color:#fff;font:bold 20px/32px system-ui,sans-serif;text-align:center;margin-right:14px}}\
.txt{{flex:1 1 auto;min-width:0}}\
.msg{{font-weight:bold;white-space:pre-wrap;overflow-wrap:anywhere}}\
.det{{margin-top:6px;white-space:pre-wrap;overflow-wrap:anywhere}}\
#in{{display:block;box-sizing:border-box;width:100%;margin-top:12px;padding:4px 6px;font:13px/18px system-ui,sans-serif;color:{fg};background:{bg};border:1px solid {border};border-radius:4px}}\
.btns{{display:flex;justify-content:flex-end;margin-top:16px}}\
.b{{margin-left:8px;min-width:72px;box-sizing:border-box;padding:5px 14px;text-align:center;border:1px solid {border};border-radius:5px;background:{hover}}}\
.on{{border-color:{accent};outline:2px solid {accent};outline-offset:-1px}}\
</style></head><body><div id=\"m\" role=\"alertdialog\" aria-modal=\"true\" aria-describedby=\"msg det\" aria-label=\"",
        bg = p.bg,
        fg = p.fg,
        border = p.border,
        hover = p.hover,
    );
    let named = !spec.title.is_empty();
    esc(if named { spec.title } else { spec.message }, &mut out);
    out.push_str("\"><div class=\"row\"><div class=\"icon\" aria-hidden=\"true\">");
    out.push_str(glyph);
    out.push_str("</div><div class=\"txt\"><div id=\"msg\" class=\"msg\">");
    esc(spec.message, &mut out);
    out.push_str("</div>");
    if !spec.detail.is_empty() {
        out.push_str("<div id=\"det\" class=\"det\">");
        esc(spec.detail, &mut out);
        out.push_str("</div>");
    }
    if let Some(text) = &spec.prompt {
        out.push_str("<input id=\"in\" type=\"text\" aria-labelledby=\"msg\" value=\"");
        esc(text, &mut out);
        out.push_str("\">");
    }
    out.push_str("</div></div><div class=\"btns\">");
    for (i, label) in buttons.iter().enumerate() {
        out.push_str(&format!(
            "<div id=\"i{i}\" role=\"button\" class=\"b{}\">",
            if i == focus { " on" } else { "" }
        ));
        esc(label, &mut out);
        out.push_str("</div>");
    }
    out.push_str("</div></div></body></html>");
    out
}

/// Opens a dialog over a window, or in the middle of the display. The result is
/// its surface.
fn open(window: Option<&Rc<Win>>, spec: &Spec<'_>, waiting: Waiting) -> Result<u64, Waiting> {
    let Some(core) = core() else {
        return Err(waiting);
    };
    let scheme = core.native.scheme();
    let scale = window.map_or(1.0, |w| w.os.scale() as f32);
    let focus = spec.default.min(spec.buttons.len() - 1);
    let text = html(spec, &spec.buttons, focus, scheme);
    let mut doc = load(&text, (WIDTH, 2000), scale, scheme);
    let tall = doc.select("#m").and_then(|m| doc.rect(m));
    let height = tall.map_or(140, |r| r[3].ceil() as u32).clamp(80, 1200);
    doc.set_viewport(WIDTH, height);
    doc.resolve();
    let rects = entry_rects(&doc, spec.buttons.len());
    if let Some(field) = doc.select("#in") {
        doc.focus(field);
        // Typing replaces the text it starts with, as in a browser.
        let inner = doc.inner_mut();
        inner.with_text_input(field, |mut driver| driver.select_all());
    }
    let device = |v: u32| (v as f32 * scale).round() as u32;
    let size = (device(WIDTH), device(height));
    let shown = window.filter(|w| !w.offscreen);
    let over = shown.and_then(|w| {
        let ((x, y), (w, h)) = (w.os.origin()?, w.os.size());
        Some([x, y, w.cast_signed(), h.cast_signed()])
    });
    let [x, y, w, h] = over.unwrap_or_else(|| work_area(0, 0));
    let (width, height) = (size.0.cast_signed(), size.1.cast_signed());
    let pos = (x + (w - width) / 2, y + (h - height) / 2);
    let at = Rect::new(pos.0, pos.1, width, height);
    let owner = shown.map(|w| &*w.os);
    let kind = SurfaceKind::Dialog;
    let Some(os) = core.native.toolkit.surface(kind, owner, at, spec.title) else {
        return Err(waiting);
    };
    let id = os.id();
    let mut dialog = Dialog {
        sheet: Sheet {
            os,
            pos,
            size,
            scale,
            doc,
        },
        window: window.map(|w| w.id),
        waiting,
        count: spec.buttons.len(),
        focus,
        rects,
        prompt: spec.prompt.is_some(),
    };
    dialog.sheet.paint();
    dialog.sheet.os.focus();
    with_all(|all| all.push(dialog));
    Ok(id)
}

/// Shows a dialog of the app.
pub fn show(parent: Option<Rc<Win>>, dialog: &MessageDialog, answer: Answer<Pressed>) {
    if let Some(core) = core()
        && let Some(system) = core.native.toolkit.dialogs()
    {
        let over = parent.as_ref().filter(|w| !w.offscreen).map(|w| &*w.os);
        system.message(over, dialog, answer);
        return;
    }
    // One without a parent still belongs to the app.
    let parent = parent.or_else(|| core()?.native.any_window());
    let spec = Spec {
        kind: dialog.kind,
        title: &dialog.title,
        message: &dialog.message,
        detail: &dialog.detail,
        buttons: if dialog.buttons.is_empty() {
            vec!["OK".into()]
        } else {
            dialog.buttons.clone()
        },
        default: if dialog.default < dialog.buttons.len() {
            dialog.default
        } else {
            0
        },
        prompt: None,
    };
    if let Err(Waiting::App(answer)) = open(parent.as_ref(), &spec, Waiting::App(answer)) {
        eprintln!("krate: a dialog could not be shown: {}", dialog.message);
        answer(None);
    }
}

/// `alert` (0), `confirm` (1) or `prompt` (2) of a page: whether it was accepted,
/// and the text. `None` when no dialog can be shown. The rest of the app goes on
/// while the page waits.
pub fn of_page(view: ViewRef, kind: u8, message: &str, text: &str) -> Option<(bool, String)> {
    let app = core()?;
    let window = app.view(view).ok()?.0.handle.clone();
    if window.offscreen {
        return None;
    }
    let button = |b: &str| b.to_owned();
    if let Some(system) = app.native.toolkit.dialogs().filter(|d| d.asks()) {
        let mut buttons = vec![button("OK")];
        if kind != 0 {
            buttons.push(button("Cancel"));
        }
        let dialog = MessageDialog {
            kind: MessageKind::Info,
            message: message.to_owned(),
            buttons,
            ..MessageDialog::default()
        };
        let (pressed, text) = system.ask(&dialog, (kind == 2).then_some(text));
        return Some((kind == 0 || pressed == Some(0), text));
    }
    let spec = Spec {
        kind: if kind == 0 {
            MessageKind::Info
        } else {
            MessageKind::Question
        },
        title: "",
        message,
        detail: "",
        buttons: if kind == 0 {
            vec![button("OK")]
        } else {
            vec![button("Cancel"), button("OK")]
        },
        default: usize::from(kind != 0),
        prompt: (kind == 2).then_some(text),
    };
    let id = open(Some(&window), &spec, Waiting::Page(None)).ok()?;
    let toolkit = app.native.toolkit.clone();
    let (pressed, text) = loop {
        let state = with_all(|all| {
            let at = all.iter().position(|d| d.sheet.os.id() == id)?;
            let done = matches!(all[at].waiting, Waiting::Page(Some(_)));
            Some(done.then(|| all.remove(at)))
        });
        match state {
            Some(Some(Dialog {
                waiting: Waiting::Page(Some(answer)),
                ..
            })) => break answer,
            Some(None) if !app.native.ended.get() => {
                window.speak();
                toolkit.wait(&Events, STEP);
                run_jobs(&app);
            }
            // The window closed, or the app ends.
            _ => {
                with_all(|all| all.retain(|d| d.sheet.os.id() != id));
                break (None, String::new());
            }
        }
    };
    Some((kind == 0 || pressed == Some(1), text))
}

impl Dialog {
    fn set_focus(&mut self, to: usize) {
        if to != self.focus {
            set_class(&mut self.sheet.doc, self.focus, "on", false);
            set_class(&mut self.sheet.doc, to, "on", true);
            self.focus = to;
            self.sheet.paint();
        }
    }

    fn text(&self) -> String {
        let field = self.sheet.doc.select("#in");
        field
            .and_then(|n| self.sheet.doc.value(n))
            .unwrap_or_default()
    }

    /// What the event answers, if it does.
    fn input(&mut self, event: &SurfaceEvent) -> Option<Pressed> {
        let next = (self.focus + 1) % self.count;
        let before = (self.focus + self.count - 1) % self.count;
        match event {
            SurfaceEvent::Paint => self.sheet.paint(),
            SurfaceEvent::Close => return Some(None),
            SurfaceEvent::Up(x, y, 1) => {
                // The window manager may have moved it.
                let (ox, oy) = self.sheet.os.origin().unwrap_or(self.sheet.pos);
                let s = f64::from(self.sheet.scale);
                let (x, y) = (f64::from(x - ox) / s, f64::from(y - oy) / s);
                return entry_at(&self.rects, x, y).map(Some);
            }
            SurfaceEvent::Key(key, mods) => match key.as_str() {
                "Escape" => return Some(None),
                "Enter" => return Some(Some(self.focus)),
                "Tab" if mods & MOD_SHIFT != 0 => self.set_focus(before),
                "Tab" => self.set_focus(next),
                key if self.prompt => {
                    self.sheet.doc.key_down(key, *mods, false);
                    self.sheet.doc.key_up(key, *mods);
                    self.sheet.doc.take_effects();
                    self.sheet.paint();
                }
                " " => return Some(Some(self.focus)),
                "ArrowRight" => self.set_focus(next),
                "ArrowLeft" => self.set_focus(before),
                _ => {}
            },
            _ => {}
        }
        None
    }
}

/// Input for a surface. True when it was that of a dialog.
pub fn surface_event(surface: u64, event: &SurfaceEvent) -> bool {
    answer(surface, |dialog| dialog.input(event))
}

/// Does something with a dialog and ends it when that answers it. True when there
/// is one.
fn answer(surface: u64, how: impl FnOnce(&mut Dialog) -> Option<Pressed>) -> bool {
    let answered = with_all(|all| {
        let at = all.iter().position(|d| d.sheet.os.id() == surface)?;
        let Some(pressed) = how(&mut all[at]) else {
            return Some(None);
        };
        let text = all[at].text();
        if let Waiting::Page(done) = &mut all[at].waiting {
            *done = Some((pressed, text));
            return Some(None);
        }
        Some(Some((all.remove(at), pressed)))
    });
    if let Some(Some((dialog, pressed))) = answered {
        let waiting = dialog.waiting;
        drop(dialog.sheet);
        if let Waiting::App(answer) = waiting {
            answer(pressed);
        }
        return true;
    }
    answered.is_some()
}

/// The open dialogs of a window with the numbers of their surfaces.
pub fn shown(window: WindowRef, look: &mut dyn FnMut(u64, Shown<'_>)) {
    let corner = core().and_then(|c| c.native.window(window)?.os.origin());
    with_all(|all| {
        for dialog in all.iter_mut().filter(|d| d.window == Some(window)) {
            let doc = &dialog.sheet.doc;
            let button = doc.select(&format!("#i{}", dialog.focus));
            let focus = doc.select("#in").or(button);
            let number = dialog.sheet.os.id();
            look(
                number,
                dialog
                    .sheet
                    .shown(corner.unwrap_or_default(), number, focus),
            );
        }
    });
}

/// What a screen reader asks for something in a dialog.
pub fn action(surface: u64, node: NodeId, action: &Asked) {
    let pressed = with_all(|all| {
        let dialog = all.iter_mut().find(|d| d.sheet.os.id() == surface)?;
        let button = entry_of(&dialog.sheet.doc, dialog.count, node);
        match (action, button) {
            (Asked::Press, Some(button)) => return Some(button),
            (Asked::Focus, Some(button)) => dialog.set_focus(button),
            (Asked::SetValue(text), None) if dialog.prompt => {
                if let Some(field) = dialog.sheet.doc.select("#in") {
                    krate_doc::dom::set_value(dialog.sheet.doc.inner_mut(), field, text);
                    dialog.sheet.paint();
                }
            }
            _ => {}
        }
        None
    });
    if let Some(button) = pressed {
        answer(surface, |_| Some(Some(button)));
    }
}

/// Whether a window has an open dialog and takes no input.
pub fn blocks(window: WindowRef) -> bool {
    with_all(|all| all.iter().any(|d| d.window == Some(window)))
}

/// The dialogs of a window go with it, dismissed.
pub fn window_closed(window: WindowRef) {
    let gone: Vec<Dialog> =
        with_all(|all| all.extract_if(.., |d| d.window == Some(window)).collect());
    for dialog in gone {
        if let Waiting::App(answer) = dialog.waiting {
            answer(None);
        }
    }
}

/// The app ends. Nobody is answered.
pub fn close_all() {
    let all = with_all(std::mem::take);
    drop(all);
}
