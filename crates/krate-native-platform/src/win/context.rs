//! What a right click in a webview does. WebView2 asks before it shows its
//! menu, and tells what was clicked.

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler};
use windows::Win32::Foundation::POINT;
use windows::core::{BOOL, Interface};

use super::webview::text;
use super::{Win, com, wide};
use crate::menu::{ContextClick, ContextMode, ItemKind, MenuItem, label};
use crate::toolkit::Core;
use crate::{Event, ViewRef, WindowRef};

type ComResult<T> = windows::core::Result<T>;

pub fn watch(page: &ICoreWebView2, view: ViewRef) -> ComResult<()> {
    let Ok(page) = page.cast::<ICoreWebView2_11>() else {
        eprintln!("krate: this WebView2 runtime is too old for menus of the app's own");
        return Ok(());
    };
    let asked = move |_, args: Option<ICoreWebView2ContextMenuRequestedEventArgs>| {
        com(|core| args.map_or(Ok(()), |args| on_menu(core, view, &args)))
    };
    let asked = ContextMenuRequestedEventHandler::create(Box::new(asked));
    let mut token = 0;
    // SAFETY: called on the main thread.
    unsafe { page.add_ContextMenuRequested(&asked, &raw mut token) }
}

fn flag(get: impl FnOnce(*mut BOOL) -> ComResult<()>) -> bool {
    let mut out = BOOL(0);
    get(&raw mut out).is_ok() && out.as_bool()
}

fn on_menu(
    core: &Core<Win>,
    view: ViewRef,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
) -> ComResult<()> {
    let policy = core.right_clicked(view);
    // SAFETY: called on the main thread; the arguments live as long as the
    // event.
    unsafe {
        match policy.mode {
            ContextMode::Default => {}
            ContextMode::None => args.SetHandled(true)?,
            ContextMode::Extend => extend(core, view, args, &policy.items)?,
            ContextMode::Custom => {
                args.SetHandled(true)?;
                let click = describe(core, view, args)?;
                core.emit(Event::ContextMenu { view, click });
            }
        }
    }
    Ok(())
}

unsafe fn describe(
    core: &Core<Win>,
    view: ViewRef,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
) -> ComResult<ContextClick> {
    let mut at = POINT::default();
    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_PAGE;
    // SAFETY: the caller guarantees the arguments; every value is written
    // before it is read.
    unsafe {
        args.Location(&raw mut at)?;
        let target = args.ContextMenuTarget()?;
        target.Kind(&raw mut kind)?;
        let (window, _) = core
            .view(view)
            .map_err(|_| windows::Win32::Foundation::E_ABORT)?;
        let scale = window.handle.client().scale;
        let place = core.place_of(view);
        let down = |n: i32| (f64::from(n) / scale).round() as i32;
        let mut click = ContextClick {
            x: down(at.x),
            y: down(at.y),
            window_x: down(at.x + place.x),
            window_y: down(at.y + place.y),
            kinds: vec!["page"],
            inspectable: core.options.debug,
            ..ContextClick::default()
        };
        if flag(|p| target.HasLinkUri(p)) {
            click.kinds.push("link");
            click.link_url = text(|p| target.LinkUri(p));
        }
        if flag(|p| target.HasSourceUri(p)) {
            let source = text(|p| target.SourceUri(p));
            match kind {
                COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE => {
                    click.kinds.push("image");
                    click.image_url = source;
                }
                COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_AUDIO
                | COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_VIDEO => {
                    click.kinds.push("media");
                    click.media_url = source;
                }
                _ => {}
            }
        }
        if flag(|p| target.HasSelection(p)) {
            click.kinds.push("selection");
            click.selection_text = text(|p| target.SelectionText(p));
        }
        if flag(|p| target.IsEditable(p)) {
            click.kinds.push("editable");
            click.suggestions = suggestions(args)?;
            if !click.suggestions.is_empty() {
                click.misspelled.clone_from(&click.selection_text);
            }
        }
        Ok(click)
    }
}

/// The words the engine offers for a misspelled one are items of its menu.
unsafe fn suggestions(args: &ICoreWebView2ContextMenuRequestedEventArgs) -> ComResult<Vec<String>> {
    let mut out = Vec::new();
    // SAFETY: as in describe.
    unsafe {
        let items = args.MenuItems()?;
        let mut count = 0;
        items.Count(&raw mut count)?;
        for i in 0..count {
            let item = items.GetValueAtIndex(i)?;
            if text(|p| item.Name(p)) == "spellCheck" {
                out.push(text(|p| item.Label(p)));
            }
        }
    }
    out.retain(|word| !word.is_empty());
    Ok(out)
}

/// Adds items to the end of the engine's menu.
unsafe fn extend(
    core: &Core<Win>,
    view: ViewRef,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    items: &[MenuItem],
) -> ComResult<()> {
    let environment = core.native.environment.borrow().clone();
    let environment = environment.and_then(|e| e.cast::<ICoreWebView2Environment9>().ok());
    let window = core.view(view).ok().map(|(w, _)| w.id);
    let Some(environment) = environment.filter(|_| !items.is_empty()) else {
        return Ok(());
    };
    // SAFETY: as in describe.
    unsafe {
        let menu = args.MenuItems()?;
        let mut count = 0;
        menu.Count(&raw mut count)?;
        let line = MenuItem {
            kind: ItemKind::Separator,
            ..MenuItem::default()
        };
        for (i, item) in (count..).zip(std::iter::once(&line).chain(items)) {
            menu.InsertValueAtIndex(i, &make(&environment, item, window)?)?;
        }
    }
    Ok(())
}

unsafe fn make(
    environment: &ICoreWebView2Environment9,
    item: &MenuItem,
    window: Option<WindowRef>,
) -> ComResult<ICoreWebView2ContextMenuItem> {
    let kind = match item.kind {
        ItemKind::Separator => COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
        _ if item.is_submenu() => COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU,
        ItemKind::Check => COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_CHECK_BOX,
        ItemKind::Radio => COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_RADIO,
        ItemKind::Normal | ItemKind::Submenu => COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
    };
    // SAFETY: called on the main thread; the label is copied.
    unsafe {
        let name = wide(&label(&item.label, None));
        let made = environment.CreateContextMenuItem(&name, None, kind)?;
        if item.kind == ItemKind::Separator {
            return Ok(made);
        }
        if item.disabled {
            made.SetIsEnabled(false)?;
        }
        if item.is_submenu() {
            let children = made.Children()?;
            for (i, child) in (0..).zip(&item.submenu) {
                children.InsertValueAtIndex(i, &make(environment, child, window)?)?;
            }
            return Ok(made);
        }
        let toggles = matches!(item.kind, ItemKind::Check | ItemKind::Radio);
        if toggles {
            made.SetIsChecked(item.checked)?;
        }
        // The menu is made anew for every click, so the state is that of the
        // policy, and a click turns it around.
        let checked = match item.kind {
            ItemKind::Check => !item.checked,
            ItemKind::Radio => true,
            _ => false,
        };
        let id = item.id.clone();
        let chosen = move |_, _| {
            com(|core| {
                core.menu_clicked(id.clone(), window, checked);
                Ok(())
            })
        };
        let chosen = CustomItemSelectedEventHandler::create(Box::new(chosen));
        let mut token = 0;
        made.add_CustomItemSelected(&chosen, &raw mut token)?;
        Ok(made)
    }
}
