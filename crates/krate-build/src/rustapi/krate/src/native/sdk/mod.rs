//! The native API for host code: the same operations that pages have in
//! `@krate/app/*`. The shell of the app runs them. Host code is the app itself,
//! so it needs no permission for them.
//!
//! Each area is a module with functions and types. [`call`] and [`subscribe`] take
//! an operation by its id.

pub mod app;
pub mod automation;
pub mod badge;
pub mod chrome;
pub mod clipboard;
pub mod cookies;
pub mod crash;
pub mod db;
pub mod dialog;
pub mod downloads;
pub mod extension;
pub mod fs;
pub mod kv;
pub mod login;
pub mod media;
pub mod menu;
pub mod notify;
pub mod offscreen;
pub mod os;
pub mod page;
pub mod port;
pub mod power;
pub mod remote;
pub mod screen;
pub mod shortcut;
pub mod theme;
pub mod tray;
pub mod updater;
pub mod window;
pub mod worker;

mod client;

pub use client::{Subscription, call, subscribe};
