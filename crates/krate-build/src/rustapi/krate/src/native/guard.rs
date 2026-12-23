//! A panic of host code is an error of its call, and not the end of the
//! program.

use std::any::Any;
use std::cell::RefCell;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::{Once, OnceLock};
use std::task::{Context, Poll};

use crate::Error;

/// Whether the app is developed. Only then the page is told what a panic said.
fn dev() -> bool {
    static DEV: OnceLock<bool> = OnceLock::new();
    *DEV.get_or_init(|| std::env::var("KRATE_DEV").is_ok_and(|v| v == "1"))
}

thread_local! {
    static PLACE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Keeps the place of a panic. The hook before it still writes to the log.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let place = info.location().map(ToString::to_string);
            // The path as the project has it, without the way from the program.
            let place = place.map(|p| p.rsplit("../").next().unwrap_or(&p).to_owned());
            PLACE.with(|p| *p.borrow_mut() = place.unwrap_or_default());
            before(info);
        }));
    });
}

fn error(payload: &(dyn Any + Send)) -> Error {
    if !dev() {
        return Error::new("panic", "panic in host function");
    }
    let text = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("no message");
    let place = PLACE.with(|p| std::mem::take(&mut *p.borrow_mut()));
    Error::new("panic", format!("panic: {text}\n\nat {place}"))
}

/// Runs code that may panic.
pub(super) fn run<T>(work: impl FnOnce() -> T) -> Result<T, Error> {
    install();
    catch_unwind(AssertUnwindSafe(work)).map_err(|p| error(&*p))
}

/// A future whose panics are errors.
pub(super) struct Guarded<F>(pub Pin<Box<F>>);

impl<T, F: Future<Output = Result<T, Error>>> Future for Guarded<F> {
    type Output = Result<T, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let future = &mut self.0;
        match run(|| future.as_mut().poll(cx)) {
            Ok(polled) => polled,
            Err(e) => Poll::Ready(Err(e)),
        }
    }
}
