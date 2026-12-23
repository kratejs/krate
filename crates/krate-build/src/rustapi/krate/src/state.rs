use std::any::Any;
use std::future::Future;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::Result;

static STATE: OnceLock<(Box<dyn Any + Send + Sync>, &'static str)> = OnceLock::new();

/// What `init` returned. It is made once, before the first request or call.
/// API routes have it in `src/api/_state.rs`, the host code of an app in
/// `src/_state.rs`.
///
/// # Panics
///
/// When there is no `init`, or it makes another type.
pub fn state<T: Send + Sync + 'static>() -> &'static T {
    let want = std::any::type_name::<T>();
    match STATE.get() {
        Some((s, has)) => s
            .downcast_ref()
            .unwrap_or_else(|| panic!("init in _state.rs makes a {has}, not a {want}")),
        None => panic!(
            "there is no {want}: write `pub async fn init() -> krate::Result<{want}>` in src/api/_state.rs for API routes, or in src/_state.rs for the host code of an app"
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

static RUNNING: AtomicUsize = AtomicUsize::new(0);

struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Waits for the work of [`spawn`], but not longer than this.
pub(crate) async fn finish(limit: Duration) {
    let end = tokio::time::Instant::now() + limit;
    while RUNNING.load(Ordering::SeqCst) > 0 && tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Runs work that nobody waits for, such as sending a mail. A program that
/// ends gives it a moment to finish.
pub fn spawn(work: impl Future<Output = Result<()>> + Send + 'static) {
    RUNNING.fetch_add(1, Ordering::SeqCst);
    let running = Running;
    tokio::spawn(async move {
        let _running = running;
        if let Err(e) = work.await {
            eprintln!("  [krate] background work failed: {e}");
        }
    });
}
