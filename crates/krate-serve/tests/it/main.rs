//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod actions;
mod auth;
mod browser;
mod common;
mod deploy;
mod embedded;
mod error_boundary;
mod inline_actions;
mod islands;
mod options;
mod route_params;
mod rust_api;
// The stand-in is a script.
#[cfg(unix)]
mod scriptc;
mod serve;
mod serve_hooks;
mod server_calls;
mod static_routes;
mod status_pages;
mod streaming;
mod ua_documents;
mod url_state;
