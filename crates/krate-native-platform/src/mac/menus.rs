//! The menu bar of the app and menus that pop up.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags,
    NSMenu, NSMenuItem,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSProcessInfo, NSString};

use super::window::MacWindow;
use super::{AppDelegate, callback, quit_action};
use crate::keys::Accelerator;
use crate::menu::{Commands, ItemKind, MenuItem, label};
use crate::tray::TrayEvent;
use crate::{Event, WindowRef};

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
            callback((), |core| {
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
                if clicks.tray {
                    if !id.is_empty() {
                        core.emit(Event::Tray(TrayEvent::menu(id)));
                    }
                    return;
                }
                let window = clicks.window.or_else(|| core.native.key_window());
                core.menu_clicked(id, window, checked);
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
        Self::with(mtm, items, window, false)
    }

    pub fn for_tray(mtm: MainThreadMarker, items: &[MenuItem]) -> Retained<Self> {
        Self::with(mtm, items, None, true)
    }

    fn with(
        mtm: MainThreadMarker,
        items: &[MenuItem],
        window: Option<WindowRef>,
        tray: bool,
    ) -> Retained<Self> {
        let clicks = Clicks {
            commands: RefCell::new(Commands::new(items)),
            items: RefCell::default(),
            off: RefCell::default(),
            window,
            tray,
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

pub struct Menus {
    bar: Retained<NSMenu>,
    /// The items the app added to the bar, and their target.
    own: RefCell<Option<(Vec<Retained<NSMenuItem>>, Retained<Target>)>>,
    /// The target of the last menu that popped up. The click may come when
    /// the menu is gone.
    popped: RefCell<Option<Retained<Target>>>,
}

impl Menus {
    /// Installs the menus every app has. Without "Edit" the keys for copying
    /// and pasting never reach a webview.
    pub fn new(mtm: MainThreadMarker, app: &NSApplication, delegate: &AppDelegate) -> Self {
        let bar = NSMenu::new(mtm);
        let add = |title: &str, items: &[(&str, Option<Sel>, &str)]| {
            let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &text(title));
            for (title, action, key) in items {
                if title.is_empty() {
                    menu.addItem(&NSMenuItem::separatorItem(mtm));
                    continue;
                }
                let key = Accelerator::parse(key);
                let item = new_item(mtm, title, *action, key.as_ref());
                if [
                    quit_action(),
                    sel!(krateZoomIn:),
                    sel!(krateZoomOut:),
                    sel!(krateZoomReset:),
                ]
                .map(Some)
                .contains(action)
                {
                    let target: &AnyObject = delegate;
                    // SAFETY: the app owns the delegate for as long as it runs.
                    unsafe { item.setTarget(Some(target)) };
                }
                menu.addItem(&item);
            }
            let top = new_item(mtm, title, None, None);
            top.setSubmenu(Some(&menu));
            bar.addItem(&top);
            menu
        };
        let name = NSProcessInfo::processInfo().processName().to_string();
        let name = if name.trim().is_empty() { "App" } else { &name };
        add(
            name,
            &[(&format!("Quit {name}"), Some(quit_action()), "Cmd+Q")],
        );
        add(
            "Edit",
            &[
                ("Undo", Some(sel!(undo:)), "Cmd+Z"),
                ("Redo", Some(sel!(redo:)), "Cmd+Shift+Z"),
                ("", None, ""),
                ("Cut", Some(sel!(cut:)), "Cmd+X"),
                ("Copy", Some(sel!(copy:)), "Cmd+C"),
                ("Paste", Some(sel!(paste:)), "Cmd+V"),
                ("Select All", Some(sel!(selectAll:)), "Cmd+A"),
            ],
        );
        add(
            "View",
            &[
                ("Zoom In", Some(sel!(krateZoomIn:)), "Cmd+="),
                // What Shift makes of that key.
                ("Zoom In", Some(sel!(krateZoomIn:)), "Cmd+Shift+="),
                ("Zoom Out", Some(sel!(krateZoomOut:)), "Cmd+-"),
                ("Actual Size", Some(sel!(krateZoomReset:)), "Cmd+0"),
            ],
        );
        let windows = add(
            "Window",
            &[
                ("Minimize", Some(sel!(performMiniaturize:)), "Cmd+M"),
                ("Zoom", Some(sel!(performZoom:)), ""),
                ("Close", Some(sel!(performClose:)), "Cmd+W"),
            ],
        );
        app.setMainMenu(Some(&bar));
        app.setWindowsMenu(Some(&windows));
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
        let target = Target::new(mtm, items, Some(id));
        let menu = NSMenu::new(mtm);
        target.fill(&menu, items);
        self.popped.replace(Some(target));
        match at {
            Some((x, y)) => {
                let p = NSPoint::new(x.into(), y.into());
                menu.popUpMenuPositioningItem_atLocation_inView(None, p, Some(&window.content))
            }
            None => {
                let p = NSEvent::mouseLocation();
                menu.popUpMenuPositioningItem_atLocation_inView(None, p, None)
            }
        };
    }
}
