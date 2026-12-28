//! The Krate Native shell: it serves a built app to webviews on a private
//! origin and gives its pages and host code access to the desktop.

pub mod browser;
pub mod child;
mod chrome;
pub mod cli;
pub mod control;
mod delve;
mod devtools;
mod files;
mod hosts;
mod http1;
mod inject;
#[cfg(feature = "typescript")]
pub mod jshost;
#[cfg(not(feature = "typescript"))]
#[path = "jshost/none.rs"]
pub mod jshost;
mod memory;
mod net;
mod query;
pub mod registry;
pub mod reports;
pub mod scheme;
pub mod sdk;
mod shell;
pub mod windows;
mod worker_host;

pub use files::AppFiles;
pub use shell::{Backends, Mode, RunOptions, run};
