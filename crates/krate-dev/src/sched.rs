//! Build slots: page builds run on a few dedicated threads (each build's
//! own parallel work runs on the rayon pool and the bundler's threads).
//!
//! A job's priority is read when a slot picks it, so a navigation that
//! asks for a page a prefetch already queued raises it. Low-priority jobs
//! (prefetches, the idle warm-up) use at most one slot at a time, so they
//! never hold up a navigation's build.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub const LOW: u8 = 0;
/// Pages an edit made stale that no tab shows: rebuilt in the background,
/// on every slot but one (a navigation always finds a free slot).
pub const MID: u8 = 1;
pub const HIGH: u8 = 2;

type Run = Box<dyn FnOnce() + Send>;

struct Job {
    priority: Arc<AtomicU8>,
    seq: u64,
    run: Run,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    seq: u64,
    running_low: usize,
    running_mid: usize,
    running: usize,
    slots: usize,
    stop: bool,
}

/// The build slots. Dropping the last handle stops the threads once the
/// builds running finish.
pub struct Scheduler {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Scheduler {
    pub fn new(slots: usize) -> Scheduler {
        let shared: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        shared.0.lock().expect("queue").slots = slots.max(2);
        let threads = (0..slots.max(2))
            .map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("krate-dev-build-{i}"))
                    .spawn(move || worker(&shared))
                    .expect("build thread")
            })
            .collect();
        Scheduler { shared, threads }
    }

    /// Queues a build. `priority` may be raised while it waits.
    pub fn submit(&self, priority: Arc<AtomicU8>, run: impl FnOnce() + Send + 'static) {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().expect("queue");
        q.seq += 1;
        let seq = q.seq;
        q.jobs.push(Job {
            priority,
            seq,
            run: Box::new(run),
        });
        cv.notify_all();
    }

    /// A queued job's priority changed.
    pub fn wake(&self) {
        self.shared.1.notify_all();
    }

    /// Builds queued or running.
    pub fn busy(&self) -> usize {
        let q = self.shared.0.lock().expect("queue");
        q.jobs.len() + q.running
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        {
            let mut q = self.shared.0.lock().expect("queue");
            q.stop = true;
            q.jobs.clear();
        }
        self.shared.1.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn worker(shared: &(Mutex<Queue>, Condvar)) {
    let (lock, cv) = shared;
    let mut q = lock.lock().expect("queue");
    loop {
        if q.stop {
            return;
        }
        let pick = q
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| match j.priority.load(Ordering::Relaxed) {
                LOW => q.running_low == 0,
                MID => q.running_mid + q.running_low < q.slots - 1,
                _ => true,
            })
            .max_by_key(|(_, j)| (j.priority.load(Ordering::Relaxed), std::cmp::Reverse(j.seq)))
            .map(|(i, _)| i);
        let Some(i) = pick else {
            q = cv.wait(q).expect("queue");
            continue;
        };
        let job = q.jobs.swap_remove(i);
        let prio = job.priority.load(Ordering::Relaxed);
        q.running += 1;
        match prio {
            LOW => q.running_low += 1,
            MID => q.running_mid += 1,
            _ => {}
        }
        drop(q);
        // A panicking build fails its page, not the slot.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.run));
        q = lock.lock().expect("queue");
        q.running -= 1;
        match prio {
            LOW => q.running_low -= 1,
            MID => q.running_mid -= 1,
            _ => {}
        }
        cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn high_priority_jobs_go_first_and_low_ones_take_one_slot() {
        let s = Scheduler::new(2);
        let (tx, rx) = mpsc::channel();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        // Two low jobs: only one runs, the other waits even with a free
        // slot.
        for name in ["low1", "low2"] {
            let tx = tx.clone();
            let gate = gate.clone();
            s.submit(Arc::new(AtomicU8::new(LOW)), move || {
                tx.send(name).unwrap();
                let (m, c) = &*gate;
                let mut open = m.lock().unwrap();
                while !*open {
                    open = c.wait(open).unwrap();
                }
            });
        }
        assert_eq!(rx.recv_timeout(Duration::from_secs(120)).unwrap(), "low1");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        // A high job takes the free slot at once.
        let t = tx.clone();
        s.submit(Arc::new(AtomicU8::new(HIGH)), move || {
            t.send("high").unwrap()
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(120)).unwrap(), "high");
        {
            let (m, c) = &*gate;
            *m.lock().unwrap() = true;
            c.notify_all();
        }
        assert_eq!(rx.recv_timeout(Duration::from_secs(120)).unwrap(), "low2");
    }
}
