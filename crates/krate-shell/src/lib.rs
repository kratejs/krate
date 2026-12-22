//! The Krate Native shell: it serves a built app to webviews on a private
//! origin and gives its pages and host code access to the desktop.

pub mod browser;
pub mod child;
mod chrome;
pub mod cli;
pub mod control;
mod delve;
mod devtools;
mod hosts;
mod http1;
mod inject;
pub mod jshost;
mod memory;
mod query;
pub mod registry;
pub mod reports;
pub mod scheme;
pub mod sdk;
mod shell;
pub mod windows;
mod worker_host;

pub use shell::{Backends, Mode, RunOptions, run};
