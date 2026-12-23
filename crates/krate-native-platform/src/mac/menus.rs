//! The menu bar of the app and menus that pop up.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags,
    NSMenu, NSMenuItem, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSString};

use super::desk::{AppDelegate, host};
use super::window::MacWindow;
use crate::keys::Accelerator;
use crate::layout::Rect;
use crate::macmenu::{Entry, Role, Top, is_of_app};
use crate::menu::{Commands, ItemKind, ListEntry, MenuItem, label};
use crate::tray::TrayEvent;
use crate::{Event, WindowRef};

/// Hears which item was chosen, by its number in the order of the tree without
/// separators and items that open a menu, and the mark it has now.
pub type Chosen = Box<dyn Fn(usize, bool)>;

/// What the clicks on one menu mean.
#[derive(Default)]
pub struct Clicks {
    commands: RefCell<Commands>,
    items: RefCell<Vec<Retained<NSMenuItem>>>,
    /// Which of the items are switched off.
    off: RefCell<Vec<bool>>,
    /// `None` is the window with the keyboard.
    window: Option<WindowRef>,
    /// The menu of the tray icon.
    tray: bool,
    /// Gets the choice in place of the app.
    chosen: Option<Chosen>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateMenuTarget"]
    #[ivars = Clicks]
    /// The target of the items of one menu. The items do not hold on to it.
    pub struct Target;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(krateMenu:))]
        fn clicked(&self, item: &NSMenuItem) {
            host((), |h| {
                let clicks = self.ivars();
                let number = usize::try_from(item.tag()).unwrap_or(usize::MAX);
                let clicked = clicks.commands.borrow_mut().click(number);
                let Some((id, checked, marks)) = clicked else {
                    return;
                };
                for (number, on) in marks {
                    if let Some(item) = clicks.items.borrow().get(number) {
                        item.setState(if on {
                            NSControlStateValueOn
                        } else {
                            NSControlStateValueOff
                        });
                    }
                }
                if let Some(chosen) = &clicks.chosen {
                    chosen(number, checked);
                    return;
                }
                if clicks.tray {
                    if !id.is_empty() {
                        h.emit(Event::Tray(TrayEvent::menu(id)));
                    }
                    return;
                }
                let window = clicks.window.or_else(|| h.desk().key_window());
                h.emit(Event::Menu {
                    id,
                    window,
                    checked,
                });
            });
        }

        /// WebKit's menu asks this of every item before it shows.
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            let number = usize::try_from(item.tag()).unwrap_or(usize::MAX);
            self.ivars().off.borrow().get(number) != Some(&true)
        }
    }
);

fn text(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

impl Target {
    fn new(mtm: MainThreadMarker, items: &[MenuItem], window: Option<WindowRef>) -> Retained<Self> {
        Self::with(mtm, items, window, false, None)
    }

    pub fn for_tray(mtm: MainThreadMarker, items: &[MenuItem]) -> Retained<Self> {
        Self::with(mtm, items, None, true, None)
    }

    fn with(
        mtm: MainThreadMarker,
        items: &[MenuItem],
        window: Option<WindowRef>,
        tray: bool,
        chosen: Option<Chosen>,
    ) -> Retained<Self> {
        let clicks = Clicks {
            commands: RefCell::new(Commands::new(items)),
            items: RefCell::default(),
            off: RefCell::default(),
            window,
            tray,
            chosen,
        };
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(clicks)), init] }
    }

    /// Adds items to a menu. Their tags are the numbers of [`Commands`].
    pub fn fill(&self, menu: &NSMenu, items: &[MenuItem]) {
        // Only the app switches items off, not the responder chain.
        menu.setAutoenablesItems(false);
        for item in items {
            if item.kind == ItemKind::Separator {
                menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
                continue;
            }
            let title = label(&item.label, None);
            let key = Accelerator::parse(&item.accelerator);
            let made = new_item(self.mtm(), &title, Some(sel!(krateMenu:)), key.as_ref());
            if item.is_submenu() {
                let sub = NSMenu::initWithTitle(NSMenu::alloc(self.mtm()), &text(&title));
                self.fill(&sub, &item.submenu);
                made.setSubmenu(Some(&sub));
            } else {
                let mut all = self.ivars().items.borrow_mut();
                made.setTag(all.len().cast_signed());
                all.push(made.clone());
                self.ivars().off.borrow_mut().push(item.disabled);
                // SAFETY: the owner of the menu keeps the target alive.
                unsafe { made.setTarget(Some(self)) };
                if item.checked {
                    made.setState(NSControlStateValueOn);
                }
            }
            made.setEnabled(!item.disabled);
            menu.addItem(&made);
        }
    }
}

fn new_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<Sel>,
    key: Option<&Accelerator>,
) -> Retained<NSMenuItem> {
    let equivalent = key.and_then(Accelerator::key_equivalent);
    // SAFETY: the action takes the sender, like every action.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &text(title),
            action,
            &text(equivalent.as_deref().unwrap_or_default()),
        )
    };
    if let (Some(key), Some(_)) = (key, equivalent) {
        let mut mask = NSEventModifierFlags::empty();
        for (on, flag) in [
            (key.command, NSEventModifierFlags::Command),
            (key.control, NSEventModifierFlags::Control),
            (key.shift, NSEventModifierFlags::Shift),
            (key.alt, NSEventModifierFlags::Option),
        ] {
            if on {
                mask |= flag;
            }
        }
        item.setKeyEquivalentModifierMask(mask);
    }
    item
}

/// One of the menus every app has.
fn build(
    mtm: MainThreadMarker,
    app: &NSApplication,
    delegate: &AppDelegate,
    of: &Top,
) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &text(&of.title));
    for entry in &of.entries {
        let item = match entry {
            Entry::Separator => NSMenuItem::separatorItem(mtm),
            Entry::Menu(inner) => {
                let item = new_item(mtm, &inner.title, None, None);
                item.setSubmenu(Some(&build(mtm, app, delegate, inner)));
                item
            }
            Entry::Item { title, action, key } => {
                let key = Accelerator::parse(key);
                let item = new_item(mtm, title, Some(Sel::register(action)), key.as_ref());
                if is_of_app(action) {
                    let target: &AnyObject = delegate;
                    // SAFETY: the app owns the delegate for as long as it runs.
                    unsafe { item.setTarget(Some(target)) };
                }
                item
            }
        };
        menu.addItem(&item);
    }
    match of.role {
        Role::Plain => {}
        Role::Windows => app.setWindowsMenu(Some(&menu)),
        Role::Help => app.setHelpMenu(Some(&menu)),
        Role::Services => app.setServicesMenu(Some(&menu)),
    }
    menu
}

pub struct Menus {
    bar: Retained<NSMenu>,
    /// The items the app added to the bar, and their target.
    own: RefCell<Option<(Vec<Retained<NSMenuItem>>, Retained<Target>)>>,
    /// The target of the last menu that popped up. The click may come when
    /// the menu is gone.
    popped: RefCell<Option<Retained<Target>>>,
}

impl Menus {
    /// Installs the menus every app has.
    pub(super) fn new(
        mtm: MainThreadMarker,
        app: &NSApplication,
        delegate: &AppDelegate,
        menus: &[Top],
    ) -> Self {
        let bar = NSMenu::new(mtm);
        for menu in menus {
            let top = new_item(mtm, &menu.title, None, None);
            top.setSubmenu(Some(&build(mtm, app, delegate, menu)));
            bar.addItem(&top);
        }
        app.setMainMenu(Some(&bar));
        Self {
            bar,
            own: RefCell::default(),
            popped: RefCell::default(),
        }
    }

    /// Puts the menus of the app behind the one with its name.
    pub fn set_bar(&self, mtm: MainThreadMarker, items: &[MenuItem]) {
        if let Some((old, _)) = self.own.take() {
            for item in &old {
                self.bar.removeItem(item);
            }
        }
        if items.is_empty() {
            return;
        }
        let target = Target::new(mtm, items, None);
        // The bar shows menus only, and takes the items one by one.
        let shelf = NSMenu::new(mtm);
        target.fill(&shelf, items);
        let tops: Vec<Retained<NSMenuItem>> = shelf.itemArray().to_vec();
        shelf.removeAllItems();
        for (i, top) in (1..).zip(&tops) {
            self.bar.insertItem_atIndex(top, i);
        }
        self.own.replace(Some((tops, target)));
    }

    /// Adds items to the end of WebKit's own menu.
    pub fn extend(
        &self,
        mtm: MainThreadMarker,
        menu: &NSMenu,
        items: &[MenuItem],
        window: Option<WindowRef>,
    ) {
        if items.is_empty() {
            return;
        }
        let target = Target::new(mtm, items, window);
        let shelf = NSMenu::new(mtm);
        target.fill(&shelf, items);
        let made = shelf.itemArray().to_vec();
        shelf.removeAllItems();
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for item in &made {
            menu.addItem(item);
        }
        self.popped.replace(Some(target));
    }

    /// Shows a menu until the user chooses. This runs an event loop.
    pub fn popup(
        &self,
        mtm: MainThreadMarker,
        id: WindowRef,
        window: &MacWindow,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
    ) {
        self.show(
            mtm,
            Target::new(mtm, items, Some(id)),
            &window.content,
            items,
            at,
        );
    }

    /// The same with somebody who hears the choice. It may come after this has
    /// returned.
    pub fn choose(
        &self,
        mtm: MainThreadMarker,
        over: &NSView,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
        chosen: Chosen,
    ) {
        let target = Target::with(mtm, items, None, false, Some(chosen));
        self.show(mtm, target, over, items, at);
    }

    fn show(
        &self,
        mtm: MainThreadMarker,
        target: Retained<Target>,
        over: &NSView,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
    ) {
        let menu = NSMenu::new(mtm);
        target.fill(&menu, items);
        self.popped.replace(Some(target));
        match at {
            Some((x, y)) => {
                let p = NSPoint::new(x.into(), y.into());
                menu.popUpMenuPositioningItem_atLocation_inView(None, p, Some(over))
            }
            None => {
                let p = NSEvent::mouseLocation();
                menu.popUpMenuPositioningItem_atLocation_inView(None, p, None)
            }
        };
    }

    /// Shows the list of a select over it, with the choice there is under the
    /// pointer, as the system does. The number is that of the entry.
    pub fn list(
        &self,
        mtm: MainThreadMarker,
        over: &NSView,
        entries: &[ListEntry],
        at: Rect,
        chosen: Chosen,
    ) {
        let items: Vec<MenuItem> = entries.iter().map(ListEntry::item).collect();
        let target = Target::with(mtm, &items, None, false, Some(chosen));
        let menu = NSMenu::new(mtm);
        target.fill(&menu, &items);
        menu.setMinimumWidth(at.width.into());
        let made = menu.itemArray().to_vec();
        for (item, entry) in made.iter().zip(entries) {
            // A label is text here, and no mark is taken out of it.
            item.setTitle(&text(&entry.label));
            item.setIndentationLevel(entry.indent.into());
        }
        let current = entries.iter().position(|e| e.selected);
        let current = current.and_then(|n| made.get(n));
        self.popped.replace(Some(target));
        let p = NSPoint::new(at.x.into(), at.y.into());
        menu.popUpMenuPositioningItem_atLocation_inView(current.map(|i| &**i), p, Some(over));
    }
}
