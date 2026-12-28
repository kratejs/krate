//! What the shell with the native renderer loads on Linux, which the packages of
//! an app depend on and `krate native doctor` looks for.
//!
//! The list is what `readelf` shows as needed besides the C library, and what
//! the program opens while it runs (X11 through `x11-dl`, `xkbcommon-dl` and
//! fontconfig). What these need themselves comes with their packages.

/// One library, by the name it is loaded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Library {
    pub soname: &'static str,
    /// The package of Debian and Ubuntu that has it.
    pub deb: &'static str,
}

const fn library(soname: &'static str, deb: &'static str) -> Library {
    Library { soname, deb }
}

/// Those it opens while it runs.
pub const RENDERER: [Library; 6] = [
    library("libfontconfig.so.1", "libfontconfig1"),
    library("libX11.so.6", "libx11-6"),
    library("libX11-xcb.so.1", "libx11-xcb1"),
    library("libXcursor.so.1", "libxcursor1"),
    library("libXi.so.6", "libxi6"),
    library("libxkbcommon-x11.so.0", "libxkbcommon-x11-0"),
];

/// The packages of those it is linked with.
pub const RENDERER_LINKED: [&str; 2] = ["libc6", "libgcc-s1"];
