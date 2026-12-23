//! The native API for host code: the same operations that pages have in
//! `@krate/app/*`. The shell of the app runs them. Host code is the app itself,
//! so it needs no permission for them.
//!
//! The areas here have functions and types. Every other operation of the shell
//! is there by its id, with [`call`] and [`subscribe`]:
//!
//! ```ignore
//! let policy: Value = sdk::call("krate/media.policy", ()).await?;
//! ```

pub mod app;
pub mod badge;
pub mod clipboard;
pub mod db;
pub mod dialog;
pub mod kv;
pub mod login;
pub mod menu;
pub mod notify;
pub mod os;
pub mod power;
pub mod screen;
pub mod shortcut;
pub mod theme;
pub mod tray;
pub mod window;

mod client;

pub use client::{Subscription, call, subscribe};
