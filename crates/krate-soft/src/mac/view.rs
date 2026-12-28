//! The view a window is drawn into, and all of its input.

use std::cell::{Cell, OnceCell, RefCell};

use krate_doc::{Around, Button, CursorIcon, KeyPress};
use krate_native_platform::WindowRef;
use krate_doc::editing::transfer::{Allowed, Effect};
use krate_native_platform::backend::mac::{
    clipboard, drag_entries, drag_items, drag_types, take_drops,
};
use krate_native_platform::clipboard::TEXT;
use krate_native_platform::menu::PageCommand;
use krate_native_renderer::window::{Access, DragSource, Ime, WindowEvent};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
    msg_send,
    sel,
};
use objc2_app_kit::{
    NSCursor, NSDragOperation, NSDraggingContext, NSDraggingInfo, NSDraggingItem,
    NSDraggingSession, NSDraggingSource, NSEvent, NSImage, NSMenuItem, NSResponder, NSTextInputClient,
    NSTextInputContext, NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_foundation::{
    NSArray, NSData, NSAttributedString, NSAttributedStringKey, NSNotFound, NSObject, NSPoint, NSRange,
    NSRangePointer, NSRect, NSSize, NSString, NSUInteger,
};
use objc2_quartz_core::{CADisplayLink, CALayer};

use super::access::Voice;
use super::kit;
use crate::apple::typing::{self, Act, Told, bytes, told};
use crate::apple::{cursors, keys, places, scroll};

/// What the view knows between two events.
pub struct Now {
    id: WindowRef,
    /// What is behind the window shows through.
    glass: Cell<bool>,
    cursor: Cell<CursorIcon>,
    /// Buttons that went down here and have not come up, as
    /// `NSEvent.pressedMouseButtons` has them.
    down: Cell<usize>,
    /// The press of the left button counts as one of the right.
    as_right: Cell<bool>,
    /// The caret of the text field with the keyboard, in pixels of the window.
    caret: Cell<Option<[f64; 4]>>,
    /// The text an input method composes.
    marked: RefCell<String>,
    /// The selection in what is composed, in bytes.
    within: Cell<(usize, usize)>,
    /// The text about the caret.
    around: RefCell<Option<Around>>,
    /// What AppKit asks for while it handles a key.
    acts: RefCell<Option<Vec<Act>>>,
    /// The key the page heard before the menus did: its time and its code.
    heard: Cell<Option<(u64, u16)>>,
    voice: OnceCell<Voice>,
    /// The last event of the left button, which a drag begins with.
    last: RefCell<Option<Retained<NSEvent>>>,
    /// What the app said a drop would do.
    answer: Cell<Effect>,
    /// What may be done with what is dragged from here.
    offered: Cell<Allowed>,
}

define_class!(
    // SAFETY: the overrides keep to what NSView asks of them, and the class does
    // not implement Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateCanvas"]
    #[ivars = Now]
    pub struct Canvas;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Canvas {}

    impl Canvas {
        /// Counts from the top, like pages.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            !self.ivars().glass.get()
        }

        /// Only regions of the page move a window.
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn moves_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        /// The layer in this one has the pixels, and AppKit draws none.
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {}

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: the same method of NSView.
            unsafe { msg_send![super(self), setFrameSize: size] }
            self.resized();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_scale(&self) {
            // SAFETY: the same method of NSView.
            unsafe { msg_send![super(self), viewDidChangeBackingProperties] }
            self.resized();
        }

        /// The display wants a picture.
        #[unsafe(method(krateFrame:))]
        fn frame_due(&self, _: &CADisplayLink) {
            super::frame(self.ivars().id);
        }

        // The pointer.

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            // Control makes it a click of the right button, as everywhere here.
            let right = event.modifierFlags().0 as u64 & keys::CONTROL != 0;
            self.ivars().as_right.set(right);
            self.pressed(event, right, 0);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.pressed(event, true, 1);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            let number = event.buttonNumber();
            self.moved(event);
            match number {
                2 => self.button(event, Button::Auxiliary, 2),
                3 => self.tell(WindowEvent::History(-1)),
                4 => self.tell(WindowEvent::History(1)),
                _ => {}
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let right = self.ivars().as_right.replace(false);
            self.released(event, if right { Button::Secondary } else { Button::Main }, 0);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.released(event, Button::Secondary, 1);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            if event.buttonNumber() == 2 {
                self.released(event, Button::Auxiliary, 2);
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.release_lost();
            self.moved(event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.ivars().last.replace(Some(event.retain()));
            self.moved(event);
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.moved(event);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            self.moved(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.moved(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _: &NSEvent) {
            self.tell(WindowEvent::Leave);
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _: &NSEvent) {
            cursor(self.ivars().cursor.get()).set();
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let by = (event.scrollingDeltaX(), event.scrollingDeltaY());
            let phases = (event.phase().0 as u64, event.momentumPhase().0 as u64);
            let precise = event.hasPreciseScrollingDeltas();
            if let Some(swipe) = scroll::scroll(by, precise, phases, self.scale()) {
                self.moved(event);
                self.tell(WindowEvent::Swipe(swipe, self.mods(event)));
            }
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, event: &NSEvent) {
            let by = event.magnification();
            if by != 0.0 {
                self.moved(event);
                self.tell(WindowEvent::Pinch(by, self.mods(event)));
            }
        }

        // The keyboard.

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.key(event);
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            self.tell(WindowEvent::Release(press(event)));
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            let flags = event.modifierFlags().0 as u64;
            let Some((key, down)) = keys::modifier(event.keyCode(), flags) else {
                return;
            };
            self.tell(if down {
                WindowEvent::Press(key)
            } else {
                WindowEvent::Release(key)
            });
        }

        /// Views are asked before the menu bar. The page hears of the key now, as
        /// it does in WebKit, and may keep it from the menus.
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            self.asks_page(event)
        }

        /// Without a text field there is nothing to compose.
        #[unsafe(method_id(inputContext))]
        fn input_context(&self) -> Option<Retained<NSTextInputContext>> {
            if self.ivars().caret.get().is_none() {
                None
            } else {
                // SAFETY: the same method of NSView.
                unsafe { msg_send![super(self), inputContext] }
            }
        }

        // What the menus send. Undo and redo are missing, so that AppKit switches
        // their items off.

        #[unsafe(method(undo:))]
        fn undo(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::Undo));
        }

        #[unsafe(method(redo:))]
        fn redo(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::Redo));
        }

        #[unsafe(method(cut:))]
        fn cut(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::Cut));
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::Copy));
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::Paste));
        }

        #[unsafe(method(delete:))]
        fn delete(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::Delete));
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _: Option<&AnyObject>) {
            self.tell(WindowEvent::Edit(PageCommand::SelectAll));
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            self.can_do(item.action())
        }

        // Dragging over the view.

        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag_over(info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag_over(info)
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            self.tell(WindowEvent::DragLeave);
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let (x, y) = self.pixels(info.draggingLocation());
            let data = drag_entries(info);
            self.ask(WindowEvent::DragDrop { x, y, mods: modifiers(), data }) != Effect::None
        }
    }

    // What a page drags elsewhere.
    unsafe impl NSDraggingSource for Canvas {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            operations(self.ivars().offered.get())
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _: &NSDraggingSession, _: NSPoint, done: NSDragOperation) {
            let effect = if done.contains(NSDragOperation::Move) {
                Effect::Move
            } else if done.contains(NSDragOperation::Copy) {
                Effect::Copy
            } else if done.contains(NSDragOperation::Link) {
                Effect::Link
            } else {
                Effect::None
            };
            self.tell(WindowEvent::DragDone(effect));
        }
    }

    // What assistive technologies ask.
    impl Canvas {
        #[unsafe(method(accessibilityChildren))]
        fn ax_children(&self) -> *mut AnyObject {
            self.voice(Voice::children)
        }

        #[unsafe(method(accessibilityFocusedUIElement))]
        fn ax_focus(&self) -> *mut AnyObject {
            self.voice(Voice::focus)
        }

        #[unsafe(method(accessibilityHitTest:))]
        fn ax_hit_test(&self, at: NSPoint) -> *mut AnyObject {
            self.voice(|voice| voice.hit_test(at))
        }
    }

    // SAFETY: the methods have the types of the protocol.
    unsafe impl NSTextInputClient for Canvas {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, text: &AnyObject, over: NSRange) {
            if self.ivars().marked.take().is_empty() {
                self.replace(over);
            }
            self.act(Act::Insert(text_of(text)));
        }

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, command: Sel) {
            self.act(Act::Command(command.name().to_string_lossy().into_owned()));
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, text: &AnyObject, selected: NSRange, over: NSRange) {
            if self.ivars().marked.borrow().is_empty() {
                self.replace(over);
            }
            let text = text_of(text);
            let selected = bytes(&text, selected.location, selected.length);
            self.ivars().within.set(selected.unwrap_or_default());
            self.ivars().marked.replace(text.clone());
            self.act(Act::Mark(text, selected));
        }

        /// What was composed stays as it is.
        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            let text = self.ivars().marked.take();
            if !text.is_empty() {
                self.act(Act::Insert(text));
            }
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            let now = self.ivars();
            if now.caret.get().is_none() {
                return NSRange::new(NSNotFound as usize, 0);
            }
            let (marked, around) = (now.marked.borrow(), now.around.borrow());
            let (start, length) = typing::selected(around.as_ref(), &marked, now.within.get());
            NSRange::new(start, length)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            match self.ivars().marked.borrow().encode_utf16().count() {
                0 => NSRange::new(NSNotFound as usize, 0),
                length => NSRange::new(typing::origin(self.ivars().around.borrow().as_ref()), length),
            }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            !self.ivars().marked.borrow().is_empty()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn substring(&self, asked: NSRange, actual: NSRangePointer) -> Option<Retained<NSAttributedString>> {
            self.read(asked, actual)
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        /// Where the caret is on the screen, for the list of candidates.
        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, _: NSRange, _: NSRangePointer) -> NSRect {
            let caret = self.ivars().caret.get().unwrap_or_default();
            let [x, y, width, height] = places::points(caret, self.scale());
            let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
            let rect = self.convertRect_toView(rect, None);
            self.window().map_or(rect, |w| w.convertRectToScreen(rect))
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _: NSPoint) -> NSUInteger {
            NSNotFound as usize
        }
    }
);

/// The text of a string with or without attributes.
fn text_of(text: &AnyObject) -> String {
    if let Some(text) = text.downcast_ref::<NSAttributedString>() {
        return text.string().to_string();
    }
    let text = text.downcast_ref::<NSString>();
    text.map(|t| t.to_string()).unwrap_or_default()
}

fn modifiers() -> u32 {
    keys::mods(NSEvent::modifierFlags_class().0 as u64)
}

fn operation(effect: Effect) -> NSDragOperation {
    match effect {
        Effect::None => NSDragOperation::None,
        Effect::Copy => NSDragOperation::Copy,
        Effect::Link => NSDragOperation::Link,
        Effect::Move => NSDragOperation::Move,
    }
}

fn operations(allowed: Allowed) -> NSDragOperation {
    let mut out = NSDragOperation::None;
    for (on, one) in [
        (allowed.copy, NSDragOperation::Copy),
        (allowed.link, NSDragOperation::Link),
        (allowed.moves, NSDragOperation::Move),
    ] {
        if on || allowed.unset {
            out |= one;
        }
    }
    out
}

fn press(event: &NSEvent) -> KeyPress {
    let text = |s: Option<Retained<NSString>>| s.map(|s| s.to_string()).unwrap_or_default();
    let chars = text(event.characters());
    let plain = text(event.charactersIgnoringModifiers());
    let flags = event.modifierFlags().0 as u64;
    let repeat = event.isARepeat();
    keys::press(event.keyCode(), &chars, &plain, flags, repeat)
}

fn stamp(event: &NSEvent) -> (u64, u16) {
    (event.timestamp().to_bits(), event.keyCode())
}

fn cursor(icon: CursorIcon) -> Retained<NSCursor> {
    let class = NSCursor::class();
    for name in cursors::methods(icon) {
        let method = Sel::register(name);
        // SAFETY: each of the methods, where there is one, takes nothing and gives
        // a cursor.
        let found: Option<Retained<NSCursor>> = unsafe {
            let has: bool = msg_send![class, respondsToSelector: method];
            has.then(|| msg_send![class, performSelector: method])
                .flatten()
        };
        if let Some(found) = found {
            return found;
        }
    }
    NSCursor::arrowCursor()
}

impl Canvas {
    /// A view that shows a layer.
    pub fn new(
        mtm: MainThreadMarker,
        id: WindowRef,
        frame: NSRect,
        layer: &CALayer,
    ) -> Retained<Self> {
        let view = Self::alloc(mtm).set_ivars(Now {
            id,
            glass: Cell::default(),
            cursor: Cell::new(CursorIcon::Default),
            down: Cell::new(0),
            as_right: Cell::new(false),
            caret: Cell::default(),
            marked: RefCell::default(),
            within: Cell::default(),
            around: RefCell::default(),
            acts: RefCell::default(),
            heard: Cell::default(),
            voice: OnceCell::new(),
            last: RefCell::default(),
            answer: Cell::default(),
            offered: Cell::default(),
        });
        // SAFETY: the designated initializer of NSView.
        let view: Retained<Self> = unsafe { msg_send![super(view), initWithFrame: frame] };
        view.setWantsLayer(true);
        if let Some(around) = view.layer() {
            around.addSublayer(layer);
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the view is the owner, and has the methods for these events. The
        // area does not hold on to it.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&area);
        take_drops(&view);
        let _ = view.ivars().voice.set(Voice::new(&view, id));
        view
    }

    fn voice(&self, question: impl FnOnce(&Voice) -> *mut AnyObject) -> *mut AnyObject {
        let ask = || {
            self.ivars()
                .voice
                .get()
                .map_or(std::ptr::null_mut(), question)
        };
        // A panic must not unwind into AppKit.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask)).unwrap_or(std::ptr::null_mut())
    }

    pub fn access(&self, access: Access) {
        if let Some(voice) = self.ivars().voice.get() {
            voice.update(access);
        }
    }

    fn tell(&self, event: WindowEvent) {
        kit((), |kit| kit.tell(self.ivars().id, event));
    }

    fn scale(&self) -> f64 {
        self.window().map_or(1.0, |w| w.backingScaleFactor())
    }

    /// Tells the app and takes its answer, which AppKit waits for.
    fn ask(&self, event: WindowEvent) -> Effect {
        self.ivars().answer.set(Effect::None);
        self.tell(event);
        self.ivars().answer.get()
    }

    fn drag_over(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let mask = info.draggingSourceOperationMask();
        let allowed = Allowed {
            copy: mask.contains(NSDragOperation::Copy),
            link: mask.contains(NSDragOperation::Link),
            moves: mask.contains(NSDragOperation::Move),
            unset: false,
        };
        let (x, y) = self.pixels(info.draggingLocation());
        let types = drag_types(info);
        let mods = modifiers();
        let effect = self.ask(WindowEvent::DragOver { x, y, mods, types, allowed });
        operation(effect) & mask
    }

    /// See [`Canvas::ask`]: the answer of `OsWindow::drag_answer`.
    pub fn drag_answer(&self, effect: Effect) {
        self.ivars().answer.set(effect);
    }

    /// Takes what a page drags on from the press that is going on. False without one.
    pub fn start_drag(&self, source: DragSource) -> bool {
        if self.ivars().down.get() == 0 {
            return false;
        }
        let Some(event) = self.ivars().last.borrow().clone() else {
            return false;
        };
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        // Each item needs a place; without contents none is drawn. The first one
        // has the picture of what is dragged.
        let mut frame = NSRect::new(at, NSSize::new(1.0, 1.0));
        let picture = source.image.as_ref().and_then(|image| {
            let [x, y, width, height] = places::drag_frame(
                (at.x, at.y),
                source.hot,
                (image.width, image.height),
                self.scale(),
            );
            let mut png = Vec::new();
            image.write_png(&mut png).ok()?;
            let made = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&png))?;
            frame = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
            Some(made)
        });
        let items: Vec<_> = drag_items(&source.entries)
            .iter()
            .enumerate()
            .map(|(i, writer)| {
                let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), writer);
                let contents = picture.as_deref().filter(|_| i == 0);
                // SAFETY: an NSImage is what an item draws.
                unsafe {
                    let contents = contents.map(|p| -> &AnyObject { p });
                    item.setDraggingFrame_contents(frame, contents);
                }
                item
            })
            .collect();
        if items.is_empty() {
            return false;
        }
        self.ivars().offered.set(source.allowed);
        // The press is the drag's now: its release is not heard of here.
        self.ivars().down.set(0);
        let items = NSArray::from_retained_slice(&items);
        self.beginDraggingSessionWithItems_event_source(&items, &event, ProtocolObject::from_ref(self));
        true
    }

    /// The size or the scale changed. The new picture is shown together with the
    /// new frame, because both are in the transaction of AppKit.
    fn resized(&self) {
        kit((), |kit| {
            // The first sizes come before the window is known.
            let Some(window) = kit.window(self.ivars().id) else {
                return;
            };
            window.fit();
            window.frame.place_lights();
            kit.tell(window.id, WindowEvent::Resized);
            window.paint(kit);
        });
    }

    /// A place in the window, in pixels from the corner of the view.
    fn pixels(&self, at: NSPoint) -> (f64, f64) {
        let at = self.convertPoint_fromView(at, None);
        let scale = self.scale();
        (at.x * scale, at.y * scale)
    }

    fn mods(&self, event: &NSEvent) -> u32 {
        keys::mods(event.modifierFlags().0 as u64)
    }

    fn moved(&self, event: &NSEvent) {
        let (x, y) = self.pixels(event.locationInWindow());
        let mods = self.mods(event);
        self.tell(WindowEvent::Move { x, y, mods });
    }

    fn pressed(&self, event: &NSEvent, right: bool, bit: usize) {
        self.ivars().last.replace(Some(event.retain()));
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
        self.moved(event);
        let button = if right {
            Button::Secondary
        } else {
            Button::Main
        };
        self.button(event, button, bit);
    }

    fn button(&self, event: &NSEvent, button: Button, bit: usize) {
        let down = &self.ivars().down;
        down.set(down.get() | 1 << bit);
        let mods = self.mods(event);
        self.tell(WindowEvent::Down { button, mods });
    }

    fn released(&self, event: &NSEvent, button: Button, bit: usize) {
        let down = &self.ivars().down;
        // The press was not here, or its end was told already.
        if down.get() & 1 << bit == 0 {
            return;
        }
        down.set(down.get() & !(1 << bit));
        self.moved(event);
        let mods = self.mods(event);
        self.tell(WindowEvent::Up { button, mods });
    }

    /// Tells of the buttons that came up while a menu or a dialog had the events.
    pub fn release_lost(&self) {
        let now = self.ivars();
        let lost = now.down.get() & !NSEvent::pressedMouseButtons();
        if lost == 0 {
            return;
        }
        now.down.set(now.down.get() & !lost);
        let main = if now.as_right.get() && lost & 1 != 0 {
            now.as_right.set(false);
            Button::Secondary
        } else {
            Button::Main
        };
        let buttons = [main, Button::Secondary, Button::Auxiliary];
        for (bit, button) in buttons.into_iter().enumerate() {
            if lost & 1 << bit != 0 {
                self.tell(WindowEvent::Up { button, mods: 0 });
            }
        }
    }

    /// AppKit moves the window now, and the page knows it.
    pub fn forget_buttons(&self) {
        self.ivars().down.set(0);
        self.ivars().as_right.set(false);
    }

    /// AppKit waits, places and hides it.
    pub fn set_tooltip(&self, text: Option<&str>) {
        let new = text.map(NSString::from_str);
        if self.toolTip() != new {
            // Put away first: one that shows keeps its old text otherwise.
            self.setToolTip(None);
            self.setToolTip(new.as_deref());
        }
    }

    pub fn set_glass(&self, glass: bool) {
        self.ivars().glass.set(glass);
    }

    pub fn set_cursor(&self, icon: CursorIcon) {
        self.ivars().cursor.set(icon);
        let Some(window) = self.window() else { return };
        // Another window or view has its own.
        let at = self.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
        if window.isKeyWindow() && self.mouse_inRect(at, self.bounds()) {
            cursor(icon).set();
        }
    }

    /// Whether a command of a menu may have something to do. The view does not know
    /// what is selected, and a field for a password tells nothing of itself.
    fn can_do(&self, action: Option<Sel>) -> bool {
        action != Some(sel!(paste:)) || clipboard::formats().iter().any(|f| f == TEXT)
    }

    /// Shows a key with Command to the page. True when that took it.
    fn asks_page(&self, event: &NSEvent) -> bool {
        let command = event.modifierFlags().0 as u64 & keys::COMMAND != 0;
        if !command || !self.has_keyboard() || !self.ivars().marked.borrow().is_empty() {
            return false;
        }
        let key = press(event);
        let taken = kit(false, |kit| {
            let app = kit.app();
            app.is_some_and(|app| app.key_first(self.ivars().id, &key))
        });
        super::wake();
        // When no menu wants it either, it comes again as `keyDown:`.
        self.ivars().heard.set((!taken).then(|| stamp(event)));
        taken
    }

    // Text.

    fn has_keyboard(&self) -> bool {
        let Some(window) = self.window() else {
            return false;
        };
        let first = window.firstResponder();
        let own: *const Self = self;
        let is_own = first.is_some_and(|f| std::ptr::eq(Retained::as_ptr(&f).cast(), own));
        is_own && window.isKeyWindow()
    }

    /// Where the caret of the text field is that has the keyboard, in pixels from
    /// the corner of the view, or that none has it.
    pub fn set_caret(&self, caret: Option<[f64; 4]>) {
        let now = self.ivars();
        let before = now.caret.get();
        if caret.is_none() && !now.marked.take().is_empty() {
            // The field has gone with what was composed in it.
            if let Some(context) = self.inputContext() {
                context.discardMarkedText();
            }
        }
        now.caret.set(caret);
        if before != caret
            && let Some(context) = self.inputContext()
        {
            context.invalidateCharacterCoordinates();
        }
    }

    fn act(&self, act: Act) {
        if let Some(acts) = &mut *self.ivars().acts.borrow_mut() {
            acts.push(act);
            return;
        }
        // Not by a key: the list of candidates, the palette of emoji, dictation.
        self.type_it(match act {
            Act::Insert(text) => Told::Commit(text),
            Act::Mark(text, at) => Told::Preedit(text, at),
            Act::Command(name) => Told::Commands(vec![name]),
            Act::Select(range) => Told::Select(range),
        });
    }

    fn type_it(&self, what: Told) {
        self.tell(match what {
            Told::Press(press) => WindowEvent::Press(press),
            Told::Commands(names) => WindowEvent::Commands(names),
            Told::Preedit(text, at) => WindowEvent::Ime(Ime::Preedit(text, at)),
            Told::Commit(text) => WindowEvent::Ime(Ime::Commit(text)),
            Told::Select(range) => WindowEvent::Ime(Ime::Select(range)),
        });
    }

    /// The part of the text about the caret that an input method asks for.
    fn read(&self, asked: NSRange, actual: NSRangePointer) -> Option<Retained<NSAttributedString>> {
        let around = self.ivars().around.borrow();
        let text = typing::document(around.as_ref()?, &self.ivars().marked.borrow());
        let (part, start, length) = typing::substring(&text, asked.location, asked.length);
        if !actual.is_null() {
            // SAFETY: AppKit gives a place to write the range to, or none.
            unsafe { actual.write(NSRange::new(start, length)) };
        }
        let part = NSString::from_str(&part);
        Some(NSAttributedString::initWithString(NSAttributedString::alloc(), &part))
    }

    /// An input method names a range that its next text takes the place of.
    fn replace(&self, over: NSRange) {
        if over.location == NSNotFound as usize {
            return;
        }
        let around = self.ivars().around.borrow();
        let range = around
            .as_ref()
            .and_then(|a| typing::replaced(a, over.location, over.length));
        drop(around);
        if let Some(range) = range {
            self.act(Act::Select(range));
        }
    }

    pub fn set_around(&self, around: Option<&Around>) {
        self.ivars().around.replace(around.cloned());
    }

    fn key(&self, event: &NSEvent) {
        let now = self.ivars();
        let mut press = press(event);
        let heard = now.heard.take() == Some(stamp(event));
        if now.caret.get().is_none() {
            press.commands = keys::bindings(&press);
            match (heard, press.commands.take()) {
                (true, None) => {}
                (true, Some(commands)) => self.tell(WindowEvent::Commands(commands)),
                (false, commands) => {
                    press.commands = commands;
                    self.tell(WindowEvent::Press(press));
                }
            }
            return;
        }
        let composing = !now.marked.borrow().is_empty();
        now.acts.replace(Some(Vec::new()));
        if let Some(context) = self.inputContext() {
            context.handleEvent(event);
        }
        let acts = now.acts.take().unwrap_or_default();
        if acts.iter().any(|a| matches!(a, Act::Insert(_))) {
            NSCursor::setHiddenUntilMouseMoves(true);
        }
        for what in told(press, acts, composing, heard) {
            self.type_it(what);
        }
    }
}
