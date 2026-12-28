//! Calls of GIO that answer later, through a callback that is told once.

use super::api;
use super::callback;
use super::ffi::{Ptr, ReadyFn, Str, text};
use crate::Error;

type Done = Box<dyn FnOnce(Ptr, Ptr)>;

unsafe extern "C" fn on_ready(source: Ptr, result: Ptr, done: Ptr) {
    // SAFETY: `ready` made it, and GIO calls this once.
    let done = unsafe { Box::from_raw(done.cast::<Done>()) };
    callback((), |_| done(source, result));
}

/// The callback and its data. `done` gets the source and the result of the
/// call.
pub fn ready(done: impl FnOnce(Ptr, Ptr) + 'static) -> (Option<ReadyFn>, Ptr) {
    let done: Done = Box::new(done);
    (Some(on_ready), Box::into_raw(Box::new(done)).cast())
}

/// Takes an error of GLib.
pub fn failed(what: &str, error: Ptr) -> Error {
    if error.is_null() {
        return Error::failed(what);
    }
    // SAFETY: a GError, whose message follows two numbers; it is ours.
    let why = unsafe {
        let why = text(error.cast::<u8>().add(8).cast::<Str>().read());
        (api().glib.g_error_free)(error);
        why
    };
    Error::failed(format!("{what}: {why}"))
}
