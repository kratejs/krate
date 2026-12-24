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
        locale: locale(),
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

#[cfg(windows)]
fn version() -> String {
    let mut v = windows::Win32::System::SystemInformation::OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<windows::Win32::System::SystemInformation::OSVERSIONINFOW>()
            as u32,
        ..Default::default()
    };
    // The documented call answers with the version a program was made for.
    // SAFETY: the structure has the size it says.
    let _ = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&raw mut v) };
    format!(
        "{}.{}.{}",
        v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
    )
}

#[cfg(target_os = "macos")]
fn version() -> String {
    let v = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    let mut out = format!("{}.{}", v.majorVersion, v.minorVersion);
    if v.patchVersion != 0 {
        out.push_str(&format!(".{}", v.patchVersion));
    }
    out
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn version() -> String {
    String::new()
}

/// The language the user interface is in, as browsers choose it.
pub fn ui_locale() -> Option<String> {
    if cfg!(any(target_os = "macos", windows)) {
        return locale();
    }
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
}

#[cfg(windows)]
fn locale() -> Option<String> {
    let mut name = [0u16; windows::Win32::System::SystemServices::LOCALE_NAME_MAX_LENGTH as usize];
    // SAFETY: the buffer has the length the call takes.
    let n = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut name) };
    let n = usize::try_from(n).ok()?.checked_sub(1)?;
    Some(String::from_utf16_lossy(&name[..n]))
}

/// The region the user chose, such as `en_US` or `en_US@rg=gbzzzz`.
#[cfg(target_os = "macos")]
fn locale() -> Option<String> {
    let id = objc2_foundation::NSLocale::currentLocale()
        .localeIdentifier()
        .to_string();
    let name = id.split(['@', '.']).next()?.replace('_', "-");
    (!name.is_empty()).then_some(name)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn locale() -> Option<String> {
    None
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
