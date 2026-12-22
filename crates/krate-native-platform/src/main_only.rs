//! Values that belong to the main thread, on their way through other threads.

use std::mem::ManuallyDrop;

use crate::AppHandle;

/// Carries a main-thread value through other threads, back to the main
/// thread. Dropping it elsewhere sends it home first.
pub(crate) struct MainOnly<T: 'static> {
    value: Option<T>,
    handle: AppHandle,
}

// SAFETY: the value is only reached through `take` on the main thread, and
// `Drop` posts it there instead of dropping it in place.
unsafe impl<T> Send for MainOnly<T> {}

/// The value alone, on its way to the main thread's queue. When the loop has
/// ended the queue drops it on whatever thread this is; then it is leaked,
/// because the process is about to end and the value must not be touched.
struct Homebound<T>(ManuallyDrop<T>, AppHandle);
// SAFETY: the value is only touched by `Drop`, on the main thread.
unsafe impl<T> Send for Homebound<T> {}

impl<T> Drop for Homebound<T> {
    fn drop(&mut self) {
        if self.1.is_main_thread() {
            // SAFETY: nothing uses the value afterwards.
            unsafe { ManuallyDrop::drop(&mut self.0) };
        }
    }
}

impl<T> MainOnly<T> {
    pub fn new(value: T, handle: AppHandle) -> Self {
        assert!(handle.is_main_thread());
        Self {
            value: Some(value),
            handle,
        }
    }

    /// The value, on the main thread.
    pub fn take(mut self) -> Option<T> {
        assert!(self.handle.is_main_thread());
        self.value.take()
    }
}

impl<T> Drop for MainOnly<T> {
    fn drop(&mut self) {
        let Some(value) = self.value.take() else {
            return;
        };
        if self.handle.is_main_thread() {
            drop(value);
            return;
        }
        let home = Homebound(ManuallyDrop::new(value), self.handle.clone());
        self.handle.post(move |_| drop(home));
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;

    use super::*;
    use crate::queue::Queue;

    #[test]
    fn a_value_is_dropped_at_home_or_not_at_all() {
        let queue = Arc::new(Queue::new(Box::new(|| ())));
        let handle = AppHandle::new(queue.clone());
        let value = Rc::new(());
        let away = |value: Rc<()>| {
            let only = MainOnly::new(value, handle.clone());
            std::thread::spawn(move || drop(only))
                .join()
                .expect("no panic");
        };
        away(value.clone());
        assert_eq!(Rc::strong_count(&value), 2, "it waits for the main thread");
        // The queue owns the job, so taking it out is what the loop does.
        queue.run(drop);
        assert_eq!(Rc::strong_count(&value), 1);
        queue.stop();
        away(value.clone());
        assert_eq!(Rc::strong_count(&value), 2, "leaked, not dropped elsewhere");
        let back = MainOnly::new(value, handle.clone());
        assert!(back.take().is_some());
    }
}
