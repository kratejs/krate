//! Tells a sampling profiler that was preloaded into the process (see
//! `krate-native-shell/tools/bench`) which script context runs, so that it can
//! name the functions of scripts. It does nothing without `KRATE_SAMPLES`.

use std::ffi::c_void;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn tell(context: *mut c_void) {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
    }
    if std::env::var_os("KRATE_SAMPLES").is_none() {
        return;
    }
    // SAFETY: a null handle looks in every loaded library, and the only
    // library with this name is the profiler, whose function takes a pointer.
    unsafe {
        let found = dlsym(std::ptr::null_mut(), c"krate_sampler_context".as_ptr());
        if !found.is_null() {
            let tell: extern "C" fn(*mut c_void) = std::mem::transmute(found);
            tell(context);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn tell(_: *mut c_void) {}
