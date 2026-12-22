//! Work for the main thread.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::desktop::{Job, Post};

/// Makes the event loop call [`Queue::run`] soon. Called on any thread.
pub(crate) type Wake = Box<dyn Fn() + Send + Sync>;

/// A queue that one wake-up empties.
///
/// A job may open a dialog or a menu, which runs an event loop of its own.
/// The jobs behind it must not wait until the user is done, so every job is
/// taken alone, and the loop is woken again while more are waiting.
pub(crate) struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    scheduled: AtomicBool,
    stopped: AtomicBool,
    wake: Wake,
}

impl Queue {
    pub fn new(wake: Wake) -> Self {
        Self {
            jobs: Mutex::default(),
            scheduled: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            wake,
        }
    }

    fn jobs(&self) -> MutexGuard<'_, VecDeque<Job>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn schedule(&self) {
        if !self.scheduled.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    /// Hands every job that waits to `each`, on the main thread.
    pub fn run(&self, mut each: impl FnMut(Job)) {
        // Cleared first, so that work posted from now on wakes the loop.
        self.scheduled.store(false, Ordering::Release);
        loop {
            let mut jobs = self.jobs();
            let Some(job) = jobs.pop_front() else { return };
            let more = !jobs.is_empty();
            drop(jobs);
            if more {
                self.schedule();
            }
            each(job);
        }
    }

    /// Drops what waits, which answers everybody who waits for it, and takes
    /// no more.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        let left = std::mem::take(&mut *self.jobs());
        drop(left);
    }
}

impl Post for Queue {
    fn post(&self, job: Job) {
        {
            // Under the lock, so that a job cannot slip in behind `stop`.
            let mut jobs = self.jobs();
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            jobs.push_back(job);
        }
        self.schedule();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn a_job_that_runs_a_loop_does_not_hold_the_others_up() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        let queue = Queue::new(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        for _ in 0..3 {
            queue.post(Box::new(|_| ()));
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake-up for all");
        let mut depth = 0;
        let mut order = Vec::new();
        queue.run(|_| {
            depth += 1;
            order.push(depth);
            if depth == 1 {
                assert_eq!(wakes.load(Ordering::SeqCst), 2, "a nested loop is woken");
                queue.run(|_| order.push(20));
            }
        });
        assert_eq!(order, [1, 20, 20]);
    }

    #[test]
    fn a_stopped_queue_drops_its_jobs() {
        let queue = Queue::new(Box::new(|| ()));
        let held = Arc::new(());
        for _ in 0..2 {
            let held = held.clone();
            queue.post(Box::new(move |_| drop(held)));
            queue.stop();
        }
        assert_eq!(Arc::strong_count(&held), 1);
        queue.run(|_| panic!("nothing is left"));
    }
}
