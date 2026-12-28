//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod browser;
mod common;
mod dev;
mod proxy;
mod reuse;
mod source_locations;
mod static_get;
