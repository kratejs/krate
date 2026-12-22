use std::path::{Path, PathBuf};

use super::MIN_WEBKIT;
use super::ffi::{Api, Missing};
use crate::probe::{Display, Info, Webview, info};

/// Says what to do about a missing library.
pub fn explain(m: &Missing) -> String {
    if m.symbols.is_empty() {
        return format!(
            "cannot load {} ({}); on Debian and Ubuntu install the {} package",
            m.library, m.reason, m.package
        );
    }
    format!(
        "{} is too old or incomplete (missing {}); WebKitGTK {}.{} or newer is required (package {})",
        m.library,
        m.symbols.join(", "),
        MIN_WEBKIT.0,
        MIN_WEBKIT.1,
        m.package
    )
}

pub fn probe() -> Info {
    let mut webview = Webview {
        name: "WebKitGTK 4.1".into(),
        min_version: format!("{}.{}", MIN_WEBKIT.0, MIN_WEBKIT.1),
        ..Webview::default()
    };
    match Api::load() {
        Ok(api) => {
            let (major, minor, micro) = api.webkit_version();
            webview.present = true;
            webview.version = format!("{major}.{minor}.{micro}");
            webview.ok = (major, minor) >= MIN_WEBKIT;
            if !webview.ok {
                webview.error = format!(
                    "WebKitGTK {} is too old; {} or newer is required",
                    webview.version, webview.min_version
                );
                webview.hint = "upgrade libwebkit2gtk-4.1-0".into();
            }
        }
        Err(m) => {
            webview.present = !m.symbols.is_empty();
            webview.error = explain(&m);
            webview.hint = format!(
                "install {} (Debian and Ubuntu: apt install libwebkit2gtk-4.1-0)",
                m.package
            );
        }
    }
    webview.libraries = loaded_libraries(&["libwebkit2gtk-4.1", "libgtk-3", "libsoup-3.0"]);
    Info {
        os_version: os_version(),
        webview,
        display: display(),
        ..info()
    }
}

/// Looks at the session as GTK would.
fn display() -> Display {
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let found = |detail| Display {
        available: true,
        detail,
    };
    let none = |detail| Display {
        available: false,
        detail,
    };
    if let Some(name) = var("WAYLAND_DISPLAY") {
        let runtime = PathBuf::from(var("XDG_RUNTIME_DIR").unwrap_or_default());
        if runtime.join(&name).exists() {
            return found(format!("wayland ({name})"));
        }
    }
    let Some(name) = var("DISPLAY") else {
        return none("neither WAYLAND_DISPLAY nor DISPLAY is set".into());
    };
    if let Some(local) = name.strip_prefix(':') {
        let number = local.split('.').next().unwrap_or_default();
        if !Path::new("/tmp/.X11-unix")
            .join(format!("X{number}"))
            .exists()
        {
            return none(format!(
                "DISPLAY={name} is set but its X socket does not exist"
            ));
        }
    }
    found(format!("x11 ({name})"))
}

fn loaded_libraries(names: &[&str]) -> Vec<String> {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let mut out: Vec<String> = maps
        .lines()
        .filter_map(|l| l.find('/').map(|i| &l[i..]))
        .filter(|p| {
            let file = p.rsplit('/').next().unwrap_or_default();
            names.iter().any(|n| file.contains(n))
        })
        .map(str::to_owned)
        .collect();
    out.sort();
    out.dedup();
    out
}

fn os_version() -> String {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_owned())
        .unwrap_or_default()
}
