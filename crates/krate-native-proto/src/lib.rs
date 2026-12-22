//! What the Krate Native shell and the `krate native` commands agree on: the
//! host call wire format, the app manifest, permissions and the SDK id table.
//!
//! Nothing here opens files, sockets or windows.

pub mod error;
pub mod wire;

pub use error::HostError;
