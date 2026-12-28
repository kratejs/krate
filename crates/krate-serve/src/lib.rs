//! The Krate production server (`krate serve`, `krate start`).
//!
//! A [`site::Site`] says what a URL names: a prerendered file, a
//! request-time page (a shell with holes the JavaScript sidecar renders),
//! an API route. [`site::BuiltSite`] reads a finished build; the dev server
//! provides pages it compiles on demand and reuses the rest: the request
//! pipeline ([`server`]), rendering and ISR ([`render`], [`isr`]), what runs
//! the site's JavaScript (a sidecar process, [`sidecar`], or engines in this
//! one, [`embedded`]) and revalidation ([`revalidate`]).

pub mod actions;
mod apihost;
pub mod auth;
pub mod body;
pub mod compress;
pub mod cors;
pub mod embedded;
pub mod files;
pub mod goapi;
pub mod isr;
pub mod js;
pub mod rediscache;
pub mod render;
pub mod revalidate;
pub mod rules;
pub mod rustapi;
pub mod scriptcapi;
pub mod server;
pub mod shell;
pub mod sidecar;
pub mod site;
pub mod ua;
pub mod url;

pub use server::{ServeHooks, ServeOptions, Server, shutdown_signal};
pub use site::{BoxFuture, BuiltSite, Intercept, Prepare, Site};
