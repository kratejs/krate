//! What only some engines have: tools of developers that attach from outside,
//! and extensions of the browser.

use std::path::Path;

use serde::Serialize;

use crate::dialog::Answer;
use crate::{Result, ViewRef};

/// The port of the remote tools, unless the app names one.
pub const DEFAULT_PORT: u16 = 9222;

/// Where remote tools can attach.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Endpoint {
    /// `cdp` for the protocol of Chrome, which test drivers speak;
    /// `webkit-inspector` for a page with the inspector; `safari` for its
    /// Develop menu, which has no address.
    pub kind: &'static str,
    pub url: String,
    pub port: u16,
}

/// The Chrome DevTools Protocol, inside this process.
pub trait DevTools {
    /// Calls a method. Parameters and result are JSON objects.
    fn call(
        &self,
        view: ViewRef,
        method: &str,
        params: &str,
        answer: Answer<Result<String>>,
    ) -> Result<()>;
    /// Hands the parameters of each such event to `tell`, until
    /// [`Self::unwatch`] is called with the number.
    fn watch(&self, view: ViewRef, event: &str, tell: Box<dyn Fn(String)>) -> Result<u64>;
    fn unwatch(&self, watch: u64);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// Extensions of the browser, for the pages of the app.
pub trait Extensions {
    /// Loads one from the directory of its `manifest.json`.
    fn load(&self, dir: &Path, answer: Answer<Result<Extension>>) -> Result<()>;
    fn list(&self, answer: Answer<Result<Vec<Extension>>>) -> Result<()>;
    /// Whether there was one with this id.
    fn remove(&self, id: &str, answer: Answer<Result<bool>>) -> Result<()>;
}
