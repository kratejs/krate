use std::any::Any;
use std::backtrace::Backtrace;
use std::cell::RefCell;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::sync::Once;
use std::task::Poll;

use krate_native_proto::HostError;

/// A host function that panicked.
#[derive(Debug)]
pub struct Panicked {
    message: String,
    stack: String,
}

impl Panicked {
    /// The error the caller sees. Only a dev build shows what happened.
    pub fn into_error(self, dev: bool) -> HostError {
        let message = if dev {
            format!("panic: {}\n\n{}", self.message, self.stack)
        } else {
            "panic in host function".into()
        };
        HostError::new("panic", message)
    }
}

thread_local! {
    static GUARDED: RefCell<bool> = const { RefCell::new(false) };
    static STACK: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Whether the current thread is inside [`guard`]. A crash handler leaves
/// such panics alone, because the caller gets them as errors.
pub fn is_guarded() -> bool {
    GUARDED.with(|g| *g.borrow())
}

fn install_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if is_guarded() {
                let at = info.location().map(ToString::to_string).unwrap_or_default();
                let trace = Backtrace::force_capture();
                STACK.with(|s| *s.borrow_mut() = format!("at {at}\nstack backtrace:\n{trace}"));
            } else {
                previous(info);
            }
        }));
    });
}

pub fn describe(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "unknown panic".into())
}

/// Runs host code so that a panic in it becomes a value.
pub async fn guard<F: Future>(future: F) -> Result<F::Output, Panicked> {
    install_hook();
    let mut future = pin!(future);
    std::future::poll_fn(move |cx| {
        let outer = GUARDED.with(|g| g.replace(true));
        let polled = catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx)));
        GUARDED.with(|g| *g.borrow_mut() = outer);
        match polled {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Err(payload) => Poll::Ready(Err(Panicked {
                message: describe(payload.as_ref()),
                stack: STACK.with(|s| std::mem::take(&mut *s.borrow_mut())),
            })),
        }
    })
    .await
}
