//! Facts about the machine that need no window.

/// The operating system and architecture have the names Go uses, because the
/// SDK's callers know those.
#[derive(Debug, Clone, Default)]
pub struct SystemInfo {
    /// `linux`, `darwin` or `windows`.
    pub os: &'static str,
    /// `amd64` or `arm64`.
    pub arch: &'static str,
    /// Something like "Debian GNU/Linux 13 (trixie)" or "14.5", if known.
    pub version: String,
    pub hostname: String,
    /// The language the system has set, where it has a setting of its own.
    /// Linux only has environment variables.
    pub locale: Option<String>,
}

pub fn system_info() -> SystemInfo {
    SystemInfo {
        os: match std::env::consts::OS {
            "macos" => "darwin",
            other => other,
        },
        arch: match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        },
        version: version(),
        hostname: hostname(),
        locale: None,
    }
}

#[cfg(target_os = "linux")]
fn version() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    release
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches(['"', '\'']).to_owned())
        .or_else(|| {
            let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
            Some(kernel.trim().to_owned())
        })
        .unwrap_or_default()
}

/// Comes with the window layers of the other systems.
#[cfg(not(target_os = "linux"))]
fn version() -> String {
    String::new()
}

#[cfg(unix)]
fn hostname() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

#[cfg(not(unix))]
fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}
