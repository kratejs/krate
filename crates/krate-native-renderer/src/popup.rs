//! Popups the renderer draws itself: the list of a select, context menus, the
//! menu bar of a window and its menus.
//!
//! A popup is a small document drawn by the same engine as a page, on a surface
//! of the window layer. The bar is a part of its window.
//!
//! One chain of popups is open at a time: a menu or a list, and the submenus
//! opened from it. While it is open the pointer and the keyboard are grabbed for
//! it, so a press outside dismisses it and the keys move in it. It also closes
//! on Escape, and when its window loses the focus, is resized or closes.
//!
//! The documents carry roles and labels (`role="menu"`, `menuitem`, `listbox`,
//! `option`, `aria-disabled`, `aria-checked`), of which the accessibility tree of
//! the window is made (`crate::access`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::ax::Action as Asked;
use krate_doc::picker::{Picked, Picker};
use krate_doc::tiles::Frame;
use krate_doc::{Doc, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT, NodeId, Scheme, SelectModel};
use krate_native_platform::dialog::FileDialog;
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::{
    ContextClick, ContextMode, ItemKind, ListEntry, PageCommand,
};
use krate_native_platform::{Event, ViewRef, WindowRef};

use crate::access::Shown;
use crate::input::Win;
use crate::menu::{
    Action, Item, accelerator_label, at_path, for_system, items as own_items, label, mark, nth,
    with_keys,
};
use crate::native::core;
use crate::net::outside;
use crate::view::View;
use crate::window::{self, SurfaceEvent, SurfaceKind};

/// How long a grab that failed waits for the next try.
const RETRY: Duration = Duration::from_millis(20);
/// The release of the press that opened a popup is no choice.
const OPENING: Duration = Duration::from_millis(300);
/// Letters typed within this time are one word.
const TYPING: Duration = Duration::from_millis(1000);
/// How far a step of the wheel scrolls a menu.
const STEP: f64 = 54.0;

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// A document on a surface.
pub struct Sheet {
    pub os: Rc<dyn window::Surface>,
    /// Pixels of the device on the screen.
    pub pos: (i32, i32),
    pub size: (u32, u32),
    pub scale: f32,
    pub doc: Doc,
}

impl Sheet {
    pub fn paint(&mut self) {
        self.doc.resolve();
        self.os.put(&self.doc.render_viewport());
    }

    /// For a screen reader, over a window whose content is at `corner`.
    pub fn shown(&mut self, corner: (i32, i32), document: u64, focus: Option<NodeId>) -> Shown<'_> {
        let pos = self.os.origin().unwrap_or(self.pos);
        Shown {
            document,
            focus,
            at: (f64::from(pos.0 - corner.0), f64::from(pos.1 - corner.1)),
            scale: f64::from(self.scale),
            doc: &mut self.doc,
        }
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.pos.0
            && y >= self.pos.1
            && x < self.pos.0 + self.size.0 as i32
            && y < self.pos.1 + self.size.1 as i32
    }

    /// A point of the root window in the document's CSS pixels.
    fn css(&self, x: i32, y: i32) -> (f64, f64) {
        (
            (x - self.pos.0) as f64 / self.scale as f64,
            (y - self.pos.1) as f64 / self.scale as f64,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryKind {
    Item,
    Separator,
    /// The label of a group of options.
    Heading,
    Submenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    None,
    Check(bool),
    Radio(bool),
}

#[derive(Clone, Debug)]
struct Entry {
    kind: EntryKind,
    label: String,
    accelerator: String,
    disabled: bool,
    mark: Mark,
    /// The index of an option.
    option: usize,
    children: Vec<Item>,
    mnemonic: Option<char>,
    /// An option inside a group.
    indent: bool,
    /// The chosen option of a select.
    current: bool,
}

impl Entry {
    fn selectable(&self) -> bool {
        !self.disabled && matches!(self.kind, EntryKind::Item | EntryKind::Submenu)
    }
}

fn entries(items: &[Item]) -> Vec<Entry> {
    items
        .iter()
        .map(|item| {
            let (text, mnemonic) = label(&item.label);
            Entry {
                kind: match item.kind {
                    ItemKind::Separator => EntryKind::Separator,
                    ItemKind::Submenu => EntryKind::Submenu,
                    _ => EntryKind::Item,
                },
                label: text,
                accelerator: accelerator_label(&item.accelerator),
                disabled: item.disabled,
                mark: match item.kind {
                    ItemKind::Check => Mark::Check(item.checked),
                    ItemKind::Radio => Mark::Radio(item.checked),
                    _ => Mark::None,
                },
                option: 0,
                children: item.children.clone(),
                mnemonic,
                indent: false,
                current: false,
            }
        })
        .collect()
}

pub fn esc(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

pub struct Palette {
    pub bg: &'static str,
    pub fg: &'static str,
    pub border: &'static str,
    pub hover: &'static str,
    pub dim: &'static str,
}

pub fn palette(scheme: Scheme) -> Palette {
    match scheme {
        Scheme::Light => Palette {
            bg: "#ffffff",
            fg: "#1f1f1f",
            border: "#c4c4c4",
            hover: "#e4e7ec",
            dim: "#9a9a9a",
        },
        Scheme::Dark => Palette {
            bg: "#2b2b2e",
            fg: "#f0f0f0",
            border: "#101012",
            hover: "#46464c",
            dim: "#808084",
        },
    }
}

fn style(scheme: Scheme) -> String {
    let p = palette(scheme);
    format!(
        "html,body{{margin:0;padding:0;background:{bg};overflow:hidden}}\
body{{font:13px/18px system-ui,sans-serif;color:{fg}}}\
#m{{display:inline-block;box-sizing:border-box;padding:4px 0;border:1px solid {border};background:{bg};white-space:nowrap}}\
.i{{display:flex;align-items:center;padding:3px 12px 3px 6px}}\
.k{{flex:none;width:16px;height:14px;position:relative}}\
.c{{position:absolute;left:5px;top:1px;width:4px;height:8px;border:solid {fg};border-width:0 2px 2px 0;transform:rotate(45deg)}}\
.o{{position:absolute;left:4px;top:3px;width:8px;height:8px;border-radius:50%;background:{fg}}}\
.l{{flex:1 1 auto}}\
.a{{flex:none;margin-left:28px;color:{dim}}}\
.r{{flex:none;width:8px;height:8px;margin-left:10px;position:relative}}\
.s{{position:absolute;left:0;top:1px;width:4px;height:4px;border:solid {fg};border-width:2px 2px 0 0;transform:rotate(45deg)}}\
.d .s{{border-color:{dim}}}\
.on{{background:{hover}}}\
.d{{color:{dim}}}\
.d .c{{border-color:{dim}}}\
.d .o{{background:{dim}}}\
.sep{{height:1px;margin:4px 0;background:{border}}}\
.g{{padding:3px 12px 3px 6px;font-weight:bold}}\
.list .k,.list .r{{display:none}}\
.list .i{{padding-left:8px}}\
.list .in{{padding-left:20px}}\
.list .cur{{font-weight:bold}}\
#m.bar{{display:flex;width:100%;padding:0;border:0;border-bottom:1px solid {border}}}\
.t{{padding:4px 9px}}",
        bg = p.bg,
        fg = p.fg,
        border = p.border,
        hover = p.hover,
        dim = p.dim
    )
}

/// The document of a menu or a list.
fn menu_html(entries: &[Entry], list: bool, min_width: u32, scheme: Scheme) -> String {
    let mut html = String::from("<!doctype html><html><head><style>");
    html.push_str(&style(scheme));
    html.push_str("</style></head><body>");
    html.push_str(&format!(
        "<div id=\"m\" class=\"{}\" role=\"{}\" style=\"min-width:{}px\">",
        if list { "list" } else { "menu" },
        if list { "listbox" } else { "menu" },
        min_width
    ));
    for (i, entry) in entries.iter().enumerate() {
        match entry.kind {
            EntryKind::Separator => {
                html.push_str("<div class=\"sep\" role=\"separator\"></div>");
                continue;
            }
            EntryKind::Heading => {
                html.push_str(&format!(
                    "<div id=\"i{i}\" class=\"g{}\" role=\"group\" aria-label=\"",
                    if entry.disabled { " d" } else { "" }
                ));
                esc(&entry.label, &mut html);
                html.push_str("\">");
                esc(&entry.label, &mut html);
                html.push_str("</div>");
                continue;
            }
            EntryKind::Item | EntryKind::Submenu => {}
        }
        let role = match (list, entry.mark) {
            (true, _) => "option",
            (_, Mark::Check(_)) => "menuitemcheckbox",
            (_, Mark::Radio(_)) => "menuitemradio",
            _ => "menuitem",
        };
        html.push_str(&format!("<div id=\"i{i}\" class=\"i"));
        if entry.disabled {
            html.push_str(" d");
        }
        if entry.indent {
            html.push_str(" in");
        }
        if entry.current {
            html.push_str(" cur");
        }
        html.push_str(&format!("\" role=\"{role}\" aria-label=\""));
        esc(&entry.label, &mut html);
        html.push('"');
        if entry.disabled {
            html.push_str(" aria-disabled=\"true\"");
        }
        match entry.mark {
            Mark::Check(on) | Mark::Radio(on) => {
                html.push_str(&format!(" aria-checked=\"{on}\""));
            }
            Mark::None => {}
        }
        if list {
            html.push_str(&format!(" aria-selected=\"{}\"", entry.current));
        }
        if entry.kind == EntryKind::Submenu {
            html.push_str(" aria-haspopup=\"menu\"");
        }
        if !entry.accelerator.is_empty() {
            html.push_str(" aria-keyshortcuts=\"");
            esc(&entry.accelerator, &mut html);
            html.push('"');
        }
        html.push_str("><span class=\"k\">");
        match entry.mark {
            Mark::Check(true) => html.push_str("<span class=\"c\"></span>"),
            Mark::Radio(true) => html.push_str("<span class=\"o\"></span>"),
            _ => {}
        }
        html.push_str("</span><span class=\"l\">");
        if entry.label.is_empty() {
            // An empty option still has a line.
            html.push_str("&nbsp;");
        } else {
            esc(&entry.label, &mut html);
        }
        html.push_str("</span>");
        if !entry.accelerator.is_empty() {
            html.push_str("<span class=\"a\">");
            esc(&entry.accelerator, &mut html);
            html.push_str("</span>");
        }
        html.push_str("<span class=\"r\">");
        if entry.kind == EntryKind::Submenu {
            html.push_str("<span class=\"s\"></span>");
        }
        html.push_str("</span></div>");
    }
    html.push_str("</div></body></html>");
    html
}

fn bar_html(entries: &[Entry], scheme: Scheme) -> String {
    let mut html = String::from("<!doctype html><html><head><style>");
    html.push_str(&style(scheme));
    html.push_str("</style></head><body><div id=\"m\" class=\"bar\" role=\"menubar\">");
    for (i, entry) in entries.iter().enumerate() {
        html.push_str(&format!(
            "<div id=\"i{i}\" class=\"t{}\" role=\"menuitem\" aria-haspopup=\"menu\" aria-label=\"",
            if entry.disabled { " d" } else { "" }
        ));
        esc(&entry.label, &mut html);
        html.push_str("\">");
        esc(&entry.label, &mut html);
        html.push_str("</div>");
    }
    html.push_str("</div></body></html>");
    html
}

pub fn load(html: &str, viewport: (u32, u32), scale: f32, scheme: Scheme) -> Doc {
    let mut options = krate_doc::Options::new("", "popup.html");
    options.viewport = viewport;
    options.scale = scale;
    options.scheme = scheme;
    options.fonts = crate::page::fonts();
    options.scrollbars = crate::page::scrollbars();
    Doc::load(html, &options)
}

fn next_number() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The element of an entry.
fn entry_node(doc: &Doc, index: usize) -> Option<NodeId> {
    doc.select(&format!("#i{index}"))
}

/// The entry an element is, or is in.
pub fn entry_of(doc: &Doc, count: usize, node: NodeId) -> Option<usize> {
    let inside = |of: NodeId| {
        let up = |id: NodeId| doc.inner().get_node(id).and_then(|n| n.parent);
        std::iter::successors(Some(node), |id| up(*id)).any(|id| id == of)
    };
    (0..count).find(|i| entry_node(doc, *i).is_some_and(inside))
}

/// The rectangles of the entries in the document, by their index.
pub fn entry_rects(doc: &Doc, count: usize) -> Vec<Option<[f64; 4]>> {
    (0..count)
        .map(|i| {
            doc.select(&format!("#i{i}"))
                .and_then(|node| doc.rect(node))
        })
        .collect()
}

/// The entry at a place in a document.
pub fn entry_at(rects: &[Option<[f64; 4]>], x: f64, y: f64) -> Option<usize> {
    rects.iter().position(|rect| {
        rect.is_some_and(|r| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3])
    })
}

pub fn set_class(doc: &mut Doc, index: usize, class: &str, on: bool) {
    if let Some(node) = doc.select(&format!("#i{index}")) {
        doc.toggle_class(
            node,
            class,
            if on {
                krate_doc::ClassMode::Add
            } else {
                krate_doc::ClassMode::Remove
            },
        );
    }
}

/// How a popup lies to its anchor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    /// Under the anchor, aligned with its left edge; above when it does
    /// not fit under it.
    Below,
    /// Next to the anchor; on its other side when it does not fit.
    Beside,
}

/// Where a popup of `size` goes for an anchor rectangle, inside `area`.
/// All in device pixels on the root window.
pub fn place(anchor: [i32; 4], size: (u32, u32), beside: bool, area: [i32; 4]) -> (i32, i32) {
    let (w, h) = (size.0 as i32, size.1 as i32);
    let (ax, ay, aw, ah) = (anchor[0], anchor[1], anchor[2], anchor[3]);
    let right = area[0] + area[2];
    let bottom = area[1] + area[3];
    let (mut x, mut y);
    if beside {
        x = ax + aw;
        if x + w > right && ax - w >= area[0] {
            x = ax - w;
        }
        y = ay;
    } else {
        x = ax;
        y = ay + ah;
        if y + h > bottom && ay - h >= area[1] {
            y = ay - h;
        }
    }
    x = x.min(right - w).max(area[0]);
    y = y.min(bottom - h).max(area[1]);
    (x, y)
}

struct Level {
    surface: Sheet,
    entries: Vec<Entry>,
    rects: Vec<Option<[f64; 4]>>,
    active: Option<usize>,
    /// The entry of the level above that opened this one.
    parent: Option<usize>,
    /// How far the content is scrolled, and its height, in CSS pixels.
    scroll: f64,
    content: f64,
    list: bool,
}

impl Level {
    #[allow(clippy::too_many_arguments)]
    fn open(
        entries: Vec<Entry>,
        list: bool,
        anchor: [i32; 4],
        side: Side,
        min_width: u32,
        scale: f32,
        scheme: Scheme,
        owner: &Win,
    ) -> Option<Level> {
        let area = work_area(anchor[0], anchor[1]);
        let widest = ((area[2] as f32 / scale).floor() as u32).max(64);
        let html = menu_html(&entries, list, min_width.min(widest), scheme);
        let kind = if list {
            SurfaceKind::List
        } else {
            SurfaceKind::Menu
        };
        let mut level = Level::show(&html, kind, anchor, side, scale, scheme, owner)?;
        level.rects = entry_rects(&level.surface.doc, entries.len());
        level.entries = entries;
        level.list = list;
        Some(level)
    }

    /// A surface that holds the element `#m` of a document.
    fn show(
        html: &str,
        kind: SurfaceKind,
        anchor: [i32; 4],
        side: Side,
        scale: f32,
        scheme: Scheme,
        owner: &Win,
    ) -> Option<Level> {
        let area = work_area(anchor[0], anchor[1]);
        let max = (
            ((area[2] as f32 / scale).floor() as u32).max(64),
            ((area[3] as f32 / scale).floor() as u32).max(64),
        );
        let mut doc = load(html, max, scale, scheme);
        let menu = doc.select("#m")?;
        let rect = doc.rect(menu)?;
        let width = (rect[2].ceil() as u32).clamp(1, max.0);
        let content = rect[3].ceil();
        let height = (content as u32).clamp(1, max.1);
        doc.set_viewport(width, height);
        doc.resolve();
        let size = (
            (width as f32 * scale).round() as u32,
            (height as f32 * scale).round() as u32,
        );
        let pos = place(anchor, size, side == Side::Beside, area);
        let at = Rect::new(pos.0, pos.1, size.0.cast_signed(), size.1.cast_signed());
        let toolkit = core()?.native.toolkit.clone();
        let os = toolkit.surface(kind, Some(&*owner.os), at, "")?;
        Some(Level {
            surface: Sheet {
                os,
                pos,
                size,
                scale,
                doc,
            },
            entries: Vec::new(),
            rects: Vec::new(),
            active: None,
            parent: None,
            scroll: 0.0,
            content,
            list: true,
        })
    }

    fn set_active(&mut self, to: Option<usize>) -> bool {
        if self.active == to {
            return false;
        }
        if let Some(old) = self.active {
            set_class(&mut self.surface.doc, old, "on", false);
        }
        if let Some(new) = to {
            set_class(&mut self.surface.doc, new, "on", true);
        }
        self.active = to;
        if let Some(index) = to {
            self.reveal(index);
        }
        true
    }

    /// Scrolls so that an entry is in view.
    fn reveal(&mut self, index: usize) {
        let Some(Some(rect)) = self.rects.get(index) else {
            return;
        };
        let (_, vh) = self.surface.doc.viewport();
        let vh = vh as f64;
        let mut to = self.scroll;
        if rect[1] < to {
            to = rect[1];
        } else if rect[1] + rect[3] > to + vh {
            to = rect[1] + rect[3] - vh;
        }
        self.scroll_to(to);
    }

    fn scroll_to(&mut self, to: f64) {
        let (_, vh) = self.surface.doc.viewport();
        let to = to.clamp(0.0, (self.content - vh as f64).max(0.0));
        if to != self.scroll {
            self.scroll = to;
            self.surface.doc.scroll_viewport_to(0.0, to);
        }
    }

    /// The entry at a point of the root window.
    fn entry_at(&self, x: i32, y: i32) -> Option<usize> {
        if !self.surface.contains(x, y) {
            return None;
        }
        let (cx, cy) = self.surface.css(x, y);
        entry_at(&self.rects, cx, cy + self.scroll)
    }

    /// The rectangle of an entry on the root window, in device pixels.
    fn entry_rect(&self, index: usize) -> [i32; 4] {
        let s = self.surface.scale as f64;
        let r = self.rects.get(index).copied().flatten().unwrap_or([0.0; 4]);
        [
            self.surface.pos.0 + (r[0] * s).round() as i32,
            self.surface.pos.1 + ((r[1] - self.scroll) * s).round() as i32,
            (r[2] * s).round() as i32,
            (r[3] * s).round() as i32,
        ]
    }

    fn step(&self, from: Option<usize>, forward: bool, wrap: bool) -> Option<usize> {
        let n = self.entries.len();
        if n == 0 {
            return None;
        }
        let mut at = match from {
            Some(i) => i as isize + if forward { 1 } else { -1 },
            None if forward => 0,
            None => n as isize - 1,
        };
        for _ in 0..n {
            if at < 0 || at >= n as isize {
                if !wrap {
                    return None;
                }
                at = if forward { 0 } else { n as isize - 1 };
            }
            if self.entries[at as usize].selectable() {
                return Some(at as usize);
            }
            at += if forward { 1 } else { -1 };
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    /// The menu of the entry of the bar with this index.
    Bar(usize),
    /// A menu the app popped up.
    Popup,
    /// The context menu of a view.
    Context(ViewRef),
}

#[derive(Clone, Debug, PartialEq)]
enum Owner {
    Select { view: ViewRef, node: NodeId },
    Date { view: ViewRef, node: NodeId },
    Menu { source: Source, items: Vec<Item> },
}

/// The open popup with its submenus.
struct Chain {
    owner: Owner,
    /// The window it belongs to.
    window: Rc<Win>,
    scale: f32,
    scheme: Scheme,
    levels: Vec<Level>,
    grabbed: bool,
    opened: Instant,
    /// A button went down in the chain since it opened.
    pressed: bool,
    typed: (String, Option<Instant>),
    /// The open picker of a date field, whose document is the only level.
    picker: Option<Picker>,
}

/// The menu bar of a window, drawn above its views.
pub struct Bar {
    doc: Doc,
    /// Bars that take the place of one another have different ones.
    number: u64,
    drawn: Option<Rc<Frame>>,
    items: Vec<Item>,
    entries: Vec<Entry>,
    rects: Vec<Option<[f64; 4]>>,
    active: Option<usize>,
    /// Pixels of the window.
    height: u32,
    scale: f32,
}

#[derive(Default)]
struct State {
    chain: Option<Chain>,
}

/// What the handling of an event came to, done after the state is released:
/// it calls into pages and the host.
enum Outcome {
    None,
    /// The user chose an option.
    Select {
        view: ViewRef,
        node: NodeId,
        index: usize,
    },
    /// The user chose a value of a date field.
    Date {
        view: ViewRef,
        node: NodeId,
        value: String,
    },
    /// The item at a path was activated.
    Item {
        window: Rc<Win>,
        source: Source,
        path: Vec<usize>,
        action: Action,
        checked: bool,
    },
}

impl Bar {
    pub fn height(&self) -> i32 {
        (self.height as f32 * self.scale).round() as i32
    }

    pub fn frame(&mut self) -> Rc<Frame> {
        if let Some(frame) = &self.drawn {
            return frame.clone();
        }
        self.doc.resolve();
        let frame = Rc::new(self.doc.record());
        self.drawn.insert(frame).clone()
    }

    fn lay_out(&mut self, width: u32, scale: f32) {
        self.scale = scale;
        self.doc.set_scale(scale);
        let width = (width as f32 / scale).round() as u32;
        self.doc.set_viewport(width.max(1), self.height);
        self.doc.resolve();
        self.rects = entry_rects(&self.doc, self.entries.len());
        self.drawn = None;
    }

    fn set_active(&mut self, to: Option<usize>) {
        if self.active == to {
            return;
        }
        if let Some(old) = self.active {
            set_class(&mut self.doc, old, "on", false);
        }
        if let Some(new) = to {
            set_class(&mut self.doc, new, "on", true);
        }
        self.active = to;
        self.drawn = None;
    }

    /// For a screen reader.
    pub fn shown(&mut self) -> Shown<'_> {
        let active = self.active.and_then(|i| entry_node(&self.doc, i));
        Shown {
            document: self.number,
            focus: active,
            at: (0.0, 0.0),
            scale: f64::from(self.scale),
            doc: &mut self.doc,
        }
    }

    /// The entry at a place in the window.
    fn entry_at(&self, x: f64, y: f64) -> Option<usize> {
        let s = f64::from(self.scale);
        entry_at(&self.rects, x / s, y / s)
    }

    /// Where the menu of an entry goes, for a window at a place on the screen.
    fn anchor(&self, (ox, oy): (i32, i32), index: usize) -> Option<[i32; 4]> {
        let s = f64::from(self.scale);
        let r = self.rects.get(index).copied().flatten()?;
        Some([
            ox + (r[0] * s).round() as i32,
            oy + (r[1] * s).round() as i32,
            (r[2] * s).round() as i32,
            self.height(),
        ])
    }
}

fn light(window: &Win, entry: Option<usize>) {
    if let Some(bar) = &mut *window.bar.borrow_mut() {
        bar.set_active(entry);
        window.os.redraw();
    }
}

fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn dismiss(state: &mut State) {
    let Some(chain) = state.chain.take() else {
        return;
    };
    if chain.grabbed {
        chain.levels[0].surface.os.ungrab();
    }
    if chain.bar_entry().is_some() {
        light(&chain.window, None);
    }
}

fn dismiss_if(wanted: impl FnOnce(&Chain) -> bool) {
    with_state(|state| {
        if state.chain.as_ref().is_some_and(wanted) {
            dismiss(state);
        }
    });
}

/// Something happened to a window that ends its popup.
pub fn dismiss_in(window: WindowRef) {
    dismiss_if(|c| c.window.id == window);
}

/// A view is gone.
pub fn dismiss_of(view: ViewRef) {
    dismiss_if(|c| match &c.owner {
        Owner::Select { view: v, .. } | Owner::Date { view: v, .. } => *v == view,
        Owner::Menu { source, .. } => *source == Source::Context(view),
    });
}

pub fn close_all() {
    with_state(dismiss);
}

/// The free part of the display at a point: x, y, width and height.
pub fn work_area(x: i32, y: i32) -> [i32; 4] {
    let area = core().map(|c| c.native.toolkit.work_area(x, y));
    area.map_or([0, 0, 1280, 800], |r| [r.x, r.y, r.width, r.height])
}

fn start(state: &mut State, owner: Owner, window: &Rc<Win>, scale: f32, mut level: Level) {
    dismiss(state);
    level.surface.paint();
    let grabbed = level.surface.os.grab();
    let bar = match owner {
        Owner::Menu {
            source: Source::Bar(entry),
            ..
        } => Some(entry),
        _ => None,
    };
    state.chain = Some(Chain {
        owner,
        window: window.clone(),
        scale,
        scheme: scheme(),
        levels: vec![level],
        grabbed,
        opened: Instant::now(),
        pressed: false,
        typed: (String::new(), None),
        picker: None,
    });
    if bar.is_some() {
        light(window, bar);
    }
}

fn scheme() -> Scheme {
    core().map_or(Scheme::Light, |c| c.native.scheme())
}

/// Opens a menu at a rectangle on the screen, with its `first` item chosen when
/// the keyboard asked for it.
fn show(
    state: &mut State,
    source: Source,
    window: &Rc<Win>,
    items: Vec<Item>,
    anchor: [i32; 4],
    first: bool,
) -> bool {
    if items.is_empty() {
        return false;
    }
    let scale = window.os.scale() as f32;
    let list = entries(&items);
    let level = Level::open(list, false, anchor, Side::Below, 0, scale, scheme(), window);
    let Some(mut level) = level else {
        eprintln!("krate: a menu could not be shown");
        return false;
    };
    if first {
        let to = level.step(None, true, false);
        level.set_active(to);
    }
    start(state, Owner::Menu { source, items }, window, scale, level);
    true
}

fn open_bar_menu(state: &mut State, window: &Rc<Win>, index: usize, first: bool) -> bool {
    let Some(origin) = window.os.origin() else {
        return false;
    };
    let found = {
        let bar = window.bar.borrow();
        bar.as_ref().and_then(|bar| {
            let item = bar.items.get(index).filter(|i| !i.disabled)?;
            Some((item.children.clone(), bar.anchor(origin, index)?))
        })
    };
    let Some((items, anchor)) = found else {
        return false;
    };
    show(state, Source::Bar(index), window, items, anchor, first)
}

impl Chain {
    fn bar_entry(&self) -> Option<usize> {
        match self.owner {
            Owner::Menu {
                source: Source::Bar(index),
                ..
            } => Some(index),
            _ => None,
        }
    }

    fn level_at(&self, x: i32, y: i32) -> Option<usize> {
        self.levels.iter().rposition(|l| l.surface.contains(x, y))
    }

    fn open_submenu(&mut self, depth: usize, index: usize, first: bool) {
        self.levels.truncate(depth + 1);
        let level = &self.levels[depth];
        let entry = &level.entries[index];
        if entry.kind != EntryKind::Submenu || entry.disabled || entry.children.is_empty() {
            return;
        }
        let sub = Level::open(
            entries(&entry.children),
            false,
            level.entry_rect(index),
            Side::Beside,
            0,
            self.scale,
            self.scheme,
            &self.window,
        );
        let Some(mut sub) = sub else { return };
        sub.parent = Some(index);
        if first {
            let to = sub.step(None, true, false);
            sub.set_active(to);
        }
        sub.surface.paint();
        self.levels.push(sub);
    }

    fn set_active(&mut self, depth: usize, to: Option<usize>) {
        let level = &mut self.levels[depth];
        if level.set_active(to) {
            level.surface.paint();
        }
    }

    /// The pointer is at a point of the screen.
    fn hover(&mut self, x: i32, y: i32) {
        let last = self.levels.len() - 1;
        let Some(depth) = self.level_at(x, y) else {
            // Outside, the innermost menu keeps no item.
            if !self.levels[last].list {
                self.set_active(last, None);
            }
            return;
        };
        let level = &self.levels[depth];
        let at = level.entry_at(x, y);
        let at = at.filter(|i| level.entries[*i].selectable());
        let open = self.levels.get(depth + 1).and_then(|l| l.parent);
        if at.is_none() && (level.list || open.is_some()) {
            return;
        }
        self.set_active(depth, at);
        if at != open {
            self.levels.truncate(depth + 1);
            if let Some(index) = at {
                self.open_submenu(depth, index, false);
            }
        }
    }

    /// What activating an entry comes to. `None`: the chain stays open.
    fn activate(&mut self, depth: usize, index: usize) -> Option<Outcome> {
        let entry = self.levels[depth].entries.get(index)?;
        if !entry.selectable() {
            return None;
        }
        if entry.kind == EntryKind::Submenu {
            self.open_submenu(depth, index, true);
            return None;
        }
        Some(match &self.owner {
            // A picker's elements are not entries.
            Owner::Date { .. } => return None,
            Owner::Select { view, node } => Outcome::Select {
                view: *view,
                node: *node,
                index: entry.option,
            },
            Owner::Menu { source, items } => {
                let above = self.levels[1..=depth].iter().filter_map(|l| l.parent);
                let path: Vec<usize> = above.chain([index]).collect();
                let item = at_path(items, &path)?;
                Outcome::Item {
                    window: self.window.clone(),
                    source: *source,
                    action: item.action.clone(),
                    checked: item.after_click(),
                    path,
                }
            }
        })
    }

    fn type_ahead(&mut self, key: &str) -> Option<Outcome> {
        let depth = self.levels.len() - 1;
        let ch = key.chars().next()?.to_lowercase().next()?;
        if !self.levels[depth].list {
            // A mnemonic activates its item; otherwise the first letter
            // moves to the next item that starts with it.
            let level = &self.levels[depth];
            let by_mnemonic = level
                .entries
                .iter()
                .position(|e| e.selectable() && e.mnemonic == Some(ch));
            if let Some(index) = by_mnemonic {
                self.levels[depth].set_active(Some(index));
                self.levels[depth].surface.paint();
                return self.activate(depth, index);
            }
            let n = level.entries.len();
            let start = level.active.map_or(0, |i| i + 1);
            let hit = (0..n).map(|k| (start + k) % n).find(|i| {
                let e = &level.entries[*i];
                e.selectable() && e.label.to_lowercase().starts_with(ch)
            });
            if hit.is_some() && self.levels[depth].set_active(hit) {
                self.levels[depth].surface.paint();
            }
            return None;
        }
        let now = Instant::now();
        if self
            .typed
            .1
            .is_none_or(|last| now.duration_since(last) > TYPING)
        {
            self.typed.0.clear();
        }
        let grew = !self.typed.0.is_empty();
        self.typed.0.push(ch);
        self.typed.1 = Some(now);
        let text = self.typed.0.clone();
        let same = text.chars().all(|c| c == ch) && text.chars().count() > 1;
        let needle = if same { ch.to_string() } else { text };
        let level = &self.levels[depth];
        let n = level.entries.len();
        let matches = |i: usize| {
            let e = &level.entries[i];
            e.selectable() && e.label.to_lowercase().starts_with(&needle)
        };
        let hit = match level.active {
            Some(i) if grew && !same && matches(i) => Some(i),
            from => {
                let start = from.map_or(0, |i| i + 1);
                (0..n).map(|k| (start + k) % n).find(|i| matches(*i))
            }
        };
        if hit.is_some() && self.levels[depth].set_active(hit) {
            self.levels[depth].surface.paint();
        }
        None
    }
}

/// What a key does in the open chain, and whether the chain closes.
/// Draws the picker anew after it changed.
fn show_picked(chain: &mut Chain, picked: Picked) -> (Outcome, bool) {
    let Owner::Date { view, node } = chain.owner else {
        return (Outcome::None, false);
    };
    match picked {
        Picked::Nothing => {}
        Picked::Close => return (Outcome::None, true),
        Picked::Value(value) => return (Outcome::Date { view, node, value }, true),
        Picked::Changed => {
            let (scheme, level) = (chain.scheme, &mut chain.levels[0]);
            let Some(picker) = &mut chain.picker else {
                return (Outcome::None, false);
            };
            let html = picker.html(colors(scheme));
            let viewport = level.surface.doc.viewport();
            level.surface.doc = load(&html, viewport, level.surface.scale, scheme);
            level.rects = entry_rects(&level.surface.doc, picker.count());
            level.active = picker.focus();
            level.surface.paint();
        }
    }
    (Outcome::None, false)
}

fn colors(scheme: Scheme) -> [&'static str; 5] {
    let p = palette(scheme);
    [p.bg, p.fg, p.border, p.hover, p.dim]
}

/// The input of a picker.
fn picker_event(chain: &mut Chain, event: &SurfaceEvent) -> (Outcome, bool) {
    let Some(picker) = &mut chain.picker else {
        return (Outcome::None, false);
    };
    let level = &mut chain.levels[0];
    let picked = match *event {
        SurfaceEvent::Paint => {
            level.surface.paint();
            Picked::Nothing
        }
        SurfaceEvent::Down(x, y, _) => {
            if !level.surface.contains(x, y) {
                return (Outcome::None, true);
            }
            chain.pressed = true;
            Picked::Nothing
        }
        SurfaceEvent::Up(x, y, 1) if chain.pressed => {
            chain.pressed = false;
            level.entry_at(x, y).map_or(Picked::Nothing, |i| picker.press(i))
        }
        SurfaceEvent::Wheel(x, y, steps) => {
            picker.wheel(level.entry_at(x, y), i64::from(steps.signum()))
        }
        SurfaceEvent::Key(ref key, mods) => picker.key(key, mods & MOD_SHIFT != 0),
        _ => Picked::Nothing,
    };
    show_picked(chain, picked)
}

fn chain_key(state: &mut State, key: &str, mods: u32) -> (Outcome, bool) {
    let Some(chain) = state.chain.as_mut() else {
        return (Outcome::None, false);
    };
    let depth = chain.levels.len() - 1;
    let list = chain.levels[depth].list;
    let active = chain.levels[depth].active;
    let mut other_menu = None;
    let mut done = None;
    match key {
        "Escape" if depth == 0 => return (Outcome::None, true),
        "Escape" => {
            chain.levels.pop();
        }
        "ArrowDown" | "ArrowUp" => {
            let to = chain.levels[depth].step(active, key == "ArrowDown", !list);
            if to.is_some() {
                chain.set_active(depth, to);
            }
        }
        "Home" | "End" | "PageUp" | "PageDown" => {
            let to = chain.levels[depth].step(None, matches!(key, "Home" | "PageUp"), false);
            chain.set_active(depth, to);
        }
        "ArrowRight" if !list => match active {
            Some(i) if chain.levels[depth].entries[i].kind == EntryKind::Submenu => {
                chain.open_submenu(depth, i, true);
            }
            _ => other_menu = chain.bar_entry().map(|i| (i, true)),
        },
        "ArrowLeft" if !list && depth > 0 => {
            chain.levels.pop();
        }
        "ArrowLeft" if !list => other_menu = chain.bar_entry().map(|i| (i, false)),
        "Enter" | " " => match active {
            Some(index) => done = chain.activate(depth, index),
            None if list => return (Outcome::None, true),
            None => {}
        },
        "Tab" => {
            let chosen = active.filter(|_| list);
            let outcome = chosen.and_then(|i| chain.activate(depth, i));
            return (outcome.unwrap_or(Outcome::None), true);
        }
        _ if key.chars().count() == 1 && mods & (MOD_CTRL | MOD_ALT | MOD_META) == 0 => {
            done = chain.type_ahead(key);
        }
        _ => {}
    }
    if let Some(outcome) = done {
        return (outcome, true);
    }
    if let Some((mut at, forward)) = other_menu {
        // The next menu of the bar that can be opened.
        let window = chain.window.clone();
        let count = window.bar.borrow().as_ref().map_or(0, |b| b.items.len());
        for _ in 0..count {
            at = (at + if forward { 1 } else { count - 1 }) % count;
            if open_bar_menu(state, &window, at, true) {
                break;
            }
        }
    }
    (Outcome::None, false)
}

fn chain_event(state: &mut State, surface: u64, event: &SurfaceEvent) -> (Outcome, bool) {
    const STAYS: (Outcome, bool) = (Outcome::None, false);
    let Some(chain) = state.chain.as_mut() else {
        return STAYS;
    };
    if chain.picker.is_some() {
        return picker_event(chain, event);
    }
    match *event {
        SurfaceEvent::Paint => {
            let drawn = |l: &&mut Level| l.surface.os.id() == surface;
            if let Some(level) = chain.levels.iter_mut().find(drawn) {
                level.surface.paint();
            }
        }
        SurfaceEvent::Move(x, y) => {
            chain.hover(x, y);
            // Over another entry of the bar its menu opens instead.
            if let Some(open) = chain.bar_entry().filter(|_| chain.level_at(x, y).is_none()) {
                let window = chain.window.clone();
                let over = window.os.origin().and_then(|(ox, oy)| {
                    let bar = window.bar.borrow();
                    bar.as_ref()?.entry_at(f64::from(x - ox), f64::from(y - oy))
                });
                if let Some(index) = over.filter(|i| *i != open) {
                    open_bar_menu(state, &window, index, false);
                }
            }
        }
        SurfaceEvent::Wheel(x, y, steps) => {
            if let Some(depth) = chain.level_at(x, y) {
                let level = &mut chain.levels[depth];
                level.scroll_to(level.scroll + f64::from(steps) * STEP);
                level.surface.paint();
            }
        }
        SurfaceEvent::Down(x, y, _) => {
            if chain.level_at(x, y).is_none() {
                return (Outcome::None, true);
            }
            chain.pressed = true;
            chain.hover(x, y);
        }
        SurfaceEvent::Up(x, y, 1 | 3) => {
            if !chain.pressed && chain.opened.elapsed() < OPENING {
                return STAYS;
            }
            let hit = chain
                .level_at(x, y)
                .and_then(|depth| Some((depth, chain.levels[depth].entry_at(x, y)?)));
            if let Some(outcome) = hit.and_then(|(depth, index)| chain.activate(depth, index)) {
                return (outcome, true);
            }
        }
        SurfaceEvent::Key(ref key, mods) => return chain_key(state, key, mods),
        SurfaceEvent::Up(..) | SurfaceEvent::Close => {}
    }
    STAYS
}

/// Does what the user chose, once nothing here is borrowed.
fn finish(outcome: Outcome) {
    let Some(core) = core() else { return };
    let view_of = |id: ViewRef| core.view(id).ok().and_then(|(_, v)| v.webview());
    match outcome {
        Outcome::None => {}
        Outcome::Date { view, node, value } => {
            if let Some(view) = view_of(view) {
                view.with(move |p| p.choose_date(node, &value));
            }
        }
        Outcome::Select { view, node, index } => {
            if let Some(view) = view_of(view) {
                view.with(move |p| p.choose_option(node, index));
            }
        }
        Outcome::Item {
            window,
            source,
            path,
            action,
            checked,
        } => {
            if let Source::Bar(menu) = source {
                let whole: Vec<usize> = [menu].into_iter().chain(path).collect();
                mark_in_bar(&window, &whole, checked);
            }
            match (action, source) {
                (Action::App(id), _) => core.menu_clicked(id, Some(window.id), checked),
                (Action::Page(command), Source::Context(view)) => {
                    if let Some(view) = view_of(view) {
                        view.with(move |p| p.command(&command));
                    }
                }
                (Action::Page(_), _) => {}
            }
        }
    }
}

/// Input for a surface that is no dialog's.
pub fn surface_event(surface: u64, event: &SurfaceEvent) {
    let outcome = with_state(|state| {
        let ours = |c: &Chain| c.levels.iter().any(|l| l.surface.os.id() == surface);
        if !state.chain.as_ref().is_some_and(ours) {
            return Outcome::None;
        }
        let (outcome, close) = chain_event(state, surface, event);
        if close {
            dismiss(state);
        }
        outcome
    });
    finish(outcome);
}

/// The open menus and lists of a window with the numbers of their surfaces, the
/// innermost last.
pub fn shown(window: WindowRef, look: &mut dyn FnMut(u64, Shown<'_>)) {
    with_state(|state| {
        let chain = state.chain.as_mut().filter(|c| c.window.id == window);
        let Some(chain) = chain else { return };
        let corner = chain.window.os.origin().unwrap_or_default();
        for level in &mut chain.levels {
            let sheet = &mut level.surface;
            let focus = level.active.and_then(|i| entry_node(&sheet.doc, i));
            let number = sheet.os.id();
            look(number, sheet.shown(corner, number, focus));
        }
    });
}

/// What a screen reader asks for an entry of an open menu.
pub fn menu_action(surface: u64, node: NodeId, action: &Asked) {
    let outcome = with_state(|state| {
        let chain = state.chain.as_mut()?;
        let depth = chain
            .levels
            .iter()
            .position(|l| l.surface.os.id() == surface)?;
        let level = &chain.levels[depth];
        let index = entry_of(&level.surface.doc, level.entries.len(), node)?;
        match action {
            Asked::Focus | Asked::ScrollIntoView(_) => {
                chain.levels.truncate(depth + 1);
                chain.set_active(depth, Some(index));
                None
            }
            Asked::Press | Asked::Expand => {
                chain.levels.truncate(depth + 1);
                chain.set_active(depth, Some(index));
                let outcome = chain.activate(depth, index)?;
                dismiss(state);
                Some(outcome)
            }
            Asked::Collapse => {
                chain.levels.truncate(depth + 1);
                None
            }
            _ => None,
        }
    });
    finish(outcome.unwrap_or(Outcome::None));
}

/// The same for an entry of the bar of a window.
pub fn bar_action(window: &Rc<Win>, node: NodeId, action: &Asked) {
    let index = {
        let bar = window.bar.borrow();
        bar.as_ref()
            .and_then(|b| entry_of(&b.doc, b.entries.len(), node))
    };
    let Some(index) = index else { return };
    if matches!(action, Asked::Press | Asked::Expand | Asked::Focus) {
        with_state(|state| open_bar_menu(state, window, index, true));
    }
}

/// Tries again to grab the pointer for a chain that opened while a button was
/// down. The result is when to try next.
pub fn tick() -> Option<Instant> {
    with_state(|state| {
        let chain = state.chain.as_mut().filter(|c| !c.grabbed)?;
        chain.grabbed = chain.levels[0].surface.os.grab();
        (!chain.grabbed).then(|| Instant::now() + RETRY)
    })
}

/// The corner of a view on the screen, and how many pixels of the device one of
/// its page is.
fn place_of(view: &View) -> Option<(Rc<Win>, (i32, i32), f32)> {
    let window = core()?.native.window(view.window)?;
    let (x, y) = window.os.origin()?;
    let area = view.area.get();
    let scale = window.os.scale() as f32 * view.zoom.get() as f32;
    let at = (x + area.x, y + area.y + window.top());
    Some((window, at, scale))
}

/// The picker of a date or time field, below it. Where the system draws the
/// lists itself there is no surface for it.
pub fn open_date(view: &Rc<View>, input: NodeId) {
    let id = view.id;
    let weak = Rc::downgrade(view);
    view.with(move |page| {
        let Some(doc) = page.doc.as_mut() else { return };
        doc.resolve();
        let (Some(mut picker), Some(r)) = (doc.date_picker(input), doc.rect(input)) else {
            return;
        };
        let (sx, sy) = doc.viewport_scroll();
        let Some((window, at, scale)) = weak.upgrade().and_then(|v| place_of(&v)) else {
            return;
        };
        let k = f64::from(scale);
        let anchor = [
            at.0 + ((r[0] - sx) * k).round() as i32,
            at.1 + ((r[1] - sy) * k).round() as i32,
            (r[2] * k).round() as i32,
            (r[3] * k).round() as i32,
        ];
        if let Some((ox, oy)) = window.os.origin() {
            let unit = window.os.scale();
            let on = |v: i32| (f64::from(v) / unit).round() as i32;
            let [x, y, w, h] = anchor;
            let over = Rect::new(on(x - ox), on(y - oy), on(w), on(h));
            let system = picker.system();
            let weak = weak.clone();
            // The one of the system, which keeps what it needs of the field.
            let model = std::rc::Rc::new(picker);
            let chosen = model.clone();
            let picked = Box::new(move |seconds| {
                let value = chosen.system_value(seconds);
                if let (Some(view), Some(value)) = (weak.upgrade(), value) {
                    view.with(move |page| page.choose_date(input, &value));
                }
            });
            if window.os.date_picker(&system, over, picked) {
                return;
            }
            let Some(back) = std::rc::Rc::into_inner(model) else {
                return;
            };
            picker = back;
        }
        let scheme = scheme();
        let html = picker.html(colors(scheme));
        let kind = SurfaceKind::List;
        let level = Level::show(&html, kind, anchor, Side::Below, scale, scheme, &window);
        let Some(mut level) = level else {
            eprintln!("krate: a date picker could not be shown");
            return;
        };
        level.rects = entry_rects(&level.surface.doc, picker.count());
        level.active = picker.focus();
        with_state(|state| {
            let owner = Owner::Date { view: id, node: input };
            start(state, owner, &window, scale, level);
            if let Some(chain) = state.chain.as_mut() {
                chain.picker = Some(picker);
            }
        });
    });
}

pub fn open_select(view: &Rc<View>, select: NodeId) {
    let id = view.id;
    let weak = Rc::downgrade(view);
    view.with(move |page| {
        let Some(doc) = page.doc.as_mut() else { return };
        doc.resolve();
        let (Some(model), Some(r)) = (doc.select_model(select), doc.rect(select)) else {
            return;
        };
        if model.is_list() || model.disabled {
            return;
        }
        let (sx, sy) = doc.viewport_scroll();
        let Some((window, at, scale)) = weak.upgrade().and_then(|v| place_of(&v)) else {
            return;
        };
        let k = f64::from(scale);
        let anchor = [
            at.0 + ((r[0] - sx) * k).round() as i32,
            at.1 + ((r[1] - sy) * k).round() as i32,
            (r[2] * k).round() as i32,
            (r[3] * k).round() as i32,
        ];
        let entry = |kind, label: &str, disabled| Entry {
            kind,
            label: label.to_owned(),
            accelerator: String::new(),
            disabled,
            mark: Mark::None,
            option: 0,
            children: Vec::new(),
            mnemonic: None,
            indent: false,
            current: false,
        };
        if core().is_some_and(|c| c.native.toolkit.menus().is_some()) {
            let k = window.os.scale();
            let on = |v: i32| (f64::from(v) / k).round() as i32;
            let Some((ox, oy)) = window.os.origin() else {
                return;
            };
            let over = Rect::new(
                on(anchor[0] - ox),
                on(anchor[1] - oy),
                on(anchor[2]),
                on(anchor[3]),
            );
            system_list(id, select, &model, over);
            return;
        }
        let mut list = Vec::new();
        let (mut group, mut current) = (None, None);
        for (index, option) in model.options.iter().enumerate() {
            if option.group != group {
                group = option.group;
                if let Some(g) = group.map(|g| &model.groups[g]) {
                    list.push(entry(EntryKind::Heading, &g.label, g.disabled));
                }
            }
            if option.selected {
                current = Some(list.len());
            }
            list.push(Entry {
                option: index,
                indent: option.group.is_some(),
                current: option.selected,
                ..entry(EntryKind::Item, &option.label, option.disabled)
            });
        }
        let width = (r[2].round() as u32).max(1);
        let level = Level::open(
            list,
            true,
            anchor,
            Side::Below,
            width,
            scale,
            scheme(),
            &window,
        );
        if let Some(mut level) = level {
            level.set_active(current);
            let owner = Owner::Select {
                view: id,
                node: select,
            };
            with_state(|state| start(state, owner, &window, scale, level));
        }
    });
}

/// The dialog of a file input.
pub fn open_files(view: &Rc<View>, input: NodeId, multiple: bool) {
    let Some(core) = core() else { return };
    let id = view.id;
    let window = core.native.window(view.window);
    let dialog = FileDialog {
        multiple,
        ..FileDialog::default()
    };
    let handle = core.handle.clone();
    // It comes from whatever thread the dialog has.
    let answer = Box::new(move |chosen| {
        handle.post(move |_| {
            if let Some(view) = self::core().and_then(|c| c.native.view(id)) {
                view.with(move |page| page.choose_files(input, chosen));
            }
        });
    });
    let parent = window.as_ref().map(|w| &*w.os);
    core.native.toolkit.choose_files(parent, &dialog, answer);
}

/// The lines of the list of a select, and the option each one is.
fn list_entries(model: &SelectModel) -> (Vec<ListEntry>, Vec<Option<usize>>) {
    let (mut entries, mut options) = (Vec::new(), Vec::new());
    let mut group = None;
    for (index, option) in model.options.iter().enumerate() {
        if option.group != group {
            group = option.group;
            if let Some(g) = group.map(|g| &model.groups[g]) {
                entries.push(ListEntry {
                    label: g.label.clone(),
                    disabled: true,
                    ..ListEntry::default()
                });
                options.push(None);
            }
        }
        entries.push(ListEntry {
            label: option.label.clone(),
            disabled: option.disabled,
            selected: option.selected,
            indent: option.group.is_some(),
        });
        options.push(Some(index));
    }
    (entries, options)
}

/// Lets the system show the list of a select. The page is free again then, and
/// can be drawn while the list is open.
fn system_list(id: ViewRef, node: NodeId, model: &SelectModel, over: Rect) {
    let Some(core) = core() else { return };
    let (entries, options) = list_entries(model);
    core.handle.post(move |_| {
        let Some(core) = crate::native::core() else {
            return;
        };
        let view = core.view(id).ok().and_then(|(_, v)| v.webview());
        let window = view.and_then(|v| core.native.window(v.window));
        let (Some(window), Some(menus)) = (window, core.native.toolkit.menus()) else {
            return;
        };
        let picked = move |number: usize, _| {
            if let Some(index) = options.get(number).copied().flatten() {
                finish(Outcome::Select {
                    view: id,
                    node,
                    index,
                });
            }
        };
        menus.list(&*window.os, &entries, over, Box::new(picked));
    });
}

/// Lets the system show a menu at a place in the window, in pixels of a page, or
/// at the pointer. False when it has no menus.
fn system_menu(
    window: &Rc<Win>,
    source: Source,
    items: Vec<Item>,
    at: Option<(i32, i32)>,
) -> bool {
    let Some(core) = core() else { return false };
    let Some(menus) = core.native.toolkit.menus() else {
        return false;
    };
    let shown = for_system(&items);
    let on = window.clone();
    let picked = move |number: usize, checked| {
        if let Some(item) = nth(&items, number) {
            finish(Outcome::Item {
                window: on.clone(),
                source,
                path: Vec::new(),
                action: item.action.clone(),
                checked,
            });
        }
    };
    menus.popup(&*window.os, &shown, at, Box::new(picked));
    true
}

/// What is under the pointer of a context menu.
struct Clicked {
    state: krate_doc::EditState,
    link: String,
    image: String,
}

fn default_items(clicked: &Clicked) -> Vec<Item> {
    let state = &clicked.state;
    if !state.editable {
        let copy = || Item::command(PageCommand::Copy, "&Copy", true);
        return (!state.selection.is_empty())
            .then(copy)
            .into_iter()
            .collect();
    }
    let selected = state.field_selection;
    let can_paste = !crate::native::formats().is_empty();
    vec![
        Item::command(PageCommand::Undo, "&Undo", state.undo),
        Item::command(PageCommand::Redo, "&Redo", state.redo),
        Item::separator(),
        Item::command(PageCommand::Cut, "Cu&t", selected),
        Item::command(PageCommand::Copy, "&Copy", selected),
        Item::command(PageCommand::Paste, "&Paste", can_paste),
        Item::command(PageCommand::Delete, "&Delete", selected),
        Item::separator(),
        Item::command(PageCommand::SelectAll, "Select &All", state.field_text),
    ]
}

/// A right click on an element, at a place in the view in pixels of its page.
pub fn open_context(view: &Rc<View>, target: NodeId, x: f32, y: f32) {
    let weak = Rc::downgrade(view);
    view.with(move |page| {
        let Some(doc) = page.doc.as_mut() else { return };
        let clicked = Clicked {
            state: doc.edit_state_at(target),
            link: doc.link_of(target).unwrap_or_default(),
            image: doc.image_of(target).unwrap_or_default(),
        };
        if let Some(view) = weak.upgrade() {
            context_menu(&view, &clicked, x, y);
        }
    });
}

fn context_menu(view: &View, clicked: &Clicked, x: f32, y: f32) {
    let (Some(core), Some((window, at, scale))) = (core(), place_of(view)) else {
        return;
    };
    let policy = core.right_clicked(view.id);
    let mut items = default_items(clicked);
    let in_window = || {
        let zoom = view.zoom.get() as f32;
        let from = |v: i32| f64::from(v) / window.os.scale();
        let area = view.area.get();
        (
            (from(area.x) + f64::from(x * zoom)).round() as i32,
            (from(area.y) + f64::from(y * zoom)).round() as i32,
        )
    };
    match policy.mode {
        ContextMode::None => return,
        ContextMode::Custom => {
            let (window_x, window_y) = in_window();
            let state = &clicked.state;
            let kinds = [
                ("page", true),
                ("link", !clicked.link.is_empty()),
                ("image", !clicked.image.is_empty()),
                ("editable", state.editable),
                ("selection", !state.selection.is_empty()),
            ];
            let click = ContextClick {
                x: x.round() as i32,
                y: y.round() as i32,
                window_x,
                window_y,
                kinds: kinds.into_iter().filter(|k| k.1).map(|k| k.0).collect(),
                link_url: outside(&clicked.link),
                image_url: outside(&clicked.image),
                selection_text: state.selection.clone(),
                ..ContextClick::default()
            };
            let view = view.id;
            // The page is free again then.
            core.handle.post(move |_| {
                if let Some(core) = crate::native::core() {
                    core.emit(Event::ContextMenu { view, click });
                }
            });
            return;
        }
        ContextMode::Extend if !policy.items.is_empty() => {
            if !items.is_empty() {
                items.push(Item::separator());
            }
            items.extend(own_items(&policy.items));
        }
        ContextMode::Extend | ContextMode::Default => {}
    }
    if core.native.toolkit.menus().is_some() {
        let (id, view, at) = (window.id, view.id, in_window());
        // The page is free again then.
        core.handle.post(move |_| {
            let window = crate::native::core().and_then(|c| c.native.window(id));
            if let Some(window) = window.filter(|_| !items.is_empty()) {
                system_menu(&window, Source::Context(view), items, Some(at));
            }
        });
        return;
    }
    let on_screen = |from: i32, v: f32| from + (v * scale).round() as i32;
    let anchor = [on_screen(at.0, x), on_screen(at.1, y), 0, 0];
    let source = Source::Context(view.id);
    with_state(|state| show(state, source, &window, items, anchor, false));
}

/// Pops up a menu of the app at a place below the menu bar, in pixels of a page,
/// or at the pointer.
pub fn open_menu(window: &Rc<Win>, items: Vec<Item>, at: Option<(i32, i32)>) {
    let at = at.filter(|(x, y)| *x >= 0 && *y >= 0);
    if core().is_some_and(|c| c.native.toolkit.menus().is_some()) {
        system_menu(window, Source::Popup, items, at);
        return;
    }
    let scale = window.os.scale();
    let at = match at {
        Some((x, y)) => window.os.origin().map(|(ox, oy)| {
            let on = |v: i32| (f64::from(v) * scale).round() as i32;
            (ox + on(x), oy + window.top() + on(y))
        }),
        None => core().and_then(|c| c.native.toolkit.pointer()),
    };
    if let Some((x, y)) = at {
        with_state(|state| show(state, Source::Popup, window, items, [x, y, 0, 0], false));
    }
}

// The bar.

/// Sets, replaces or, without items, removes the menu bar of a window. The core
/// lays the views out again afterwards.
pub fn set_bar(window: &Rc<Win>, items: Vec<Item>) {
    dismiss_if(|c| c.window.id == window.id && matches!(c.owner, Owner::Menu { .. }));
    let bar = (!items.is_empty()).then(|| {
        let scale = window.os.scale() as f32;
        let list = entries(&items);
        let width = window.os.size().0;
        let across = ((width as f32 / scale).round() as u32).max(1);
        let doc = load(&bar_html(&list, scheme()), (across, 200), scale, scheme());
        let tall = doc.select("#m").and_then(|m| doc.rect(m));
        let mut bar = Bar {
            doc,
            number: next_number(),
            drawn: None,
            items,
            entries: list,
            rects: Vec::new(),
            active: None,
            height: tall.map_or(27, |r| r[3].ceil() as u32).clamp(16, 64),
            scale,
        };
        bar.lay_out(width, scale);
        bar
    });
    window.bar.replace(bar);
    window.os.redraw();
}

pub fn lay_bar_out(window: &Win) {
    if let Some(bar) = &mut *window.bar.borrow_mut() {
        bar.lay_out(window.os.size().0, window.os.scale() as f32);
    }
}

/// The colors of the system changed.
pub fn recolor_bar(window: &Rc<Win>) {
    let items = window.bar.borrow().as_ref().map(|b| b.items.clone());
    if let Some(items) = items {
        set_bar(window, items);
    }
}

pub fn bar_pressed(window: &Rc<Win>, x: f64, y: f64) {
    let index = window.bar.borrow().as_ref().and_then(|b| b.entry_at(x, y));
    if let Some(index) = index {
        with_state(|state| open_bar_menu(state, window, index, false));
    }
}

fn mark_in_bar(window: &Win, path: &[usize], checked: bool) {
    if let Some(bar) = &mut *window.bar.borrow_mut() {
        mark(&mut bar.items, path, checked);
    }
}

/// A key went down in a window. True when it was for its bar: the keys of an
/// item, F10, or Alt with the letter of a menu.
pub fn bar_key(window: &Rc<Win>, key: &str, mods: u32) -> bool {
    let lower = key.to_lowercase();
    let (item, open) = {
        let bar = window.bar.borrow();
        let Some(bar) = bar.as_ref() else {
            return false;
        };
        let item = with_keys(&bar.items, &lower, mods)
            .and_then(|path| Some((at_path(&bar.items, &path)?.clone(), path)));
        let letter = lower.chars().next().filter(|_| lower.chars().count() == 1);
        let open = if key == "F10" && mods == 0 {
            bar.items
                .iter()
                .position(|i| !i.disabled && !i.children.is_empty())
        } else if mods == MOD_ALT && letter.is_some() {
            bar.entries
                .iter()
                .position(|e| !e.disabled && e.mnemonic == letter)
        } else {
            None
        };
        (item, open)
    };
    if let Some((item, path)) = item {
        let checked = item.after_click();
        mark_in_bar(window, &path, checked);
        if let (Action::App(id), Some(core)) = (item.action, core()) {
            core.menu_clicked(id, Some(window.id), checked);
        }
        return true;
    }
    match open {
        Some(index) => with_state(|state| open_bar_menu(state, window, index, true)),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_stays_on_the_screen() {
        let area = [0, 0, 1000, 800];
        for (anchor, size, beside, want) in [
            // Under the anchor.
            ([100, 100, 80, 20], (120, 200), false, (100, 120)),
            // Above it when there is no room below.
            ([100, 700, 80, 20], (120, 200), false, (100, 500)),
            // Pushed in from the right edge.
            ([950, 100, 40, 20], (120, 200), false, (880, 120)),
            // A submenu beside its item, on the other side at the edge.
            ([100, 100, 150, 20], (120, 200), true, (250, 100)),
            ([850, 100, 150, 20], (120, 200), true, (730, 100)),
            // Taller than what is left either way.
            ([100, 400, 80, 20], (120, 790), false, (100, 10)),
        ] {
            assert_eq!(place(anchor, size, beside, area), want, "{anchor:?}");
        }
    }
}
