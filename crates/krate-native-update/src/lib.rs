//! Updates of installed apps, for the shell that runs them and the tools that
//! publish them.
//!
//! **Feed.** The address of the feed holds `{target}` (such as `linux-amd64`),
//! `{version}` and `{channel}`. The answer names the newest version, where its
//! file is and its signature. No content and "not found" mean that there is no
//! update, and so does a version that is not newer than the running one.
//!
//! **Signature.** Ed25519 over a text that binds the file to the app, the
//! target and the version:
//!
//! ```text
//! krate-update-v1\n<app id>\n<target>\n<version>\n<sha512 of the file, hex>\n<size>
//! ```
//!
//! What it is compared with comes from the app and the feed, so a file that was
//! signed for another app, another system or an older version is refused.
//!
//! **Files.** An update is a `.tar.gz` or `.zip` with the entries of the
//! install directory (Linux, Windows) or an `.app` bundle (macOS), or a single
//! AppImage. A feed may also have patches from older versions, see [`patch`].
//!
//! **First start.** The replaced files are kept until the new version has shown
//! that it starts. [`boot::boot`] runs first in every start and brings them back
//! when it did not.
//!
//! The formats are those of `packages/native/updater`: apps and feeds of both
//! implementations work together.

pub mod archive;
pub mod boot;
mod diff;
mod download;
mod feed;
pub mod install;
pub mod patch;
mod rollout;
mod sign;
mod state;
mod version;

use std::fmt;

pub use download::{Config, Update, check};
pub use feed::{Feed, FeedPatch, expand_url};
pub use rollout::{DEFAULT_CHANNEL, Rollout, bucket, is_channel};
pub use sign::{Artifact, Key, PatchOf, PublicKey, Signed, digest};
pub use state::{Phase, RollbackEvent, State, StateDir};
pub use version::Version;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The app names no feed or no key.
    NotConfigured,
    /// The file is not the one that was signed.
    BadSignature,
    /// There is nothing to install yet.
    NotDownloaded,
    Canceled,
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn failed(why: impl fmt::Display) -> Self {
        Self::Failed(why.to_string())
    }

    pub(crate) fn at(what: impl fmt::Display) -> impl FnOnce(std::io::Error) -> Self {
        move |e| Self::Failed(format!("{what}: {e}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotConfigured => {
                "updates are not configured (set native.updater.url and native.updater.publicKey)"
            }
            Self::BadSignature => "the signature does not match the downloaded file",
            Self::NotDownloaded => "the update has not been downloaded",
            Self::Canceled => "the download was canceled",
            Self::Failed(why) => why,
        })
    }
}

impl std::error::Error for Error {}

/// The system and processor of this program, as feeds call them.
pub fn this_target() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        arch => arch,
    };
    format!("{os}-{arch}")
}

/// A part of a file name that comes from a feed.
pub(crate) fn safe_name(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || "._-".contains(c) {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out
}
