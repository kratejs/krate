//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod commands_cli;
mod migrate_cli;
mod native_cli;
mod project_cli;
mod terminal;
mod verify;
mod without_node;
