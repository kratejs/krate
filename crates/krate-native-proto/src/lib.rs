//! What the Krate Native shell and the `krate native` commands agree on: the
//! host call wire format, the app manifest, permissions and the SDK id table.
//!
//! Nothing here opens files, sockets or windows.

pub mod chrome;
pub mod error;
pub mod ids;
pub mod libraries;
pub mod manifest;
pub mod permission;
pub mod route;
pub mod scripts;
pub mod toast;
pub mod transport;
pub mod wire;
pub mod worker;

pub use error::HostError;
