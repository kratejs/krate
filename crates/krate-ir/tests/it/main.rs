//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod class_helpers;
mod common;
mod cross_module;
mod determinism;
mod markup_errors;
mod portal;
mod react_differential;
mod runtime_apis;
mod smoke;
mod snapshots;
mod stage4_regressions;
mod w4c_static_lowering;
