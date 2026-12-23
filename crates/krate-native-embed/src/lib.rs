//! One file for each target: the files of an app travel as a zip archive at the
//! end of a copy of the shell.
//!
//! The shell has a place in its data, the [`slot`], where a build writes where
//! the archive is, so that a start reads 32 bytes and no file headers. The
//! archive is data after the image for ELF and PE, which a signature of
//! `signtool` covers. For Mach-O, where `codesign` refuses data after the image,
//! it becomes a part of the string table.
//!
//! [`archive`] reads, [`exe`] writes. Only the reading half is in a shell.

pub mod archive;
mod bytes;
pub mod exe;
mod macho;
mod pe;
pub mod resources;
#[doc(hidden)]
pub mod samples;
pub mod slot;

pub use archive::{Archive, Packer};

/// The SHA-256 of data, in hexadecimal digits.
pub fn sha256(data: &[u8]) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, data);
    let digits = hash.as_ref().iter().map(|b| format!("{b:02x}"));
    digits.collect()
}
