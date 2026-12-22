use std::any::Any;
use std::future::Future;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::Result;

static STATE: OnceLock<(Box<dyn Any + Send + Sync>, &'static str)> = OnceLock::new();

/// What `init` in `src/api/_state.rs` returned. It is made once, before the
/// first request.
///
/// # Panics
///
/// When the project has no `src/api/_state.rs`, or it makes another type.
pub fn state<T: Send + Sync + 'static>() -> &'static T {
    let want = std::any::type_name::<T>();
    match STATE.get() {
        Some((s, has)) => s
            .downcast_ref()
            .unwrap_or_else(|| panic!("src/api/_state.rs makes a {has}, not a {want}")),
        None => panic!(
            "there is no {want}: write src/api/_state.rs with `pub async fn init() -> krate::Result<{want}>`"
        ),
    }
}

#[doc(hidden)]
pub async fn init<T, Fut>(make: impl FnOnce() -> Fut) -> Result<()>
where
    T: Send + Sync + 'static,
    Fut: Future<Output = Result<T>>,
{
    let made = make().await?;
    let _ = STATE.set((Box::new(made), std::any::type_name::<T>()));
    Ok(())
}

pub(crate) static RUNNING: AtomicUsize = AtomicUsize::new(0);

struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs work after the response, such as sending a mail. A server that
/// shuts down gives it a few seconds to finish.
pub fn spawn(work: impl Future<Output = Result<()>> + Send + 'static) {
    RUNNING.fetch_add(1, Ordering::SeqCst);
    let running = Running;
    tokio::spawn(async move {
        let _running = running;
        if let Err(e) = work.await {
            eprintln!("  [krate] background work of an API route failed: {e}");
        }
    });
}
