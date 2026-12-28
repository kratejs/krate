//! The renderer without a display: windows that are only numbers and pictures,
//! which shows that [`krate_native_renderer::window`] is all it needs of one.

mod access;
mod beside;
mod compose;
mod input;
mod logic;
mod menus;
mod pages;
mod paper;
// Compares with the script engine.
#[cfg(feature = "script")]
mod surface;
mod system;
mod taskbar;
mod web;
