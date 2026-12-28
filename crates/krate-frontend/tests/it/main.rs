//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

#[path = "../../../recorded/mod.rs"]
mod recorded;

mod conformance;
mod graph_golden;
mod rename_golden;
mod resolve_golden;
mod resolve_unit;
mod w5c_frontend_perf;
