//! `SMAppService`, which starts a signed bundle at login. macOS 13 or newer.

use std::ffi::c_int;

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_foundation::NSError;

use crate::{Error, Result};

/// `SMAppServiceStatusEnabled`.
const ENABLED: isize = 1;

fn service() -> Option<Retained<AnyObject>> {
    unsafe extern "C" {
        fn dlopen(path: *const std::ffi::c_char, mode: c_int) -> *mut std::ffi::c_void;
    }
    const FRAMEWORK: &std::ffi::CStr =
        c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement";
    const RTLD_LAZY: c_int = 1;
    // SAFETY: a framework of the system, which stays loaded.
    unsafe { dlopen(FRAMEWORK.as_ptr(), RTLD_LAZY) };
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: the class method takes nothing and returns an object.
    unsafe { msg_send![class, mainAppService] }
}

pub fn enabled() -> bool {
    autoreleasepool(|_| {
        service().is_some_and(|s| {
            // SAFETY: the property is an NSInteger.
            let status: isize = unsafe { msg_send![&*s, status] };
            status == ENABLED
        })
    })
}

/// Fails for a program that is not in a signed bundle.
pub fn register(on: bool) -> Result<()> {
    autoreleasepool(|_| {
        let missing = || Error::Unsupported("a login item before macOS 13".into());
        let service = service().ok_or_else(missing)?;
        let mut error: *mut NSError = std::ptr::null_mut();
        // SAFETY: both take the place for an error, which is autoreleased.
        let (done, error) = unsafe {
            let done: Bool = if on {
                msg_send![&*service, registerAndReturnError: &raw mut error]
            } else {
                msg_send![&*service, unregisterAndReturnError: &raw mut error]
            };
            (done.as_bool(), error.as_ref())
        };
        if done {
            return Ok(());
        }
        let why = error.map(|e| e.localizedDescription().to_string());
        Err(Error::failed(format!(
            "the login item: {}",
            why.unwrap_or_default()
        )))
    })
}
