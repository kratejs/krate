//! Title bars, backdrops, tabs, sheets, the taskbar and the dock.

use std::sync::Arc;

use bytes::Bytes;
use krate_native_platform::chrome::{
    ActivationPolicy, ChromeChange, Feature, JumpTask, Overlay, ShareItems, ThumbButton, TitleBar,
};
use krate_native_proto::HostError;
use krate_native_proto::chrome::{BACKDROPS, TABBING_MODES, VIBRANCIES, names, value_of};
use krate_native_proto::error::HostResult;
use krate_native_proto::manifest::{ChromeSpec, OverlaySpec, PointSpec};
use krate_native_proto::wire::{Payload, Value};
use serde::Deserialize;

use super::desk::Desk;
use super::{Args, encode, func};
use crate::registry::Registration;

fn bad(why: impl Into<String>) -> HostError {
    HostError::bad_args(why)
}

/// Checks a value the way the manifest is checked.
fn valid(spec: &ChromeSpec) -> HostResult<()> {
    spec.validate().map_err(bad)
}

fn title_bar(args: &mut Args) -> HostResult<ChromeChange> {
    let name: String = args.required("titleBar")?;
    TitleBar::named(&name)
        .filter(|_| !name.is_empty())
        .map(ChromeChange::TitleBar)
        .ok_or_else(|| {
            bad(format!(
                "titleBar must be native, hidden or none, got {name:?}"
            ))
        })
}

fn backdrop(args: &mut Args) -> HostResult<ChromeChange> {
    let name: String = args.required("backdrop")?;
    if !name.is_empty() && value_of(&BACKDROPS, &name).is_none() {
        let all = names(&BACKDROPS);
        return Err(bad(format!("backdrop must be one of {all}, got {name:?}")));
    }
    Ok(ChromeChange::Backdrop(name))
}

fn vibrancy(args: &mut Args) -> HostResult<ChromeChange> {
    let name: String = args.required("material")?;
    if !name.is_empty() && value_of(&VIBRANCIES, &name).is_none() {
        let all = names(&VIBRANCIES);
        return Err(bad(format!(
            "vibrancy must be one of {all} or empty, got {name:?}"
        )));
    }
    Ok(ChromeChange::Vibrancy(name))
}

fn overlay(args: &mut Args) -> HostResult<ChromeChange> {
    let spec: Option<OverlaySpec> = args.optional("overlay")?;
    if let Some(spec) = &spec {
        spec.validate().map_err(bad)?;
    }
    Ok(ChromeChange::Overlay(spec.as_ref().map(Overlay::from)))
}

fn traffic_lights(args: &mut Args) -> HostResult<ChromeChange> {
    let at = PointSpec {
        x: args.required("x")?,
        y: args.required("y")?,
    };
    valid(&ChromeSpec {
        traffic_light_position: Some(at.clone()),
        ..ChromeSpec::default()
    })?;
    Ok(ChromeChange::TrafficLights(at))
}

fn represented_file(args: &mut Args) -> HostResult<ChromeChange> {
    let path: String = args.required("path")?;
    if !path.is_empty() && !std::path::Path::new(&path).is_absolute() {
        return Err(bad(format!(
            "represented file {path:?} must be an absolute path"
        )));
    }
    Ok(ChromeChange::RepresentedFile(path))
}

fn tabbing(args: &mut Args) -> HostResult<ChromeChange> {
    let id: String = args.required("identifier")?;
    let mode: String = args.required("mode")?;
    if !mode.is_empty() && value_of(&TABBING_MODES, &mode).is_none() {
        return Err(bad(format!(
            "tabbing mode must be auto, preferred or disallowed, got {mode:?}"
        )));
    }
    valid(&ChromeSpec {
        tabbing_identifier: id.clone(),
        ..ChromeSpec::default()
    })?;
    Ok(ChromeChange::Tabbing { id, mode })
}

/// Everything of a button but its icon, which is binary.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct Button {
    id: String,
    tooltip: String,
    disabled: bool,
    hidden: bool,
    dismiss_on_click: bool,
}

fn thumb_buttons(args: &mut Args) -> HostResult<ChromeChange> {
    let Value::Array(list) = args.value("buttons")? else {
        return Err(bad("the thumbnail buttons must be an array"));
    };
    let mut buttons = Vec::with_capacity(list.len());
    for item in list {
        let Value::Object(mut fields) = item else {
            return Err(bad("a thumbnail button must be an object"));
        };
        let mut icon = Bytes::new();
        if let Some(at) = fields.iter().position(|(k, _)| k == "icon") {
            match fields.swap_remove(at).1 {
                Value::Bytes(b) => icon = b,
                Value::Null => {}
                other => {
                    let kind = other.kind();
                    return Err(bad(format!(
                        "the icon of a thumbnail button must be bytes, not {kind}"
                    )));
                }
            }
        }
        let b: Button = krate_native_proto::wire::from_value(Value::Object(fields))
            .map_err(|e| bad(format!("thumbnail button: {e}")))?;
        buttons.push(ThumbButton {
            id: b.id,
            tooltip: b.tooltip,
            icon,
            disabled: b.disabled,
            hidden: b.hidden,
            dismiss_on_click: b.dismiss_on_click,
        });
    }
    ThumbButton::validate(&buttons).map_err(bad)?;
    Ok(ChromeChange::ThumbButtons(buttons))
}

/// Whether `chrome` or `chrome:<feature>` is there.
pub async fn supports(desk: &Desk, capability: &str) -> bool {
    let Some(name) = capability.strip_prefix("chrome:") else {
        return capability == "chrome" && desk.app().is_ok();
    };
    let Ok(main) = desk.window("") else {
        return false;
    };
    let features = desk.on_main(move |d| {
        let mut all = d.chrome(main.on)?.features;
        all.extend(d.app_features());
        Ok(all)
    });
    let features = features.await.unwrap_or_default();
    features
        .iter()
        .any(|f: &Feature| serde_json::to_value(f).is_ok_and(|v| v == name))
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    // A change of one window: its id, then what `read` takes.
    let change = |id: &'static str, read: fn(&mut Args) -> HostResult<ChromeChange>| {
        let desk = desk.clone();
        func(id, move |_, mut args| {
            let desk = desk.clone();
            async move {
                let window: String = args.required("window")?;
                let change = read(&mut args)?;
                args.done()?;
                let window = desk.window(&window)?.on;
                desk.on_main(move |d| d.change_chrome(window, change))
                    .await?;
                Ok(Payload::null())
            }
        })
    };
    macro_rules! on {
        ($id:literal, $f:expr) => {{
            let desk = desk.clone();
            func($id, move |_, args| $f(desk.clone(), args))
        }};
    }
    use ChromeChange as C;
    vec![
        desk.chrome_events.stream("krate/chrome.events"),
        change("krate/chrome.setTitleBar", title_bar),
        change("krate/chrome.setBackdrop", backdrop),
        change("krate/chrome.setVibrancy", vibrancy),
        change("krate/chrome.setTitleBarOverlay", overlay),
        change("krate/chrome.setTrafficLightPosition", traffic_lights),
        change("krate/chrome.startDrag", |_| Ok(C::StartDrag)),
        change("krate/chrome.toggleMaximize", |_| Ok(C::ToggleMaximize)),
        change("krate/chrome.setDocumentEdited", |a| {
            Ok(C::DocumentEdited(a.required("edited")?))
        }),
        change("krate/chrome.setRepresentedFile", represented_file),
        change("krate/chrome.endSheet", |_| Ok(C::EndSheet)),
        change("krate/chrome.setTabbing", tabbing),
        change("krate/chrome.mergeAllWindows", |_| Ok(C::MergeWindows)),
        change("krate/chrome.moveTabToNewWindow", |_| {
            Ok(C::MoveTabToNewWindow)
        }),
        change("krate/chrome.setThumbButtons", thumb_buttons),
        on!(
            "krate/chrome.attachSheet",
            async |desk: Arc<Desk>, mut args: Args| {
                let window: String = args.required("window")?;
                let child: String = args.required("sheet")?;
                args.done()?;
                let (window, child) = (desk.window(&window)?, desk.window(&child)?);
                if window.id == child.id {
                    return Err(bad("a window cannot be a sheet of itself"));
                }
                let change = C::AttachSheet(child.on);
                desk.on_main(move |d| d.change_chrome(window.on, change))
                    .await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/chrome.state",
            async |desk: Arc<Desk>, mut args: Args| {
                let window: String = args.required("window")?;
                args.done()?;
                let window = desk.window(&window)?.on;
                encode(&desk.on_main(move |d| d.chrome(window)).await?)
            }
        ),
        on!(
            "krate/chrome.tabs",
            async |desk: Arc<Desk>, mut args: Args| {
                let window: String = args.required("window")?;
                args.done()?;
                let window = desk.window(&window)?.on;
                let tabs = desk.on_main(move |d| d.tabs(window)).await?;
                let views = desk.windows.views();
                let id = |on| views.iter().find(|v| v.primary && v.on == on);
                let ids: Vec<&str> = tabs.into_iter().filter_map(id).map(|v| &*v.id).collect();
                encode(&ids)
            }
        ),
        on!(
            "krate/chrome.share",
            async |desk: Arc<Desk>, mut args: Args| {
                let window: String = args.required("window")?;
                let items: ShareItems = args.required("items")?;
                args.done()?;
                items.validate().map_err(bad)?;
                let window = desk.window(&window)?.on;
                desk.on_main(move |d| d.share(window, items)).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/chrome.setJumpList",
            async |desk: Arc<Desk>, mut args: Args| {
                let tasks: Vec<JumpTask> = args.optional("tasks")?.unwrap_or_default();
                args.done()?;
                JumpTask::validate(&tasks).map_err(bad)?;
                desk.on_main(move |d| d.set_jump_list(tasks)).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/chrome.clearJumpList",
            async |desk: Arc<Desk>, args: Args| {
                args.done()?;
                desk.on_main(|d| d.set_jump_list(Vec::new())).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/chrome.setActivationPolicy",
            async |desk: Arc<Desk>, mut args: Args| {
                let policy: ActivationPolicy = args.required("policy")?;
                args.done()?;
                desk.on_main(move |d| d.set_activation_policy(policy))
                    .await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/chrome.setDockVisible",
            async |desk: Arc<Desk>, mut args: Args| {
                let on: bool = args.required("visible")?;
                args.done()?;
                let policy = if on {
                    ActivationPolicy::Regular
                } else {
                    ActivationPolicy::Accessory
                };
                desk.on_main(move |d| d.set_activation_policy(policy))
                    .await?;
                Ok(Payload::null())
            }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(
        f: fn(&mut Args) -> HostResult<ChromeChange>,
        args: Vec<Value>,
    ) -> Result<ChromeChange, String> {
        let args = Payload::from_value(&Value::Array(args)).expect("arguments");
        let mut args = Args::new("krate/chrome.test", &args).expect("an array");
        let change = f(&mut args).map_err(|e| {
            assert_eq!(e.code, "bad_args");
            e.message
        })?;
        args.done().map(|()| change).map_err(|e| e.message)
    }

    fn text(s: &str) -> Value {
        Value::String(s.into())
    }

    #[test]
    fn names_are_checked_before_the_platform_sees_them() {
        assert_eq!(
            read(title_bar, vec![text("hidden")]),
            Ok(ChromeChange::TitleBar(TitleBar::Hidden))
        );
        assert!(read(title_bar, vec![text("")]).is_err());
        assert!(read(backdrop, vec![text("glass")]).is_err_and(|e| e.contains("micaAlt")));
        assert!(read(backdrop, vec![text("")]).is_ok());
        assert!(read(vibrancy, vec![text("none")]).is_err());
        assert!(read(tabbing, vec![text(&"x".repeat(129)), text("")]).is_err());
        assert!(read(tabbing, vec![text("x"), text("never")]).is_err());
        assert!(read(traffic_lights, vec![Value::Int(1), Value::Int(1001)]).is_err());
        assert!(read(represented_file, vec![text("a.txt")]).is_err());
        assert_eq!(
            read(overlay, vec![Value::Null]),
            Ok(ChromeChange::Overlay(None))
        );
        let height = |n| Value::Object(vec![("height".into(), Value::Int(n))]);
        assert!(read(overlay, vec![height(201)]).is_err());
        let Ok(ChromeChange::Overlay(Some(o))) = read(overlay, vec![height(0)]) else {
            panic!("an overlay");
        };
        assert_eq!(o.height, 32);
    }

    #[test]
    fn a_button_has_a_binary_icon() {
        let button = |icon| {
            let fields = vec![
                ("id".to_owned(), text("a")),
                ("icon".to_owned(), icon),
                ("dismissOnClick".to_owned(), Value::Bool(true)),
            ];
            vec![Value::Array(vec![Value::Object(fields)])]
        };
        let icon = Bytes::from_static(b"\x89PNG");
        let made = read(thumb_buttons, button(Value::Bytes(icon.clone())));
        let want = ThumbButton {
            id: "a".into(),
            icon,
            dismiss_on_click: true,
            ..ThumbButton::default()
        };
        assert_eq!(made, Ok(ChromeChange::ThumbButtons(vec![want])));
        assert!(read(thumb_buttons, button(text("x"))).is_err());
        assert!(read(thumb_buttons, button(Value::Null)).is_ok());
        assert!(read(thumb_buttons, vec![Value::Int(1)]).is_err());
    }
}
