//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod client_links;
mod client_state;
mod entries;
mod examples;
mod hydration;
mod icon_sanitizer;
mod icons;
mod images;
mod pipeline;
mod precompress;
mod rust_api;
mod w4a_server;
mod w5c_precompress;
