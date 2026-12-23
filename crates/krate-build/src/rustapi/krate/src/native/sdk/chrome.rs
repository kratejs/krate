//! The frame of windows: title bars, backdrops, sheets, tabs, and what docks and
//! taskbars show. Most of it is there on some systems only: [`state`] has the
//! features of a window, and the others fail with the code `unsupported`.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::Result;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleBar {
    #[default]
    Native,
    /// The page is below the buttons of the system.
    Hidden,
    None,
}

/// The buttons of the system over the page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Overlay {
    /// Such as `#202020`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub symbol_color: String,
    /// 0 is the usual one.
    pub height: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub title_bar: TitleBar,
    pub transparent: bool,
    pub backdrop: String,
    pub vibrancy: String,
    pub overlay: Option<Overlay>,
    pub traffic_light: Option<Point>,
    pub document_edited: bool,
    pub represented_file: String,
    pub tabbing_id: String,
    pub tabbing_mode: String,
    pub tabs: usize,
    pub sheet: bool,
    pub thumb_buttons: usize,
    /// What the window can do here, such as `backdrop` or `jumpList`.
    pub features: Vec<String>,
}

/// A button below the picture of a window in the taskbar of Windows.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbButton {
    pub id: String,
    /// A PNG.
    pub icon: crate::Bytes,
    pub tooltip: String,
    pub disabled: bool,
    pub hidden: bool,
    pub dismiss_on_click: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Share {
    pub text: String,
    pub urls: Vec<String>,
    pub files: Vec<std::path::PathBuf>,
}

/// An entry of the menu that the taskbar of Windows has for the app.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpTask {
    pub title: String,
    /// What the app is started with.
    pub args: Vec<String>,
    pub description: String,
    pub icon_path: String,
    pub icon_index: i32,
}

/// Whether macOS shows the app in the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Activation {
    Regular,
    Accessory,
    Prohibited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    NewTab,
    TabsChanged,
    ThumbClick,
    SheetEnded,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    pub window: String,
    pub kind: Kind,
    /// The button of a click.
    pub id: String,
}

pub async fn state(window: &str) -> Result<State> {
    call("krate/chrome.state", (window,)).await
}

pub async fn set_title_bar(window: &str, title_bar: TitleBar) -> Result<()> {
    call("krate/chrome.setTitleBar", (window, title_bar)).await
}

/// Sets a backdrop of Windows: `mica`, `micaAlt`, `acrylic` or `none`.
pub async fn set_backdrop(window: &str, backdrop: &str) -> Result<()> {
    call("krate/chrome.setBackdrop", (window, backdrop)).await
}

/// Sets a material of macOS, such as `sidebar`.
pub async fn set_vibrancy(window: &str, material: &str) -> Result<()> {
    call("krate/chrome.setVibrancy", (window, material)).await
}

/// Shows the buttons of the system over the page, or takes them away.
pub async fn set_title_bar_overlay(window: &str, overlay: Option<Overlay>) -> Result<()> {
    call("krate/chrome.setTitleBarOverlay", (window, overlay)).await
}

pub async fn set_traffic_light_position(window: &str, x: i32, y: i32) -> Result<()> {
    call("krate/chrome.setTrafficLightPosition", (window, x, y)).await
}

/// Moves the window with the pointer, which has to be pressed.
pub async fn start_drag(window: &str) -> Result<()> {
    call("krate/chrome.startDrag", (window,)).await
}

pub async fn toggle_maximize(window: &str) -> Result<()> {
    call("krate/chrome.toggleMaximize", (window,)).await
}

/// Marks the document of the window as not saved.
pub async fn set_document_edited(window: &str, on: bool) -> Result<()> {
    call("krate/chrome.setDocumentEdited", (window, on)).await
}

pub async fn set_represented_file(window: &str, path: &str) -> Result<()> {
    call("krate/chrome.setRepresentedFile", (window, path)).await
}

/// Shows another window as a sheet of this one.
pub async fn attach_sheet(window: &str, sheet: &str) -> Result<()> {
    call("krate/chrome.attachSheet", (window, sheet)).await
}

pub async fn end_sheet(window: &str) -> Result<()> {
    call("krate/chrome.endSheet", (window,)).await
}

/// Windows with the same identifier can be tabs of each other. The mode is
/// `auto`, `preferred` or `disallowed`.
pub async fn set_tabbing(window: &str, identifier: &str, mode: &str) -> Result<()> {
    call("krate/chrome.setTabbing", (window, identifier, mode)).await
}

pub async fn merge_all_windows(window: &str) -> Result<()> {
    call("krate/chrome.mergeAllWindows", (window,)).await
}

pub async fn move_tab_to_new_window(window: &str) -> Result<()> {
    call("krate/chrome.moveTabToNewWindow", (window,)).await
}

/// The windows that are tabs with this one.
pub async fn tabs(window: &str) -> Result<Vec<String>> {
    call("krate/chrome.tabs", (window,)).await
}

pub async fn set_thumb_buttons(window: &str, buttons: &[ThumbButton]) -> Result<()> {
    call("krate/chrome.setThumbButtons", (window, buttons)).await
}

/// Shows the sheet of the system for sharing.
pub async fn share(window: &str, items: Share) -> Result<()> {
    call("krate/chrome.share", (window, items)).await
}

pub async fn set_jump_list(tasks: &[JumpTask]) -> Result<()> {
    call("krate/chrome.setJumpList", (tasks,)).await
}

pub async fn clear_jump_list() -> Result<()> {
    call("krate/chrome.clearJumpList", ()).await
}

pub async fn set_activation_policy(policy: Activation) -> Result<()> {
    call("krate/chrome.setActivationPolicy", (policy,)).await
}

pub async fn set_dock_visible(visible: bool) -> Result<()> {
    call("krate/chrome.setDockVisible", (visible,)).await
}

pub fn events() -> Subscription<Event> {
    subscribe("krate/chrome.events", ())
}
