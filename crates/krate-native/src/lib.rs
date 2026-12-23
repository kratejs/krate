//! The `krate native` commands: from the source of a project to a desktop app.
//!
//! The design is in DESIGN.md. This crate knows nothing of windows: what it
//! makes is a directory that the shell of `krate-shell` runs.

pub mod app;
pub mod capability;
mod code;
pub mod dev;
pub mod doctor;
pub mod features;
pub mod go;
pub mod host;
pub mod lean;
pub mod logic;
pub mod memory;
pub mod package;
pub mod placement;
pub mod project;
pub mod release;
mod runtime;
pub mod rusthost;
pub mod scaffold;
mod sites;
mod step;
pub mod target;
pub mod testing;
pub mod webless;

pub use code::{Before, Code};
pub use placement::{HostFunc, HostModule, Placement, Source};
pub use project::Project;
