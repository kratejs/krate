//! Direct OS desktop runtime (macOS AppKit/WebKit via objc2, Linux GTK4/WebKit6,
//! Windows Win32/WebView2 via windows + webview2-com), custom URI scheme,
//! signal burst flushing, multi-view layout, and updater.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Darwin,
    Linux,
    Windows,
    Other,
}

pub fn current_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::Darwin
    } else if cfg!(target_os = "linux") {
        Platform::Linux
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Other
    }
}
