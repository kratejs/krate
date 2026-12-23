//! The windows of the app. The first one has the id `main`.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::{Result, Value};

/// A new window.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Open {
    pub title: String,
    /// 0 is the size of the main window in the config.
    pub width: i32,
    pub height: i32,
    /// The page, such as `/settings`.
    pub path: String,
    /// It cannot be resized.
    pub fixed: bool,
    pub frameless: bool,
    pub always_on_top: bool,
    pub fullscreen: bool,
    pub maximized: bool,
    /// What its pages may use. Without a list it is what the app may.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<String>>,
}

/// Opens a window and gives its id.
pub async fn open(options: Open) -> Result<String> {
    call("krate/window.open", (options,)).await
}

/// The ids of the windows.
pub async fn list() -> Result<Vec<String>> {
    call("krate/window.list", ()).await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub minimized: bool,
    pub fullscreen: bool,
    pub always_on_top: bool,
    pub decorated: bool,
    pub visible: bool,
    pub focused: bool,
    pub title: String,
}

pub async fn state(window: &str) -> Result<State> {
    call("krate/window.state", (window,)).await
}

pub async fn close(window: &str) -> Result<()> {
    call("krate/window.close", (window,)).await
}

pub async fn set_title(window: &str, title: &str) -> Result<()> {
    call("krate/window.setTitle", (window, title)).await
}

pub async fn set_size(window: &str, width: i32, height: i32) -> Result<()> {
    call("krate/window.setSize", (window, width, height)).await
}

pub async fn set_position(window: &str, x: i32, y: i32) -> Result<()> {
    call("krate/window.setPosition", (window, x, y)).await
}

pub async fn set_always_on_top(window: &str, on: bool) -> Result<()> {
    call("krate/window.setAlwaysOnTop", (window, on)).await
}

pub async fn set_fullscreen(window: &str, on: bool) -> Result<()> {
    call("krate/window.setFullscreen", (window, on)).await
}

/// Asks with an event instead of closing, so that the app can save first.
pub async fn set_prevent_close(window: &str, on: bool) -> Result<()> {
    call("krate/window.setPreventClose", (window, on)).await
}

pub async fn minimize(window: &str) -> Result<()> {
    call("krate/window.minimize", (window,)).await
}

pub async fn maximize(window: &str) -> Result<()> {
    call("krate/window.maximize", (window,)).await
}

pub async fn restore(window: &str) -> Result<()> {
    call("krate/window.restore", (window,)).await
}

pub async fn focus(window: &str) -> Result<()> {
    call("krate/window.focus", (window,)).await
}

pub async fn show(window: &str) -> Result<()> {
    call("krate/window.show", (window,)).await
}

pub async fn hide(window: &str) -> Result<()> {
    call("krate/window.hide", (window,)).await
}

/// Shows another page.
pub async fn navigate(window: &str, path: &str) -> Result<()> {
    call("krate/window.navigate", (window, path)).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// The user wants to close a window that prevents it.
    CloseRequested,
    Closed,
    Focus,
    Blur,
    Released,
    Restored,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub window: String,
    pub kind: Kind,
}

pub fn events() -> Subscription<Event> {
    subscribe("krate/window.events", ())
}

pub async fn set_frameless(window: &str, on: bool) -> Result<()> {
    call("krate/window.setFrameless", (window, on)).await
}

/// A webview in a window. The first one has the id of the window.
#[derive(Debug, Clone, Deserialize)]
pub struct View {
    pub id: String,
    pub window: String,
    pub path: String,
    pub primary: bool,
}

/// The views of a window, or of all with an empty id.
pub async fn views(window: &str) -> Result<Vec<View>> {
    call("krate/window.views", (window,)).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// A view that is split off from another one.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewView {
    /// Empty has one made.
    pub id: String,
    pub path: String,
    /// The view to split. Empty is the first one.
    pub beside: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    pub size: f64,
    pub min_width: i32,
    pub min_height: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<String>>,
}

/// Adds a view and gives its id.
pub async fn add_view(window: &str, view: NewView) -> Result<String> {
    call("krate/window.addView", (window, view)).await
}

pub async fn remove_view(view: &str) -> Result<()> {
    call("krate/window.removeView", (view,)).await
}

pub async fn focus_view(view: &str) -> Result<()> {
    call("krate/window.focusView", (view,)).await
}

pub async fn navigate_view(view: &str, path: &str) -> Result<()> {
    call("krate/window.navigateView", (view, path)).await
}

/// Sends a message to the page in a view.
pub async fn post_message(view: &str, data: impl Serialize) -> Result<()> {
    call("krate/window.postMessage", (view, data)).await
}

/// How the views of a window share it, as a tree with the keys of `setLayout`
/// in `@krate/app/window`.
pub async fn layout(window: &str) -> Result<Value> {
    call("krate/window.layout", (window,)).await
}

pub async fn set_layout(window: &str, layout: &Value) -> Result<()> {
    call("krate/window.setLayout", (window, layout)).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct ViewEvent {
    pub view: String,
    pub window: String,
    /// Such as `added`, `removed` or `navigated`.
    pub kind: String,
    pub path: String,
}

pub fn view_events() -> Subscription<ViewEvent> {
    subscribe("krate/window.viewEvents", ())
}

/// Files that the user dropped on a view.
#[derive(Debug, Clone, Deserialize)]
pub struct FileDrop {
    pub view: String,
    pub window: String,
    pub paths: Vec<String>,
    pub x: i32,
    pub y: i32,
}

pub fn file_drops() -> Subscription<FileDrop> {
    subscribe("krate/window.fileDrops", ())
}
