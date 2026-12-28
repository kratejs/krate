use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use futures_core::Stream;

use crate::Result;

/// One value on its way from the code to the reader.
struct Slot<T> {
    value: Option<T>,
    reader: Option<Waker>,
    senders: Vec<Waker>,
}

/// Gives values to the reader of a [`stream`].
pub struct Sender<T>(Arc<Mutex<Slot<T>>>);

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

fn lock<T>(slot: &Mutex<Slot<T>>) -> MutexGuard<'_, Slot<T>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T> Sender<T> {
    /// Hands over a value, and returns once the reader wants the next one.
    pub async fn send(&self, value: T) {
        let mut value = Some(value);
        std::future::poll_fn(|cx| {
            let mut slot = lock(&self.0);
            if slot.value.is_none() {
                let Some(v) = value.take() else {
                    return Poll::Ready(());
                };
                slot.value = Some(v);
                if let Some(reader) = slot.reader.take() {
                    reader.wake();
                }
            }
            if !slot.senders.iter().any(|w| w.will_wake(cx.waker())) {
                slot.senders.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await;
    }
}

struct Made<T, F: Future> {
    code: Option<Pin<Box<F>>>,
    /// What the code returned.
    done: Option<F::Output>,
    slot: Arc<Mutex<Slot<T>>>,
}

// Nothing in it is pinned but the code, which has a box of its own.
impl<T, F: Future> Unpin for Made<T, F> {}

impl<T, F: Future> Made<T, F> {
    fn new(code: impl FnOnce(Sender<T>) -> F) -> Self {
        let slot = Arc::new(Mutex::new(Slot {
            value: None,
            reader: None,
            senders: Vec::new(),
        }));
        Self {
            code: Some(Box::pin(code(Sender(slot.clone())))),
            done: None,
            slot,
        }
    }

    fn take(&self, cx: &mut Context<'_>) -> Option<T> {
        let mut slot = lock(&self.slot);
        let value = slot.value.take();
        if value.is_some() {
            slot.senders.drain(..).for_each(Waker::wake);
        } else {
            slot.reader = Some(cx.waker().clone());
        }
        value
    }

    /// The next value, or at the end what the code returned, once.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<T, Option<F::Output>>> {
        if let Some(code) = &mut self.code
            && let Poll::Ready(done) = code.as_mut().poll(cx)
        {
            (self.code, self.done) = (None, Some(done));
        }
        match self.take(cx) {
            Some(v) => Poll::Ready(Ok(v)),
            None if self.code.is_none() => Poll::Ready(Err(self.done.take())),
            None => Poll::Pending,
        }
    }
}

struct Plain<T, F: Future>(Made<T, F>);

impl<T, F: Future<Output = ()>> Stream for Plain<T, F> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.0.poll(cx).map(std::result::Result::ok)
    }
}

struct Fallible<T, F: Future>(Made<T, F>);

impl<T, F: Future<Output = Result<()>>> Stream for Fallible<T, F> {
    type Item = Result<T>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<T>>> {
        self.0.poll(cx).map(|next| match next {
            Ok(v) => Some(Ok(v)),
            Err(Some(Err(e))) => Some(Err(e)),
            Err(_) => None,
        })
    }
}

/// Makes a stream of code that sends its values.
///
/// ```ignore
/// pub fn ticks() -> impl Stream<Item = u32> {
///     stream(|to| async move {
///         for n in 0.. {
///             to.send(n).await;
///             tokio::time::sleep(Duration::from_secs(1)).await;
///         }
///     })
/// }
/// ```
///
/// The code runs only while somebody reads. It is dropped, where it waits, when
/// the reader leaves.
pub fn stream<T, F, Fut>(code: F) -> impl Stream<Item = T> + use<T, F, Fut>
where
    F: FnOnce(Sender<T>) -> Fut,
    Fut: Future<Output = ()>,
{
    Plain(Made::new(code))
}

/// [`stream`] with code that may fail: `?` ends the stream with the error.
pub fn try_stream<T, F, Fut>(code: F) -> impl Stream<Item = Result<T>> + use<T, F, Fut>
where
    F: FnOnce(Sender<T>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    Fallible(Made::new(code))
}
