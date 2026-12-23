use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use futures_core::Stream;

/// A value that pages follow. A public `static` of this type is a signal of
/// the page, which reads it with `COUNT()`.
///
/// ```ignore
/// pub static COUNT: Signal<u32> = Signal::new(0);
/// ```
///
/// A value that cannot be made at compile time goes into a `LazyLock`.
pub struct Signal<T> {
    inner: Mutex<Inner<T>>,
}

struct Inner<T> {
    value: T,
    /// Counts the changes.
    version: u64,
    next: u64,
    waiting: Vec<(u64, Waker)>,
}

impl<T> Signal<T> {
    pub const fn new(value: T) -> Self {
        Self {
            inner: Mutex::new(Inner {
                value,
                version: 0,
                next: 0,
                waiting: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current value.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.lock().value.clone()
    }

    /// Reads the current value in place.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.lock().value)
    }

    pub fn set(&self, value: T) {
        // The old value is dropped after the lock is gone.
        let _old = self.change(|v| std::mem::replace(v, value));
    }

    /// Changes the value in place. Everybody who follows it gets the new one.
    ///
    /// The signal is locked meanwhile: do not use the same one inside.
    pub fn update<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        self.change(change)
    }

    fn change<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let mut inner = self.lock();
        let out = change(&mut inner.value);
        inner.version += 1;
        let waiting = std::mem::take(&mut inner.waiting);
        drop(inner);
        for (_, w) in waiting {
            w.wake();
        }
        out
    }

    /// The current value and then every change. A slow reader gets the newest
    /// value, not each of them.
    pub fn watch(&self) -> Watch<'_, T> {
        let mut inner = self.lock();
        inner.next += 1;
        Watch {
            signal: self,
            id: inner.next,
            seen: None,
        }
    }
}

impl<T: Default> Default for Signal<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// The values of a [`Signal`], from [`Signal::watch`].
pub struct Watch<'s, T> {
    signal: &'s Signal<T>,
    id: u64,
    seen: Option<u64>,
}

impl<T> Watch<'_, T> {
    /// Reads the value once it is another one than the last time.
    pub(super) fn poll_with<R>(
        &mut self,
        cx: &mut Context<'_>,
        read: impl FnOnce(&T) -> R,
    ) -> Poll<R> {
        let mut inner = self.signal.lock();
        if self.seen != Some(inner.version) {
            self.seen = Some(inner.version);
            return Poll::Ready(read(&inner.value));
        }
        match inner.waiting.iter_mut().find(|(id, _)| *id == self.id) {
            Some((_, w)) => w.clone_from(cx.waker()),
            None => inner.waiting.push((self.id, cx.waker().clone())),
        }
        Poll::Pending
    }
}

impl<T: Clone> Watch<'_, T> {
    /// The next value: the current one at first, then each time it changes.
    pub async fn next(&mut self) -> T {
        std::future::poll_fn(|cx| self.poll_with(cx, T::clone)).await
    }
}

impl<T: Clone> Stream for Watch<'_, T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.poll_with(cx, T::clone).map(Some)
    }
}

impl<T> Drop for Watch<'_, T> {
    fn drop(&mut self) {
        self.signal.lock().waiting.retain(|(id, _)| *id != self.id);
    }
}
