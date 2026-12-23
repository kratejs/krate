//! Host code that runs in processes of its own: the Go and Rust hosts, and
//! TypeScript host code on Node, Bun or Deno.
//!
//! A child gets an address to listen on, prints `ready` when it does, and
//! exits when its stdin ends. The shell calls it over HTTP ([`Remote`]), and
//! serves the SDK to it on a second private address ([`sdk_socket`]).

mod process;
mod remote;
mod socket;

pub use process::{Child, Death, Exit, Options, Start};
pub use remote::Remote;
pub use socket::{RunDir, SdkSocket, sdk_socket};
