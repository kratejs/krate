//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod api;
mod jsx_creation;
mod modules;
mod node_differential;
mod number_format;
