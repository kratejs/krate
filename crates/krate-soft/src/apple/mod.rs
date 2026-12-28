//! What the windows of macOS decide without asking the system. The tests run
//! everywhere.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

pub mod cursors;
pub mod keys;
pub mod pace;
pub mod places;
pub mod ring;
pub mod scroll;
pub mod typing;
