//! Windows, their views and layouts, and files dropped on them.

use std::collections::HashMap;
use std::sync::Arc;

use krate_native_platform::layout::{Axis, Layout, Placement};
use krate_native_platform::{
    Event, ViewEventKind, ViewOptions, ViewRef, WindowCommand, WindowOptions,
};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::manifest::{ChromeSpec, OverlaySpec, PointSpec};
use krate_native_proto::wire::{Payload, write_string};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::desk::{Desk, platform_error};
use super::{Args, encode, func};
use crate::registry::{Ctx, Registration};
use crate::shell::scoped_path;
use crate::windows::{Claim, ViewInfo};

/// The largest message between views, in bytes of JSON.
const MAX_MESSAGE: usize = 1 << 20;

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Overlay {
    #[default]
    Off,
    Switch(bool),
    With(OverlaySpec),
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct OpenOptions {
    title: String,
    width: i32,
    height: i32,
    path: String,
    fixed: bool,
    frameless: bool,
    always_on_top: bool,
    fullscreen: bool,
    maximized: bool,
    x: i32,
    y: i32,
    has_position: bool,
    prevent_close: bool,
    permissions: Option<Vec<String>>,
    title_bar: String,
    transparent: bool,
    backdrop: String,
    vibrancy: String,
    title_bar_overlay: Option<Overlay>,
    traffic_light_position: Option<PointSpec>,
    tabbing_identifier: String,
    tabbing_mode: String,
}

impl OpenOptions {
    fn chrome(&self) -> HostResult<ChromeSpec> {
        let native = matches!(self.title_bar.as_str(), "" | "native");
        let chrome = ChromeSpec {
            title_bar: if self.frameless && native {
                "none".into()
            } else {
                self.title_bar.clone()
            },
            transparent: self.transparent,
            backdrop: self.backdrop.clone(),
            vibrancy: self.vibrancy.clone(),
            title_bar_overlay: match &self.title_bar_overlay {
                Some(Overlay::Switch(true)) => Some(OverlaySpec::default()),
                Some(Overlay::With(spec)) => Some(spec.clone()),
                _ => None,
            },
            traffic_light_position: self.traffic_light_position.clone(),
            tabbing_identifier: self.tabbing_identifier.clone(),
            tabbing_mode: self.tabbing_mode.clone(),
        };
        chrome
            .validate()
            .map_err(|e| HostError::bad_args(format!("window chrome: {e}")))?;
        Ok(chrome)
    }

    /// What is set right after the window opened.
    fn commands(&self) -> Vec<WindowCommand> {
        let place = WindowCommand::SetPosition(self.x, self.y);
        [
            (self.always_on_top, WindowCommand::SetAlwaysOnTop(true)),
            (self.has_position, place),
            (self.maximized, WindowCommand::Maximize),
            (self.fullscreen, WindowCommand::SetFullscreen(true)),
            (self.prevent_close, WindowCommand::SetPreventClose(true)),
        ]
        .into_iter()
        .filter_map(|(wanted, command)| wanted.then_some(command))
        .collect()
    }
}

async fn open(desk: Arc<Desk>, ctx: Ctx, mut args: Args) -> HostResult<Payload> {
    let o: OpenOptions = args.optional("options")?.unwrap_or_default();
    args.done()?;
    let chrome = o.chrome()?;
    // Dropped on any failure, which gives the id and its scope back.
    let claim = desk.windows.claim_next("w");
    let id = claim.id().clone();
    let mut path = o.path.clone();
    if claim.scope(&ctx.window, o.permissions.as_deref())? {
        path = scoped_path(if path.is_empty() { "/" } else { &path }, &id);
    }
    let size = |n: i32, default: i32| if n > 0 { n } else { default };
    let options = WindowOptions {
        title: o.title.clone(),
        width: size(o.width, 1024),
        height: size(o.height, 768),
        resizable: !o.fixed,
        path,
        chrome,
        ..WindowOptions::default()
    };
    let commands = o.commands();
    desk.on_main(move |desktop| {
        let (window, view) = desktop.open_window(options)?;
        claim.open_window(window, view);
        for command in commands {
            desktop.control(window, command)?;
        }
        Ok(())
    })
    .await?;
    encode(&*id)
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Side {
    #[serde(alias = "")]
    Right,
    Left,
    Top,
    Bottom,
}

/// Where a new view goes, and its id.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Place {
    pub id: String,
    /// The view to split. Empty means the window's first.
    beside: String,
    side: Option<Side>,
    size: f64,
    min_width: i32,
    min_height: i32,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct NewView {
    #[serde(flatten)]
    place: Place,
    path: String,
    permissions: Option<Vec<String>>,
}

impl Place {
    /// The view it shares the space of, and how.
    pub fn find(
        &self,
        desk: &Desk,
        what: &str,
        window: &ViewInfo,
    ) -> HostResult<(ViewRef, Placement)> {
        if !(0.0..1.0).contains(&self.size) {
            return Err(HostError::bad_args(format!(
                "{what}: size {} must be between 0 and 1",
                self.size
            )));
        }
        if self.min_width < 0 || self.min_height < 0 {
            return Err(HostError::bad_args(format!(
                "{what}: minimum sizes cannot be negative"
            )));
        }
        let beside = if self.beside.is_empty() {
            window.view
        } else {
            let view = desk.windows.find(&self.beside);
            let view = view.filter(|v| v.window == window.id).ok_or_else(|| {
                let (view, window) = (&self.beside, &window.id);
                HostError::not_found(format!("no view {view:?} in window {window:?}"))
            })?;
            view.view
        };
        let (axis, before) = match self.side {
            None | Some(Side::Right) => (Axis::Horizontal, false),
            Some(Side::Left) => (Axis::Horizontal, true),
            Some(Side::Bottom) => (Axis::Vertical, false),
            Some(Side::Top) => (Axis::Vertical, true),
        };
        let at = Placement {
            axis,
            before,
            share: self.size,
            min_width: self.min_width,
            min_height: self.min_height,
        };
        Ok((beside, at))
    }
}

/// Claims the id the app chose, or the next one with a prefix.
pub(super) fn own_id(desk: &Desk, what: &str, id: &str, prefix: &str) -> HostResult<Claim> {
    if id.is_empty() {
        return Ok(desk.windows.claim_next(prefix));
    }
    if !valid_view_id(id) {
        return Err(HostError::bad_args(format!(
            "{what}: the id {id:?} must be a letter followed by up to 31 letters, digits, '_' or '-'"
        )));
    }
    desk.windows.claim(id).ok_or_else(|| {
        let why = format!("the id {id:?} is already in use by a window or view");
        HostError::new("already_exists", why)
    })
}

fn valid_view_id(id: &str) -> bool {
    id.len() <= 32
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
}

async fn add_view(desk: Arc<Desk>, ctx: Ctx, mut args: Args) -> HostResult<Payload> {
    let window: String = args.required("window")?;
    let o: NewView = args.optional("options")?.unwrap_or_default();
    args.done()?;
    let window = desk.window(&window)?;
    let (beside, at) = o.place.find(&desk, "addView", &window)?;
    let claim = own_id(&desk, "addView", &o.place.id, "v")?;
    let id = claim.id().clone();
    let mut path = o.path.clone();
    if claim.scope(&ctx.window, o.permissions.as_deref())? {
        path = scoped_path(if path.is_empty() { "/" } else { &path }, &id);
    }
    let options = ViewOptions {
        path,
        beside,
        at,
        remote: None,
    };
    show_view(&desk, claim, window, options).await?;
    encode(&*id)
}

/// Opens a view. The app hears of it, and gets its answer, when the pages
/// beside it have made room.
pub(super) async fn show_view(
    desk: &Arc<Desk>,
    claim: Claim,
    window: ViewInfo,
    options: ViewOptions,
) -> HostResult<()> {
    let told = desk.clone();
    desk.ask(move |desktop, answer| {
        let view = desktop.add_view(window.on, options)?;
        claim.open_view(window.window, window.on, view);
        let path = desktop.view_path(view).unwrap_or_default();
        let settled = Box::new(move |()| {
            told.windows.list(view);
            let kind = ViewEventKind::Added;
            told.event(&Event::View { view, kind, path });
            answer(());
        });
        desktop.when_settled(window.on, settled);
        Ok(())
    })
    .await
}

async fn views(desk: Arc<Desk>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    #[derive(Serialize)]
    struct View {
        id: Arc<str>,
        window: Arc<str>,
        path: String,
        primary: bool,
    }
    let window: String = args.optional("window")?.unwrap_or_default();
    args.done()?;
    let mut list = desk.windows.listed();
    if !window.is_empty() {
        let window = desk.window(&window)?;
        list.retain(|v| v.window == window.id);
    }
    let list = desk
        .on_main(move |desktop| {
            Ok(list
                .into_iter()
                .map(|v| View {
                    path: desktop.view_path(v.view).unwrap_or_default(),
                    id: v.id,
                    window: v.window,
                    primary: v.primary,
                })
                .collect::<Vec<_>>())
        })
        .await?;
    encode(&list)
}

async fn set_layout(desk: Arc<Desk>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    let window: String = args.required("window")?;
    let layout: Layout<String> = args.required("layout")?;
    args.done()?;
    let window = desk.window(&window)?;
    let views = desk.windows.views();
    let views = views.into_iter().filter(|v| v.window == window.id);
    let known: HashMap<String, ViewRef> = views.map(|v| (v.id.to_string(), v.view)).collect();
    let bad = |why: String| HostError::bad_args(format!("setLayout: {why}"));
    // Checked here too, where the views still have the names the page knows.
    let mut names: Vec<String> = known.keys().cloned().collect();
    names.sort_unstable();
    layout.validate(&names).map_err(bad)?;
    let layout: Layout<ViewRef> = layout.map(&mut |id: String| {
        known
            .get(&id)
            .copied()
            .ok_or_else(|| bad(format!("no view {id:?}")))
    })?;
    let (tx, settled) = oneshot::channel();
    let done = desk.app()?.call(move |d| {
        d.set_layout(window.on, layout)?;
        d.when_settled(
            window.on,
            Box::new(move |()| tx.send(()).unwrap_or_default()),
        );
        Ok(())
    });
    match done.await {
        Ok(Ok(())) => {
            // It only fails when the app is quitting.
            let _ = settled.await;
            Ok(Payload::null())
        }
        // What the layout itself has wrong is the caller's.
        Ok(Err(krate_native_platform::Error::Failed(why))) => Err(bad(why)),
        Ok(Err(e)) => Err(platform_error(e)),
        Err(e) => Err(HostError::new("unavailable", e.to_string())),
    }
}

async fn layout(desk: Arc<Desk>, _: Ctx, mut args: Args) -> HostResult<Payload> {
    let window: String = args.required("window")?;
    args.done()?;
    let window = desk.window(&window)?;
    let layout = desk.on_main(move |d| d.layout(window.on)).await?;
    let names = &desk.windows;
    let layout = layout.map(&mut |view: ViewRef| {
        let id = names.id_of(view);
        Ok::<String, HostError>(id.map_or_else(|| view.0.to_string(), |id| id.to_string()))
    })?;
    encode(&layout)
}

/// The script that hands a message to a page. The message goes through
/// `JSON.parse` of a string, so nothing in it can become code.
fn message_script(from: &str, data: &str) -> String {
    let mut detail = String::from("{\"from\":");
    write_string(&mut detail, from);
    detail.push_str(",\"data\":");
    detail.push_str(data);
    detail.push('}');
    let mut quoted = String::new();
    write_string(&mut quoted, &detail);
    format!(
        r#"try{{window.dispatchEvent(new CustomEvent("krate:view-message",{{detail:JSON.parse({quoted})}}))}}catch(e){{}}"#
    )
}

async fn post_message(desk: Arc<Desk>, ctx: Ctx, mut args: Args) -> HostResult<Payload> {
    let view: String = args.required("view")?;
    let data = args.value("data")?;
    args.done()?;
    let data = Payload::from_value(&data).map_err(|e| HostError::bad_args(e.to_string()))?;
    if data.json().len() > MAX_MESSAGE || !data.blobs().is_empty() {
        return Err(HostError::bad_args(format!(
            "postMessage: the message must be JSON data of at most {MAX_MESSAGE} bytes"
        )));
    }
    let view = desk.view(&view)?;
    // The platform vouches for the sender; host code has no name.
    let script = message_script(&ctx.window, data.json());
    desk.on_main(move |d| d.eval(view.view, &script)).await?;
    Ok(Payload::null())
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    macro_rules! on {
        ($id:literal, $f:expr) => {{
            let desk = desk.clone();
            func($id, move |ctx, args| $f(desk.clone(), ctx, args))
        }};
    }
    // A command for one window: its id, then what `read` takes.
    let command = |id: &'static str, read: fn(&mut Args) -> HostResult<WindowCommand>| {
        let desk = desk.clone();
        func(id, move |_, mut args| {
            let desk = desk.clone();
            async move {
                let window: String = args.required("window")?;
                let command = read(&mut args)?;
                args.done()?;
                let window = desk.window(&window)?.on;
                // Only these can bring back a layout that changed meanwhile.
                let shows = matches!(command, WindowCommand::Show | WindowCommand::Focus);
                desk.ask(move |d, answer| {
                    d.control(window, command)?;
                    if shows {
                        d.when_settled(window, answer);
                    } else {
                        answer(());
                    }
                    Ok(())
                })
                .await?;
                Ok(Payload::null())
            }
        })
    };
    use WindowCommand as C;
    let mut out = vec![
        desk.window_events.stream("krate/window.events"),
        desk.view_events.stream("krate/window.viewEvents"),
        desk.drops.stream("krate/window.fileDrops"),
        on!("krate/window.open", open),
        on!("krate/window.addView", add_view),
        on!("krate/window.views", views),
        on!("krate/window.setLayout", set_layout),
        on!("krate/window.layout", layout),
        on!("krate/window.postMessage", post_message),
        on!(
            "krate/window.list",
            async |desk: Arc<Desk>, _, args: Args| {
                args.done()?;
                let views = desk.windows.views();
                let ids: Vec<_> = views.iter().filter(|v| v.primary).map(|v| &*v.id).collect();
                encode(&ids)
            }
        ),
        on!(
            "krate/window.state",
            async |desk: Arc<Desk>, _, mut args: Args| {
                let window: String = args.required("window")?;
                args.done()?;
                let window = desk.window(&window)?.on;
                encode(&desk.on_main(move |d| d.window_state(window)).await?)
            }
        ),
        on!(
            "krate/window.navigate",
            async |desk: Arc<Desk>, _, mut args: Args| {
                let window: String = args.required("window")?;
                let path: String = args.required("path")?;
                args.done()?;
                let view = desk.window(&window)?.view;
                desk.on_main(move |d| d.navigate(view, &path)).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/window.navigateView",
            async |desk: Arc<Desk>, _, mut args: Args| {
                let view: String = args.required("view")?;
                let path: String = args.required("path")?;
                args.done()?;
                let view = desk.view(&view)?.view;
                desk.on_main(move |d| d.navigate(view, &path)).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/window.focusView",
            async |desk: Arc<Desk>, _, mut args: Args| {
                let view: String = args.required("view")?;
                args.done()?;
                let view = desk.view(&view)?.view;
                desk.on_main(move |d| d.focus_view(view)).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/window.removeView",
            async |desk: Arc<Desk>, _, mut args: Args| {
                let id: String = args.required("view")?;
                args.done()?;
                let view = desk.view(&id)?;
                if view.primary {
                    return Err(HostError::bad_args(format!(
                        "view {id:?} is the primary view of its window; close the window instead"
                    )));
                }
                desk.ask(move |d, answer| {
                    d.remove_view(view.view)?;
                    d.when_settled(view.on, answer);
                    Ok(())
                })
                .await?;
                Ok(Payload::null())
            }
        ),
        func("krate/window.thisView", |ctx, args| async move {
            args.done()?;
            encode(&*ctx.window)
        }),
    ];
    out.extend([
        command("krate/window.close", |_| Ok(C::Close)),
        command("krate/window.setTitle", |a| {
            Ok(C::SetTitle(a.required("title")?))
        }),
        command("krate/window.setSize", |a| {
            Ok(C::SetSize(a.required("width")?, a.required("height")?))
        }),
        command("krate/window.setPosition", |a| {
            Ok(C::SetPosition(a.required("x")?, a.required("y")?))
        }),
        command("krate/window.setAlwaysOnTop", |a| {
            Ok(C::SetAlwaysOnTop(a.required("on")?))
        }),
        command("krate/window.setFullscreen", |a| {
            Ok(C::SetFullscreen(a.required("on")?))
        }),
        command("krate/window.setFrameless", |a| {
            Ok(C::SetDecorated(!a.required::<bool>("on")?))
        }),
        command("krate/window.setPreventClose", |a| {
            Ok(C::SetPreventClose(a.required("on")?))
        }),
        command("krate/window.minimize", |_| Ok(C::Minimize)),
        command("krate/window.maximize", |_| Ok(C::Maximize)),
        command("krate/window.restore", |_| Ok(C::Restore)),
        command("krate/window.focus", |_| Ok(C::Focus)),
        command("krate/window.show", |_| Ok(C::Show)),
        command("krate/window.hide", |a| {
            let release = a.optional("release")?.unwrap_or(false);
            Ok(if release { C::Release } else { C::Hide })
        }),
    ]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_cannot_become_code() {
        let js = message_script("w\"1", r#"{"a":"</script>'\"\n\u2028"}"#);
        assert!(
            js.contains(r#"JSON.parse("{\"from\":\"w\\\"1\",\"data\":{\"a\":"#),
            "{js}"
        );
        assert!(!js.contains('\n') && !js.contains('\u{2028}'));
    }

    #[test]
    fn frameless_is_a_title_bar_style() {
        let read = |json: &str| serde_json::from_str::<OpenOptions>(json).expect("options");
        assert_eq!(
            read(r#"{"frameless":true}"#)
                .chrome()
                .expect("valid")
                .title_bar,
            "none"
        );
        let hidden = read(r#"{"frameless":true,"titleBar":"hidden","titleBarOverlay":true}"#)
            .chrome()
            .expect("valid");
        assert_eq!(
            (hidden.title_bar.as_str(), hidden.title_bar_overlay),
            ("hidden", Some(OverlaySpec::default()))
        );
        let overlay = read(r##"{"titleBarOverlay":{"color":"#fff","height":40}}"##)
            .chrome()
            .expect("valid");
        assert_eq!(overlay.title_bar_overlay.map(|o| o.height), Some(40));
        assert_eq!(
            read(r#"{"titleBarOverlay":false}"#)
                .chrome()
                .expect("valid")
                .title_bar_overlay,
            None
        );
        assert_eq!(
            read(r#"{"backdrop":"glass"}"#)
                .chrome()
                .expect_err("unknown")
                .code,
            "bad_args"
        );
    }
}
