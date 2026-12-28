//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

#[path = "../../../krate-ir/tests/it/common/mod.rs"]
mod common;
mod browser_differential;
mod client_snapshots;
mod determinism;
mod features;
mod live_values;
mod nojs;
mod trimmed_runtime;
mod w4b_spread_el;
