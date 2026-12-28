use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
use webview2_com::take_pwstr;
use windows::core::{PCWSTR, PWSTR};

use crate::probe::{Display, Info, Webview, info};
use crate::wv2::DOWNLOAD_PAGE;

/// The version of the installed WebView2 runtime.
pub fn runtime_version() -> Option<String> {
    let mut version = PWSTR::null();
    // SAFETY: the version is a new string, which take_pwstr frees.
    let version = unsafe {
        GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &raw mut version).ok()?;
        take_pwstr(version)
    };
    (!version.is_empty()).then_some(version)
}

pub fn probe() -> Info {
    let version = runtime_version();
    let mut webview = Webview {
        name: "WebView2".into(),
        present: version.is_some(),
        ok: version.is_some(),
        ..Webview::default()
    };
    match version {
        Some(version) => webview.version = version,
        None => {
            webview.error = "the WebView2 Runtime is not installed".into();
            webview.hint = format!(
                "install the Evergreen runtime from {DOWNLOAD_PAGE} (it ships with Windows 11 and current Microsoft Edge)"
            );
        }
    }
    Info {
        webview,
        display: Display {
            available: true,
            detail: "desktop session (not probed)".into(),
        },
        ..info()
    }
}
