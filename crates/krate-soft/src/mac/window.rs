//! One window: a frame of the platform crate, with a view that shows pictures.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::CursorIcon;
use krate_doc::editing::transfer::Effect;
use krate_doc::picker::SystemDate;
use krate_native_platform::backend::mac::{MacWindow, main_height, soon};
use krate_native_platform::chrome::{
    ChromeChange, ChromeState, Edge, Feature, Look, ShareItems, TitleBar,
};
use krate_native_platform::layout::Rect;
use krate_native_platform::{Result, WindowCommand, WindowOptions, WindowRef, WindowState};
use krate_native_renderer::window::{Access, DragSource, OsWindow, Scene, WindowEvent, WindowSpec};
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindowOcclusionState};
use objc2_foundation::{NSNumber, NSSize, ns_string};

use super::link::Link;
use super::picture::Picture;
use super::view::Canvas;
use super::{Kit, kit};
use crate::apple::pace::{Pace, due_before_pause, pace, take_display};
use crate::apple::places;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn EnableSecureEventInput() -> i32;
    fn DisableSecureEventInput() -> i32;
}

/// Secure keyboard entry of macOS. It counts, so each window gives back what it
/// took, also when it goes.
#[derive(Default)]
struct SecureInput(Cell<bool>);

impl SecureInput {
    fn set(&self, on: bool) {
        if self.0.replace(on) != on {
            // SAFETY: two functions without arguments, on the main thread.
            unsafe {
                if on {
                    EnableSecureEventInput();
                } else {
                    DisableSecureEventInput();
                }
            }
        }
    }
}

impl Drop for SecureInput {
    fn drop(&mut self) {
        self.set(false);
    }
}

pub struct SoftWindow {
    pub id: WindowRef,
    pub frame: Rc<MacWindow>,
    pub view: Retained<Canvas>,
    picture: RefCell<Picture>,
    link: RefCell<Option<Link>>,
    offscreen: bool,
    /// Something of it is on a display.
    seen: Cell<bool>,
    /// Whether the page has been told the window is minimized. A window
    /// covered by a different one is still visible to the page.
    minimized: Cell<bool>,
    minimize_deadline: Cell<Option<Instant>>,
    wants: Cell<bool>,
    painted: Cell<Option<Instant>>,
    secure: SecureInput,
}

/// What is left of a window that nobody has any more. AppKit may still be in a
/// call of it.
pub struct Buried {
    frame: Rc<MacWindow>,
    _view: Retained<Canvas>,
}

impl Buried {
    pub fn close(self) {
        self.frame.close();
    }
}

impl SoftWindow {
    pub fn open(kit: &Kit, id: WindowRef, spec: &WindowSpec<'_>) -> Self {
        let options = WindowOptions {
            title: spec.title.to_owned(),
            width: spec.width,
            height: spec.height,
            resizable: spec.resizable,
            offscreen: spec.offscreen,
            ..WindowOptions::default()
        };
        let look = Look {
            title_bar: if spec.decorated {
                TitleBar::Native
            } else {
                TitleBar::Hidden
            },
            ..Look::default()
        };
        let mtm = kit.desk.mtm;
        let picture = Picture::new();
        let view = Canvas::new(mtm, id, MacWindow::first_rect(&options), picture.layer());
        let content: Retained<NSView> = Retained::into_super(view.clone());
        let frame = MacWindow::new(mtm, id, &options, &look, content);
        frame.frame.makeFirstResponder(Some(&view));
        let window = Self {
            id,
            frame: Rc::new(frame),
            view,
            picture: RefCell::new(picture),
            link: RefCell::default(),
            offscreen: spec.offscreen,
            seen: Cell::new(false),
            minimized: Cell::new(false),
            minimize_deadline: Cell::new(None),
            wants: Cell::new(true),
            painted: Cell::default(),
            secure: SecureInput::default(),
        };
        window.fit();
        window
    }

    /// The layer follows the view.
    pub fn fit(&self) {
        // The old surface is invalid after a size or scale change. The resize
        // callback paints in this AppKit transaction, even if the last display
        // tick consumed every pending redraw.
        self.wants.set(true);
        // A picture that is being drawn has its size already.
        if let Ok(picture) = self.picture.try_borrow() {
            picture.fit(self.view.bounds(), self.scale());
        }
        if let Some(link) = &*self.link.borrow()
            && let Some(display) = self.display()
        {
            link.moved_to(display);
        }
    }

    /// The number of the display it is on.
    fn display(&self) -> Option<u32> {
        let about = self.frame.frame.screen()?.deviceDescription();
        let number = about.objectForKey(ns_string!("NSScreenNumber"))?;
        Some(number.downcast::<NSNumber>().ok()?.as_u32())
    }

    fn seen(&self) -> bool {
        self.seen.get() && !self.minimized.get()
    }

    pub fn turn_before_pause(&self, due: Option<Instant>) -> bool {
        due_before_pause(
            self.wants.get(),
            self.seen(),
            self.offscreen,
            due,
            Instant::now(),
        )
    }

    pub fn pace(&self) -> Pace {
        pace(
            self.wants.get(),
            self.seen(),
            self.offscreen,
            self.painted.get(),
        )
    }

    /// It is covered whole, or can be seen again.
    pub fn set_seen(&self, seen: bool) {
        self.check_minimized();
        if self.seen.replace(seen) != seen {
            if !seen && let Ok(mut picture) = self.picture.try_borrow_mut() {
                picture.trim();
            }
            // What it shows may be old.
            self.redraw();
        }
    }

    /// Whether AppKit says that something of it can be seen.
    pub fn look(&self) {
        let state = self.frame.frame.occlusionState();
        self.set_seen(state.contains(NSWindowOcclusionState::Visible));
    }

    /// AppKit can set isMiniaturized without completing the Dock animation.
    /// Report the actual transition once, even if the delegate runs later.
    pub(super) fn check_minimized(&self) {
        let minimized = self.frame.frame.isMiniaturized();
        if self.minimized.replace(minimized) != minimized {
            self.minimize_deadline.set(None);
            self.redraw();
            kit((), |kit| {
                kit.tell(self.id, WindowEvent::Visible(!minimized))
            });
        }
    }

    /// An idle window may get no more turns. Stop requesting them if
    /// AppKit declined the command. A timeout never implies a state change.
    pub(super) fn next_minimize_check(&self) -> Option<Instant> {
        let deadline = self.minimize_deadline.get()?;
        let now = Instant::now();
        if now >= deadline {
            self.minimize_deadline.set(None);
            return None;
        }
        Some(deadline.min(now + Duration::from_millis(50)))
    }

    fn draw(&self, kit: &Kit) {
        self.painted.set(Some(Instant::now()));
        kit.tell(self.id, WindowEvent::Paint);
    }

    /// Leave the link running across nearby redraws. One callback without
    /// a request pauses it without sending a paint or waking the app.
    pub fn display_tick(&self, kit: &Kit) {
        if take_display(&self.wants, self.seen(), self.offscreen) {
            self.draw(kit);
        } else {
            self.follow();
        }
    }

    /// Timer and resize paints do not extend the display link.
    pub fn paint(&self, kit: &Kit) {
        if self.wants.replace(false) {
            self.draw(kit);
        }
        self.follow();
    }

    fn follow(&self) {
        let on = self.pace() == Pace::Display;
        let mut link = self.link.borrow_mut();
        if on && link.is_none() {
            *link = Link::new(&self.view, self.id);
            if let (Some(link), Some(display)) = (&*link, self.display()) {
                link.moved_to(display);
            }
        }
        if let Some(link) = &*link {
            link.run(on);
        }
    }
}

impl Drop for SoftWindow {
    fn drop(&mut self) {
        self.link.take();
        self.frame.frame.setDelegate(None);
        let buried = Buried {
            frame: self.frame.clone(),
            _view: self.view.clone(),
        };
        // The renderer has its tables open now, and closing tells other windows of
        // the focus.
        kit((), |kit| kit.bury(buried));
    }
}

impl OsWindow for SoftWindow {
    fn handle(&self) -> u64 {
        u64::try_from(self.frame.frame.windowNumber()).unwrap_or(0)
    }

    fn size(&self) -> (u32, u32) {
        let size = self.view.bounds().size;
        places::pixels((size.width, size.height), self.scale())
    }

    fn scale(&self) -> f64 {
        self.frame.frame.backingScaleFactor()
    }

    fn show(&self) {
        self.frame.show_first();
        // AppKit tells only of changes, and does so later.
        self.seen.set(true);
        self.redraw();
        let id = self.id;
        soon(move || {
            if let Some(window) = kit(None, |kit| kit.window(id)) {
                window.look();
            }
        });
    }

    fn command(&self, command: &WindowCommand) {
        if matches!(command, WindowCommand::Focus) {
            kit((), |kit| kit.desk.activate());
        }
        self.frame.command(command);
        if matches!(
            command,
            WindowCommand::Minimize | WindowCommand::Restore | WindowCommand::Focus
        ) {
            self.check_minimized();
            let requested = matches!(command, WindowCommand::Minimize);
            if self.minimized.get() != requested {
                self.minimize_deadline
                    .set(Some(Instant::now() + Duration::from_secs(2)));
                super::wake();
            } else {
                self.minimize_deadline.set(None);
            }
        }
    }

    fn set_decorated(&self, on: bool) {
        let title_bar = if on {
            TitleBar::Native
        } else {
            TitleBar::Hidden
        };
        let look = Look {
            title_bar,
            ..Look::default()
        };
        if let Err(e) = self.frame.dress(&look) {
            eprintln!("krate: the frame of a window: {e}");
        }
    }

    fn state(&self) -> WindowState {
        self.frame.state()
    }

    fn outer(&self) -> Rect {
        let size = self.frame.frame.frame().size;
        let at = self.frame.state();
        Rect::new(at.x, at.y, size.width as i32, size.height as i32)
    }

    fn origin(&self) -> Option<(i32, i32)> {
        let window = &self.frame.frame;
        let place = self.view.convertRect_toView(self.view.bounds(), None);
        let on_screen = window.convertRectToScreen(place);
        let main = main_height(self.view.mtm());
        let (at, height) = (on_screen.origin, on_screen.size.height);
        Some(places::corner((at.x, at.y), height, main, self.scale()))
    }

    fn start_drag(&self, source: DragSource) -> bool {
        self.view.start_drag(source)
    }

    fn drag_answer(&self, effect: Effect) {
        self.view.drag_answer(effect);
    }

    fn set_cursor(&self, icon: CursorIcon) {
        self.view.set_cursor(icon);
    }

    fn tooltip(&self, text: Option<&str>) -> bool {
        self.view.set_tooltip(text);
        true
    }

    fn date_picker(&self, asked: &SystemDate, over: Rect, picked: Box<dyn Fn(f64)>) -> bool {
        super::date::show(self.view.mtm(), &self.view, asked, over, picked);
        true
    }

    fn secure_input(&self, on: bool) {
        self.secure.set(on);
    }

    fn text_around(&self, around: Option<&krate_doc::Around>) {
        self.view.set_around(around);
    }

    fn text_input(&self, caret: Option<[f64; 4]>) {
        self.view.set_caret(caret);
    }

    fn rest(&self) {
        if let Ok(mut picture) = self.picture.try_borrow_mut() {
            picture.rest();
        }
    }

    fn redraw(&self) {
        self.wants.set(true);
        // Stop the link immediately when a timer takes over.
        self.follow();
        if matches!(self.pace(), Pace::At(_)) {
            super::wake();
        }
    }

    fn present(&self, scene: &Scene) {
        // The pictures of its page are not taken from the window.
        if self.offscreen {
            return;
        }
        let Ok(mut picture) = self.picture.try_borrow_mut() else {
            return;
        };
        if !picture.present(scene, self.size()) {
            // The window server has all pictures. The next one is on its way.
            self.wants.set(true);
        }
    }

    fn access(&self, access: Access) {
        self.view.access(access);
    }

    fn drag(&self, edge: Option<Edge>) -> Result<()> {
        if edge.is_some() {
            return Err(Feature::Resize.missing());
        }
        self.view.forget_buttons();
        kit(Ok(()), |kit| kit.desk.drag(&self.frame))
    }

    fn set_look(&self, _: &Look, look: &Look) -> Result<()> {
        let glass = look.glass();
        if let Ok(picture) = self.picture.try_borrow() {
            picture.set_glass(glass);
        }
        self.view.set_glass(glass);
        self.redraw();
        self.frame.dress(look)
    }

    fn set_min_size(&self, width: i32, height: i32) {
        let size = NSSize::new(width.max(1).into(), height.max(1).into());
        if self.frame.frame.contentMinSize() != size {
            self.frame.frame.setContentMinSize(size);
        }
    }

    fn read_chrome(&self, state: &mut ChromeState) {
        self.frame.read_chrome(state);
    }

    fn change_chrome(&self, change: &ChromeChange) -> Result<()> {
        use ChromeChange as C;
        match change {
            C::DocumentEdited(on) => self.frame.set_edited(*on),
            C::RepresentedFile(path) => self.frame.represent(path),
            C::MergeWindows => self.frame.merge_windows(),
            C::MoveTabToNewWindow => self.frame.leave_tabs(),
            other => return Err(other.feature().missing()),
        }
        Ok(())
    }

    fn title_bar_double_click(&self) -> bool {
        self.frame.double_click()
    }

    fn set_tabbing(&self, id: &str, mode: &str) {
        self.frame.set_tabbing(id, mode);
    }

    fn tabs(&self) -> Vec<WindowRef> {
        self.frame.tab_group()
    }

    fn begin_sheet(&self, child: WindowRef) {
        if let Some(child) = kit(None, |kit| kit.window(child)) {
            self.frame.begin_sheet(&child.frame);
            child.look();
        }
    }

    fn end_sheet(&self, child: WindowRef) {
        if let Some(child) = kit(None, |kit| kit.window(child)) {
            self.frame.end_sheet(&child.frame);
        }
    }

    fn share(&self, items: &ShareItems) {
        kit((), |kit| kit.desk.show_share(&self.frame, items));
    }
}
