//! Host code of a test: every form a function for the page can have.

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use krate::prelude::*;

use super::model::{Filter, Page, Task};

pub static COUNT: Signal<u32> = Signal::new(1);
pub static TITLES: LazyLock<Signal<Vec<String>>> = LazyLock::new(|| Signal::new(vec!["a".into()]));

static ENDED: AtomicU32 = AtomicU32::new(0);

/// All tasks.
pub async fn list() -> Vec<Task> {
    vec![Task::new(1, "one")]
}

// Not async: it runs on a thread that may block.
pub fn add(title: String, tags: Option<Vec<String>>) -> Result<Task> {
    if title.is_empty() {
        return Err(Error::new("empty", "a task needs a title").with_data(json!({ "field": "title" })));
    }
    COUNT.update(|n| *n += 1);
    let mut task = Task::new(2, &title);
    task.tags = tags.unwrap_or_default();
    Ok(task)
}

pub fn echo(task: Task) -> Task {
    task
}

pub fn find(filter: Filter) -> Page<Task> {
    Page { items: vec![], filter }
}

pub fn delete(id: u64) -> std::result::Result<(), String> {
    Err(format!("no task {id}"))
}

pub fn read() -> std::io::Result<String> {
    std::fs::read_to_string("/no/such/file")
}

pub fn reverse(mut data: Vec<u8>) -> Vec<u8> {
    data.reverse();
    data
}

pub fn later(at: SystemTime, by: u64) -> SystemTime {
    at + Duration::from_millis(by)
}

pub fn sizes() -> BTreeMap<u32, (f64, bool)> {
    BTreeMap::from([(7, (0.5, true))])
}

pub fn window(ctx: Ctx) -> String {
    ctx.window().to_owned()
}

pub async fn crash(ctx: &Ctx) -> u32 {
    let _ = ctx;
    panic!("on purpose")
}

pub fn crash_blocking() -> u32 {
    panic!("on purpose")
}

struct Ends;

impl Drop for Ends {
    fn drop(&mut self) {
        ENDED.fetch_add(1, Ordering::SeqCst);
        COUNT.set(100 + ENDED.load(Ordering::SeqCst));
    }
}

/// Never answers. Its future is dropped when the caller leaves.
pub async fn forever() {
    let _ends = Ends;
    // Tells that it runs.
    COUNT.set(50);
    std::future::pending().await
}

pub fn numbers(to: u32) -> impl Stream<Item = u32> {
    stream(move |out| async move {
        for n in 0..to {
            out.send(n).await;
        }
    })
}

pub async fn endless(_ctx: Ctx) -> Result<impl Stream<Item = Vec<u8>>> {
    let ends = Ends;
    Ok(stream(move |out| async move {
        let _ends = ends;
        loop {
            out.send(vec![1, 2]).await;
        }
    }))
}

pub fn fails() -> impl Stream<Item = Result<u32>> {
    try_stream(|out| async move {
        out.send(1).await;
        Err(Error::new("cut", "in the middle"))
    })
}

pub fn refused() -> Result<impl Stream<Item = u32>> {
    let none: Option<krate::Watch<'static, u32>> = None;
    none.ok_or(Error::new("closed", "nothing to follow"))
}
