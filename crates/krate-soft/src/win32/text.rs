//! How Windows has text drawn, read once, as Chromium reads it: its own
//! contrast and gamma unless the ClearType tuner has stored the user's.
//!
//! Text stays greyscale whatever the ClearType setting says: the webview was
//! seen drawing greyscale next to it. `KRATE_TEXT=lcd=rgb` tries the other.
#![allow(unsafe_code)]

use krate_doc::TextRendering;
use windows::core::PCWSTR;
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, DISPLAY_DEVICEW, DISPLAY_DEVICE_PRIMARY_DEVICE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};

pub(super) fn apply() {
    let mut how = TextRendering::WINDOWS;
    if let Some((gamma, contrast)) = tuned() {
        how.gamma = gamma.clamp(0.0, 3.9);
        how.contrast = contrast.clamp(0.0, 1.0);
    }
    krate_doc::set_system_text_rendering(how);
}

/// The gamma and enhanced contrast of the ClearType tuner. Without its key
/// DirectWrite answers with defaults of its own, which Chromium does not take.
fn tuned() -> Option<(f32, f32)> {
    if !has_tuner_key() {
        return None;
    }
    // SAFETY: a shared factory, and parameters that own themselves.
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let params = factory.CreateRenderingParams().ok()?;
        Some((params.GetGamma(), params.GetEnhancedContrast()))
    }
}

/// Whether the primary display has settings under `Avalon.Graphics`.
fn has_tuner_key() -> bool {
    for n in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure says its size.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), n, &raw mut device, 0) }.as_bool() {
            break;
        }
        if (device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE).0 == 0 {
            continue;
        }
        // `\\.\DISPLAY1` is stored as `DISPLAY1`.
        let name = String::from_utf16_lossy(&device.DeviceName);
        let name = name
            .trim_end_matches('\0')
            .rsplit('\\')
            .next()
            .unwrap_or("");
        let path: Vec<u16> = format!("SOFTWARE\\Microsoft\\Avalon.Graphics\\{name}\0")
            .encode_utf16()
            .collect();
        let mut key = HKEY::default();
        // SAFETY: the path ends in a zero; the key is closed when it opened.
        unsafe {
            let opened = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR::from_raw(path.as_ptr()),
                None,
                KEY_READ,
                &raw mut key,
            )
            .is_ok();
            if opened {
                let _ = RegCloseKey(key);
            }
            return opened;
        }
    }
    false
}
