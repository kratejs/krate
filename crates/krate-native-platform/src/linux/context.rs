//! The context menu of a webview.

use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::rc::Rc;

use super::ffi::{List, NULL, Ptr, cstr, text};
use super::window::View;
use super::{Gtk, Owned, api, callback, connect, connect_boxed};
use crate::menu::{
    ContextClick, ContextMode, ContextOf, ContextPolicy, ItemKind, MenuItem, PageCommand, label,
};
use crate::{Error, Event, Result, ViewRef, WindowRef};

/// Bits of `WebKitHitTestResultContext`.
const LINK: u32 = 1 << 2;
const IMAGE: u32 = 1 << 3;
const MEDIA: u32 = 1 << 4;
const EDITABLE: u32 = 1 << 5;
const SELECTION: u32 = 1 << 7;

/// Values of `WebKitContextMenuAction`.
const SPELLING_GUESS: c_int = 21;
const NO_GUESSES: c_int = 22;
const IGNORE_SPELLING: c_int = 23;
const LEARN_SPELLING: c_int = 24;

/// `GdkEventButton`, as far as it is read. The types 4 to 6 are presses.
#[repr(C)]
struct ButtonEvent {
    kind: c_int,
    window: Ptr,
    send_event: i8,
    time: u32,
    x: f64,
    y: f64,
}

/// An item the app added to the engine's menu.
struct Target {
    id: String,
    window: WindowRef,
    /// The state of a check or radio item.
    checked: Option<Cell<bool>>,
}

unsafe extern "C" fn on_action(_: Ptr, _: Ptr, target: Ptr) {
    // SAFETY: the action owns the box; see connect_boxed.
    let target = unsafe { &*target.cast::<Target>() };
    callback((), |gtk| {
        let checked = target.checked.as_ref().is_some_and(|c| {
            c.set(!c.get());
            c.get()
        });
        gtk.emit(Event::Menu {
            id: target.id.clone(),
            window: Some(target.window),
            checked,
        });
    });
}

fn action_item(item: &MenuItem, window: WindowRef) -> Ptr {
    let toggles = matches!(item.kind, ItemKind::Check | ItemKind::Radio);
    let name = c"krate-item".as_ptr();
    // SAFETY: GLib copies the names; the item takes a reference to the action.
    unsafe {
        let gio = &api().gio;
        let action = if toggles {
            let state = (api().glib.g_variant_new_boolean)(c_int::from(item.checked));
            (gio.g_simple_action_new_stateful)(name, NULL, state)
        } else {
            (gio.g_simple_action_new)(name, NULL)
        };
        let Some(action) = Owned::new(action) else {
            return NULL;
        };
        (gio.g_simple_action_set_enabled)(action.0, c_int::from(!item.disabled));
        let target = Target {
            id: item.id.clone(),
            window,
            checked: toggles.then(|| Cell::new(item.checked)),
        };
        connect_boxed(action.0, c"activate", on_action as *const c_void, target);
        let title = cstr(&label(&item.label, None));
        (api().webkit.webkit_context_menu_item_new_from_gaction)(action.0, title.as_ptr(), NULL)
    }
}

fn append(menu: Ptr, items: &[MenuItem], window: WindowRef) {
    let w = &api().webkit;
    for item in items {
        // SAFETY: the menu is alive and takes the items over.
        unsafe {
            let entry = if item.kind == ItemKind::Separator {
                (w.webkit_context_menu_item_new_separator)()
            } else if item.is_submenu() {
                let sub = (w.webkit_context_menu_new)();
                append(sub, &item.submenu, window);
                let title = cstr(&label(&item.label, None));
                (w.webkit_context_menu_item_new_with_submenu)(title.as_ptr(), sub)
            } else {
                action_item(item, window)
            };
            if !entry.is_null() {
                (w.webkit_context_menu_append)(menu, entry);
            }
        }
    }
}

/// What the engine's own menu says about spelling.
#[derive(Default)]
struct Spelling {
    wrong: bool,
    suggestions: Vec<String>,
    learn: Option<Owned>,
}

impl Spelling {
    /// # Safety
    /// The menu must still own this spelling item.
    unsafe fn suggestion(item: Ptr) -> String {
        let api = api();
        let w = &api.webkit;
        // WebKitGTK 2.50 provides the label through the item's GtkAction.
        // SAFETY: the item owns the action. Copy either label before returning.
        unsafe {
            if let Some(title) = w.webkit_context_menu_item_get_title {
                return text(title(item));
            }
            if let (Some(action), Some(label)) = (
                w.webkit_context_menu_item_get_action,
                api.gtk.gtk_action_get_label,
            ) {
                let action = action(item);
                if !action.is_null() {
                    return text(label(action));
                }
            }
        }
        String::new()
    }

    /// # Safety
    /// `menu` is a live `WebKitContextMenu`.
    unsafe fn read(menu: Ptr) -> Self {
        let w = &api().webkit;
        let mut out = Self::default();
        // SAFETY: the menu owns the list and its items.
        unsafe {
            let mut at = (w.webkit_context_menu_get_items)(menu).cast::<List>();
            while !at.is_null() {
                let item = (*at).data;
                at = (*at).next;
                match (w.webkit_context_menu_item_get_stock_action)(item) {
                    SPELLING_GUESS => {
                        out.wrong = true;
                        let title = Self::suggestion(item);
                        if !title.is_empty() {
                            out.suggestions.push(title);
                        }
                    }
                    NO_GUESSES | IGNORE_SPELLING => out.wrong = true,
                    LEARN_SPELLING => {
                        out.wrong = true;
                        out.learn = Some(Owned::share(item));
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

pub fn watch(view: &View) {
    let handler = on_context_menu as *const c_void;
    connect(view.widget(), "context-menu", handler, view.id.0);
}

/// Returns 1 to keep the engine from showing its menu.
unsafe extern "C" fn on_context_menu(
    widget: Ptr,
    menu: Ptr,
    event: Ptr,
    hit: Ptr,
    id: Ptr,
) -> c_int {
    callback(0, |gtk| {
        let Ok((w, view)) = gtk.view(ViewRef(id as usize as u64)) else {
            return 0;
        };
        w.clicked.set(Some(view.id));
        let policy = view
            .context
            .borrow()
            .clone()
            .or_else(|| w.context.borrow().clone())
            .unwrap_or_else(|| gtk.context_policy.borrow().clone());
        match policy.mode {
            ContextMode::Default => return 0,
            ContextMode::None => return 1,
            ContextMode::Extend => {
                if !policy.items.is_empty() {
                    // SAFETY: WebKit passes its live menu.
                    unsafe {
                        let separator = (api().webkit.webkit_context_menu_item_new_separator)();
                        (api().webkit.webkit_context_menu_append)(menu, separator);
                    }
                    append(menu, &policy.items, w.id);
                }
                return 0;
            }
            ContextMode::Custom => {}
        }
        // SAFETY: WebKit passes the live menu, event and hit test.
        let (mut click, bits, spelling) = unsafe {
            let bits = (api().webkit.webkit_hit_test_result_get_context)(hit);
            (
                describe(gtk, bits, hit, widget, w.widget, event),
                bits,
                Spelling::read(menu),
            )
        };
        click.suggestions = spelling.suggestions;
        gtk.learn.replace(spelling.learn);
        let wrong = spelling.wrong;
        let id = view.id;
        let send = move |selection: String| {
            // WebKit selects the misspelled word that is clicked.
            if wrong {
                click.misspelled.clone_from(&selection);
            }
            click.selection_text = selection;
            super::current().emit(Event::ContextMenu { view: id, click });
        };
        if bits & SELECTION != 0 || wrong {
            view.ask("String(window.getSelection())", send);
        } else {
            send(String::new());
        }
        1
    })
}

/// # Safety
/// The pointers are those of a `context-menu` signal, and `window` is the
/// toplevel of `widget`.
unsafe fn describe(
    gtk: &Rc<Gtk>,
    bits: u32,
    hit: Ptr,
    widget: Ptr,
    window: Ptr,
    event: Ptr,
) -> ContextClick {
    let w = &api().webkit;
    let mut click = ContextClick {
        kinds: vec!["page"],
        inspectable: gtk.options.debug,
        ..ContextClick::default()
    };
    // SAFETY: the caller guarantees the pointers.
    unsafe {
        for (bit, kind, uri, into) in [
            (
                LINK,
                "link",
                w.webkit_hit_test_result_get_link_uri,
                &mut click.link_url,
            ),
            (
                IMAGE,
                "image",
                w.webkit_hit_test_result_get_image_uri,
                &mut click.image_url,
            ),
            (
                MEDIA,
                "media",
                w.webkit_hit_test_result_get_media_uri,
                &mut click.media_url,
            ),
        ] {
            if bits & bit != 0 {
                click.kinds.push(kind);
                *into = text(uri(hit));
            }
        }
        if bits & EDITABLE != 0 {
            click.kinds.push("editable");
        }
        if bits & SELECTION != 0 {
            click.kinds.push("selection");
        }
        // The menu key has no position.
        if !event.is_null() && (4..=6).contains(&*event.cast::<c_int>()) {
            let e = &*event.cast::<ButtonEvent>();
            (click.x, click.y) = (e.x as i32, e.y as i32);
            (click.window_x, click.window_y) = (click.x, click.y);
            let (mut x, mut y) = (0, 0);
            let found = (api().gtk.gtk_widget_translate_coordinates)(
                widget, window, click.x, click.y, &raw mut x, &raw mut y,
            );
            if found != 0 {
                (click.window_x, click.window_y) = (x, y);
            }
        }
    }
    click
}

impl Gtk {
    pub fn change_context(&self, of: ContextOf, policy: ContextPolicy) -> Result<()> {
        match of {
            ContextOf::App => drop(self.context_policy.replace(policy)),
            ContextOf::Window(w) => drop(self.window(w)?.context.replace(Some(policy))),
            ContextOf::View(v) => drop(self.view(v)?.1.context.replace(Some(policy))),
        }
        Ok(())
    }

    /// Runs a command in the view of the window that was clicked last.
    pub fn run_in_page(&self, window: WindowRef, command: &PageCommand) -> Result<()> {
        let w = self.window(window)?;
        let views = w.live_views();
        let view = views
            .iter()
            .find(|v| Some(v.id) == w.clicked.get())
            .or_else(|| views.first())
            .ok_or_else(|| Error::failed("the window has no webview"))?;
        let webkit = &api().webkit;
        let editing = match command {
            PageCommand::Undo => c"Undo",
            PageCommand::Redo => c"Redo",
            PageCommand::Cut => c"Cut",
            PageCommand::Copy => c"Copy",
            PageCommand::Paste => c"Paste",
            PageCommand::SelectAll => c"SelectAll",
            PageCommand::Delete => c"Delete",
            PageCommand::Replace(word) => {
                let word = cstr(word);
                // SAFETY: the view is alive; WebKit copies the strings.
                unsafe {
                    (webkit.webkit_web_view_execute_editing_command_with_argument)(
                        view.widget(),
                        c"InsertText".as_ptr(),
                        word.as_ptr(),
                    );
                }
                return Ok(());
            }
            PageCommand::Inspect => {
                if !self.options.debug {
                    return Err(Error::Unsupported("the inspector".into()));
                }
                // SAFETY: the view owns its inspector.
                unsafe {
                    let inspector = (webkit.webkit_web_view_get_inspector)(view.widget());
                    if !inspector.is_null() {
                        (webkit.webkit_web_inspector_show)(inspector);
                    }
                }
                return Ok(());
            }
            PageCommand::Learn => {
                let learn = self.learn.take();
                // SAFETY: the item is held; it owns its action.
                let action = learn.as_ref().map_or(NULL, |item| unsafe {
                    (webkit.webkit_context_menu_item_get_gaction)(item.0)
                });
                if action.is_null() {
                    return Err(Error::Unsupported("the dictionary".into()));
                }
                // SAFETY: as above.
                unsafe { (api().gio.g_action_activate)(action, NULL) };
                return Ok(());
            }
        };
        // SAFETY: the view is alive; WebKit copies the name.
        unsafe {
            (webkit.webkit_web_view_execute_editing_command)(view.widget(), editing.as_ptr());
        }
        Ok(())
    }
}
