//! The app menu, menus that pop up and the context menu of webviews.

use std::sync::Arc;

use krate_native_platform::clipboard::{Entry, TEXT};
use krate_native_platform::menu::{
    ContextClick, ContextMode, ContextOf, ContextPolicy, MenuItem, PageCommand,
};
use krate_native_platform::{Error, ViewRef, WindowRef};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::{Deserialize, Serialize};

use super::desk::Desk;
use super::{Args, func};
use crate::registry::Registration;
use crate::shell::log;

const MAX_DEPTH: usize = 16;
/// Items with such an id do something in the page instead of being reported.
const BUILT_IN: &str = "krate:";

/// A click on an item.
#[derive(Serialize)]
pub struct Clicked<'a> {
    pub id: &'a str,
    pub window: &'a str,
    pub checked: bool,
}

#[derive(Serialize)]
struct ContextEvent<'a> {
    window: &'a str,
    view: &'a str,
    #[serde(flatten)]
    click: &'a ContextClick,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ContextOptions {
    #[serde(deserialize_with = "mode")]
    mode: ContextMode,
    items: Vec<MenuItem>,
}

/// The empty string is the default mode.
fn mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ContextMode, D::Error> {
    use serde::de::{Error, IntoDeserializer};
    let name = String::deserialize(d)?;
    if name.is_empty() {
        return Ok(ContextMode::Default);
    }
    ContextMode::deserialize(name.as_str().into_deserializer())
        .map_err(|e: serde::de::value::Error| D::Error::custom(e))
}

fn items(args: &mut Args) -> HostResult<Vec<MenuItem>> {
    let items: Vec<MenuItem> = args.optional("items")?.unwrap_or_default();
    check(&items)?;
    Ok(items)
}

/// Refuses a menu that never ends.
pub fn check(items: &[MenuItem]) -> HostResult<()> {
    if items.iter().any(|i| i.depth() > MAX_DEPTH) {
        return Err(HostError::bad_args(format!(
            "the menu is nested deeper than {MAX_DEPTH} levels"
        )));
    }
    Ok(())
}

enum BuiltIn {
    Page(PageCommand),
    /// Puts the text on the clipboard.
    CopyText(String),
}

fn built_in(id: &str) -> Option<BuiltIn> {
    use PageCommand as P;
    let (name, arg) = id.split_once(':').unwrap_or((id, ""));
    Some(BuiltIn::Page(match name {
        "undo" => P::Undo,
        "redo" => P::Redo,
        "cut" => P::Cut,
        "copy" => P::Copy,
        "paste" => P::Paste,
        "selectAll" => P::SelectAll,
        "delete" => P::Delete,
        "inspectElement" => P::Inspect,
        "addToDictionary" => P::Learn,
        "replaceMisspelling" => P::Replace(arg.into()),
        "copyLink" | "copyImageUrl" => return Some(BuiltIn::CopyText(arg.into())),
        _ => return None,
    }))
}

impl Desk {
    /// A menu item was clicked. Called on the main thread.
    pub fn menu_clicked(&self, id: &str, window: Option<WindowRef>, checked: bool) {
        let Some(command) = id.strip_prefix(BUILT_IN) else {
            let views = self.windows.views();
            let name = views.iter().find(|v| Some(v.on) == window && v.primary);
            self.menu_events.publish(&Clicked {
                id,
                window: name.map_or("", |v| &v.id),
                checked,
            });
            return;
        };
        let id = id.to_owned();
        let command = built_in(command);
        let Ok(app) = self.app() else { return };
        // Not from inside the menu that is just closing.
        app.post(move |desktop| {
            let done = match command {
                Some(BuiltIn::Page(command)) => window
                    .ok_or(Error::Closed)
                    .and_then(|w| desktop.page_command(w, command)),
                Some(BuiltIn::CopyText(text)) => {
                    desktop.write_clipboard(vec![Entry::new(TEXT, text)])
                }
                None => Err(Error::Failed("unknown command".into())),
            };
            if let Err(e) = done {
                log(format_args!("menu item {id:?}: {e}"));
            }
        });
    }

    pub fn context_clicked(&self, view: ViewRef, click: &ContextClick) {
        if let Some(v) = self.windows.views().iter().find(|v| v.view == view) {
            self.context_events.publish(&ContextEvent {
                window: &v.window,
                view: &v.id,
                click,
            });
        }
    }

    /// Publishes a click that a test makes up.
    pub fn inject_menu(&self, json: &str) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Given {
            #[serde(default, alias = "ID")]
            id: String,
            #[serde(default, alias = "Window")]
            window: String,
            #[serde(default, alias = "Checked")]
            checked: bool,
        }
        let g: Given = serde_json::from_str(json).map_err(|e| format!("menu event: {e}"))?;
        if g.id.is_empty() {
            return Err("menu event: id is required".into());
        }
        self.menu_events.publish(&Clicked {
            id: &g.id,
            window: &g.window,
            checked: g.checked,
        });
        Ok(())
    }
}

async fn set_context(desk: Arc<Desk>, mut args: Args) -> HostResult<Payload> {
    let window: String = args.required("window")?;
    let view: String = args.required("view")?;
    let o: ContextOptions = args.optional("options")?.unwrap_or_default();
    args.done()?;
    let of = if !view.is_empty() {
        ContextOf::View(desk.view(&view)?.view)
    } else if window == "*" {
        ContextOf::App
    } else {
        ContextOf::Window(desk.window(&window)?.on)
    };
    if o.mode != ContextMode::Extend && !o.items.is_empty() {
        return Err(HostError::bad_args(
            "items are only used in \"extend\" mode",
        ));
    }
    let policy = ContextPolicy {
        mode: o.mode,
        items: o.items,
    };
    desk.on_main(move |d| d.set_context_menu(of, policy))
        .await?;
    Ok(Payload::null())
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    let (app, popup, context) = (desk.clone(), desk.clone(), desk.clone());
    vec![
        desk.menu_events.stream("krate/menu.events"),
        desk.context_events.stream("krate/menu.contextEvents"),
        func("krate/menu.setApp", move |_, mut args| {
            let desk = app.clone();
            async move {
                let items = items(&mut args)?;
                args.done()?;
                desk.on_main(move |d| d.set_app_menu(items)).await?;
                Ok(Payload::null())
            }
        }),
        func("krate/menu.popup", move |_, mut args| {
            let desk = popup.clone();
            async move {
                let window: String = args.required("window")?;
                let (x, y): (i32, i32) = (args.required("x")?, args.required("y")?);
                let items = items(&mut args)?;
                args.done()?;
                let window = desk.window(&window)?.on;
                // Negative coordinates mean the pointer.
                let at = (x >= 0 && y >= 0).then_some((x, y));
                desk.on_main(move |d| d.popup_menu(window, items, at))
                    .await?;
                Ok(Payload::null())
            }
        }),
        func("krate/menu.setContextMenu", move |_, args| {
            set_context(context.clone(), args)
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_items_take_an_argument() {
        assert!(matches!(
            built_in("copy"),
            Some(BuiltIn::Page(PageCommand::Copy))
        ));
        let replace = built_in("replaceMisspelling:a:b");
        assert!(matches!(replace, Some(BuiltIn::Page(PageCommand::Replace(w))) if w == "a:b"));
        let link = built_in("copyLink:https://example.com/");
        assert!(matches!(link, Some(BuiltIn::CopyText(t)) if t == "https://example.com/"));
        assert!(built_in("format-disk").is_none());
    }

    #[test]
    fn context_modes() {
        let read = |json: &str| serde_json::from_str::<ContextOptions>(json);
        assert_eq!(read("{}").expect("default").mode, ContextMode::Default);
        assert_eq!(
            read(r#"{"mode":""}"#).expect("default").mode,
            ContextMode::Default
        );
        assert_eq!(
            read(r#"{"mode":"none"}"#).expect("none").mode,
            ContextMode::None
        );
        assert!(read(r#"{"mode":"sometimes"}"#).is_err());
    }
}
