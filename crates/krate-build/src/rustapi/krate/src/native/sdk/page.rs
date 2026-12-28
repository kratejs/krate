//! The page in a view: printing, finding text, zoom and pictures.

use serde::{Deserialize, Serialize};

use super::{Subscription, call, subscribe};
use crate::{Bytes, Result};

/// In inches.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Margins {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pdf {
    pub landscape: bool,
    pub print_background: bool,
    /// Such as `A4` or `Letter`.
    pub page_size: String,
    /// In inches, instead of a name.
    pub page_width: f64,
    pub page_height: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margins: Option<Margins>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Find {
    pub backward: bool,
    pub match_case: bool,
    pub no_wrap: bool,
    /// Goes to the next match of the same text.
    #[serde(rename = "continue")]
    pub go_on: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Found {
    pub view: String,
    pub text: String,
    pub matches: u32,
    /// The number of the match that is shown.
    pub active: u32,
    #[serde(rename = "final")]
    pub last: bool,
}

/// Opens the dialog for printing.
pub async fn print(view: &str) -> Result<()> {
    call("krate/page.print", (view,)).await
}

pub async fn print_to_pdf(view: &str, options: Pdf) -> Result<Bytes> {
    call("krate/page.printToPdf", (view, options)).await
}

/// Finds a text. What was found comes with [`find_events`].
pub async fn find(view: &str, text: &str, options: Find) -> Result<()> {
    call("krate/page.find", (view, text, options)).await
}

pub async fn stop_find(view: &str) -> Result<()> {
    call("krate/page.stopFind", (view,)).await
}

pub fn find_events() -> Subscription<Found> {
    subscribe("krate/page.findEvents", ())
}

pub async fn zoom(view: &str) -> Result<f64> {
    call("krate/page.zoom", (view,)).await
}

pub async fn set_zoom(view: &str, factor: f64) -> Result<()> {
    call("krate/page.setZoom", (view, factor)).await
}

/// A picture of what the view shows, as a PNG.
pub async fn capture(view: &str) -> Result<Bytes> {
    call("krate/page.capture", (view,)).await
}
