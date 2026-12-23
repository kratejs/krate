//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod char_boundaries;
#[path = "../../../recorded/mod.rs"]
mod recorded;

mod core_golden;
mod core_unit;
mod signals_golden;
mod signals_unit;
mod tailwind_go_tests;
mod tailwind_golden;
mod tailwind_project;
