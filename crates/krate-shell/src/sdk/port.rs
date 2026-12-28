//! Channels between windows, views, workers and host code.
//!
//! A channel has two ends. Each belongs to one owner, who may hand it to
//! another: a window or view by its id, a worker as `worker:<id>`, and host
//! code as the empty name. Host code is trusted with every end.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Payload, Value};
use tokio::sync::Notify;

use super::{encode, func};
use crate::registry::{Emitter, Registration};
use crate::windows::Windows;

/// What an end keeps while nobody listens to it.
const MAX_QUEUED: usize = 1024;
const MAX_QUEUED_BYTES: usize = 16 << 20;
const MAX_MESSAGE: usize = 8 << 20;
/// Starts the owner name of a worker.
pub const WORKER: &str = "worker:";
const RECEIVE: &str = "port:receive";

struct End {
    peer: String,
    owner: Arc<str>,
    /// The events for a listener.
    queue: VecDeque<Payload>,
    bytes: usize,
    closed: bool,
    /// Whoever listens now. Another listener or owner brings its own.
    listener: Option<Arc<Notify>>,
}

impl End {
    fn new(peer: &str, owner: &Arc<str>) -> Self {
        Self {
            peer: peer.to_owned(),
            owner: owner.clone(),
            queue: VecDeque::new(),
            bytes: 0,
            closed: false,
            listener: None,
        }
    }

    fn wake(&self) {
        if let Some(listener) = &self.listener {
            listener.notify_one();
        }
    }

    /// The one who listens finds that it is replaced.
    fn replace_listener(&mut self, by: Option<Arc<Notify>>) {
        self.wake();
        self.listener = by;
    }
}

fn size(message: &Payload) -> usize {
    message.json().len() + message.blobs().iter().map(|b| b.len()).sum::<usize>()
}

#[derive(Default)]
struct Table {
    last: u64,
    ends: HashMap<String, End>,
    /// The workers that run.
    workers: HashSet<Arc<str>>,
}

impl Table {
    fn end(&mut self, caller: &str, id: &str) -> HostResult<&mut End> {
        let end = self.ends.get_mut(id).ok_or_else(|| {
            HostError::not_found(format!("no port {id:?} (it was closed or never existed)"))
        })?;
        if !caller.is_empty() && *end.owner != *caller {
            return Err(HostError::new(
                "permission_denied",
                format!("port {id:?} is not held by this window"),
            ));
        }
        Ok(end)
    }

    fn open_end(&mut self, caller: &str, id: &str) -> HostResult<&mut End> {
        let end = self.end(caller, id)?;
        if end.closed {
            return Err(HostError::new("closed", format!("port {id:?} is closed")));
        }
        Ok(end)
    }

    /// Closes both ends. What is queued can still be read.
    fn close(&mut self, id: &str) {
        let peer = self.ends.get(id).map(|e| e.peer.clone());
        for id in [Some(id.to_owned()), peer].into_iter().flatten() {
            let Some(end) = self.ends.get_mut(&id) else {
                continue;
            };
            end.closed = true;
            end.wake();
            if end.listener.is_none() && end.queue.is_empty() {
                self.ends.remove(&id);
            }
        }
    }
}

pub struct Ports {
    windows: Arc<Windows>,
    table: Mutex<Table>,
}

/// Forgets a listener that stops, unless there is another one already.
struct Listening<'a> {
    ports: &'a Ports,
    id: &'a str,
    own: Arc<Notify>,
}

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        if let Some(end) = self.ports.table().ends.get_mut(self.id)
            && self.is_current(end)
        {
            end.listener = None;
        }
    }
}

impl Listening<'_> {
    fn is_current(&self, end: &End) -> bool {
        end.listener
            .as_ref()
            .is_some_and(|l| Arc::ptr_eq(l, &self.own))
    }
}

enum Next {
    Event(Payload),
    Wait,
    Closed,
    /// Somebody else has the end or listens to it.
    Replaced,
}

impl Ports {
    pub fn new(windows: Arc<Windows>) -> Arc<Self> {
        Arc::new(Self {
            windows,
            table: Mutex::default(),
        })
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets a worker have ports, as far as its permissions go.
    pub fn admit_worker(&self, owner: &str) {
        self.table().workers.insert(owner.into());
    }

    /// Closes the channels of an owner that is gone.
    pub fn drop_owner(&self, owner: &str) {
        let mut table = self.table();
        table.workers.remove(owner);
        let held = table.ends.iter().filter(|(_, e)| *e.owner == *owner);
        let held: Vec<String> = held.map(|(id, _)| id.clone()).collect();
        for id in held {
            table.close(&id);
            if let Some(end) = table.ends.remove(&id) {
                end.wake();
            }
        }
    }

    fn channel(&self, owner: &Arc<str>) -> [String; 2] {
        let mut table = self.table();
        table.last += 1;
        let ends = ["a", "b"].map(|side| format!("ch{}{side}", table.last));
        let [a, b] = &ends;
        table.ends.insert(a.clone(), End::new(b, owner));
        table.ends.insert(b.clone(), End::new(a, owner));
        ends
    }

    /// Hands an end over, with the messages that wait for it.
    fn transfer(&self, caller: &str, id: &str, to: &str) -> HostResult<()> {
        let mut table = self.table();
        table.open_end(caller, id)?;
        if !to.is_empty() {
            let (there, what) = if to.starts_with(WORKER) {
                (table.workers.contains(to), "worker")
            } else {
                (self.windows.find(to).is_some(), "window, view or worker")
            };
            if !there {
                return Err(HostError::not_found(format!("no {what} {to:?}")));
            }
            if !self.windows.permissions().allows_for(to, RECEIVE) {
                return Err(HostError::new(
                    "permission_denied",
                    format!("{to:?} has no {RECEIVE:?} permission, so it cannot be handed a port"),
                ));
            }
        }
        let end = table.open_end(caller, id)?;
        end.owner = to.into();
        end.replace_listener(None);
        Ok(())
    }

    fn post(&self, caller: &str, id: &str, message: Value) -> HostResult<()> {
        let event = Value::Object(vec![("data".into(), message)]);
        let event = Payload::from_value(&event)
            .map_err(|e| HostError::bad_args(format!("krate/port.post: {e}")))?;
        let bytes = size(&event);
        if bytes > MAX_MESSAGE {
            return Err(HostError::new(
                "too_large",
                format!("a port message is limited to {MAX_MESSAGE} bytes (got {bytes})"),
            ));
        }
        let mut table = self.table();
        let peer = table.open_end(caller, id)?.peer.clone();
        let Some(peer) = table.ends.get_mut(&peer) else {
            return Err(HostError::new("closed", format!("port {id:?} is closed")));
        };
        if peer.queue.len() >= MAX_QUEUED || peer.bytes + bytes > MAX_QUEUED_BYTES {
            return Err(HostError::new(
                "port_full",
                format!(
                    "the other end of {id:?} is not reading: {} messages queued",
                    peer.queue.len()
                ),
            ));
        }
        peer.queue.push_back(event);
        peer.bytes += bytes;
        peer.wake();
        Ok(())
    }

    fn close(&self, caller: &str, id: &str) -> HostResult<()> {
        let mut table = self.table();
        table.end(caller, id)?;
        table.close(id);
        Ok(())
    }

    fn next(&self, listening: &Listening<'_>) -> Next {
        let mut table = self.table();
        let Some(end) = table.ends.get_mut(listening.id) else {
            return Next::Replaced;
        };
        if !listening.is_current(end) {
            return Next::Replaced;
        }
        if let Some(event) = end.queue.pop_front() {
            end.bytes -= size(&event);
            return Next::Event(event);
        }
        if end.closed {
            table.ends.remove(listening.id);
            return Next::Closed;
        }
        Next::Wait
    }

    /// Sends the messages of an end, and at last that the channel is closed.
    /// Ends without that when another one listens or holds the end.
    async fn listen(&self, caller: &str, id: &str, out: &Emitter) -> HostResult<()> {
        let own = Arc::new(Notify::new());
        self.table()
            .end(caller, id)?
            .replace_listener(Some(own.clone()));
        let listening = Listening {
            ports: self,
            id,
            own,
        };
        loop {
            match self.next(&listening) {
                Next::Event(event) => out.send(event).await?,
                Next::Wait => listening.own.notified().await,
                Next::Closed => {
                    let closed = Value::Object(vec![("closed".into(), Value::Bool(true))]);
                    return out.send(encode_value(&closed)?).await;
                }
                Next::Replaced => return Ok(()),
            }
        }
    }
}

fn encode_value(v: &Value) -> HostResult<Payload> {
    Payload::from_value(v).map_err(|e| HostError::internal(e.to_string()))
}

pub fn area(ports: &Arc<Ports>) -> Vec<Registration> {
    let [channel, transfer, post, close, listen] = [(); 5].map(|()| ports.clone());
    vec![
        func("krate/port.channel", move |ctx, args| {
            let ports = channel.clone();
            async move {
                args.done()?;
                let [a, b] = ports.channel(&ctx.window);
                encode(&HashMap::from([("a", a), ("b", b)]))
            }
        }),
        func("krate/port.transfer", move |ctx, mut args| {
            let ports = transfer.clone();
            async move {
                let (end, to): (String, String) = (args.required("port")?, args.required("to")?);
                args.done()?;
                ports.transfer(&ctx.window, &end, &to)?;
                Ok(Payload::null())
            }
        }),
        func("krate/port.post", move |ctx, mut args| {
            let ports = post.clone();
            async move {
                let end: String = args.required("port")?;
                let message = args.value("data")?;
                args.done()?;
                ports.post(&ctx.window, &end, message)?;
                Ok(Payload::null())
            }
        }),
        func("krate/port.close", move |ctx, mut args| {
            let ports = close.clone();
            async move {
                let end: String = args.required("port")?;
                args.done()?;
                ports.close(&ctx.window, &end)?;
                Ok(Payload::null())
            }
        }),
        super::stream("krate/port.listen", move |ctx, mut args, out| {
            let ports = listen.clone();
            async move {
                let end: String = args.required("port")?;
                args.done()?;
                ports.listen(&ctx.window, &end, &out).await
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_native_proto::permission::PermissionTable;
    use tokio::sync::mpsc;

    fn ports() -> Arc<Ports> {
        let table: Arc<PermissionTable> = Arc::default();
        let set = table.parse(&["port", RECEIVE]).expect("permissions");
        let none: [&str; 0] = [];
        set.scope("worker:w2", &none).expect("a scope");
        let ports = Ports::new(Windows::new(set));
        ports.admit_worker("worker:w1");
        ports.admit_worker("worker:w2");
        ports
    }

    fn text(s: &str) -> Value {
        Value::String(s.into())
    }

    fn listen(ports: &Arc<Ports>, caller: &str, id: &str) -> mpsc::Receiver<Payload> {
        let (out, values) = Emitter::channel();
        let (ports, caller, id) = (ports.clone(), caller.to_owned(), id.to_owned());
        tokio::spawn(async move { ports.listen(&caller, &id, &out).await });
        values
    }

    async fn next(values: &mut mpsc::Receiver<Payload>) -> Option<String> {
        let next = tokio::time::timeout(std::time::Duration::from_secs(120), values.recv());
        Some(next.await.expect("in time")?.json().to_owned())
    }

    fn code<T>(r: HostResult<T>) -> String {
        r.err().map_or_else(String::new, |e| e.code.to_string())
    }

    #[tokio::test]
    async fn messages_reach_the_other_end_in_order() {
        let ports = ports();
        let [a, b] = ports.channel(&"v1".into());
        for m in ["1", "2", "3"] {
            ports.post("v1", &a, text(m)).expect("posted");
        }
        let mut at_b = listen(&ports, "v1", &b);
        for m in ["1", "2", "3"] {
            let want = format!(r#"{{"data":"{m}"}}"#);
            assert_eq!(next(&mut at_b).await, Some(want));
        }
        let mut at_a = listen(&ports, "v1", &a);
        ports.post("v1", &b, text("back")).expect("posted");
        assert_eq!(next(&mut at_a).await, Some(r#"{"data":"back"}"#.into()));

        // A second listener takes over, and a closed channel is told.
        let mut again = listen(&ports, "v1", &b);
        assert_eq!(next(&mut at_b).await, None);
        ports.post("v1", &a, text("last")).expect("posted");
        ports.close("v1", &a).expect("closed");
        assert_eq!(next(&mut again).await, Some(r#"{"data":"last"}"#.into()));
        for end in [&mut again, &mut at_a] {
            assert_eq!(next(end).await, Some(r#"{"closed":true}"#.into()));
        }
        assert_eq!(code(ports.post("v1", &a, text("x"))), "not_found");
        assert!(ports.table().ends.is_empty());
    }

    #[tokio::test]
    async fn only_the_holder_uses_an_end() {
        let ports = ports();
        let [a, b] = ports.channel(&"v1".into());
        let denied = "permission_denied";
        assert_eq!(code(ports.post("v2", &a, text("x"))), denied);
        assert_eq!(code(ports.transfer("v2", &b, "v2")), denied);
        assert_eq!(code(ports.close("v2", &b)), denied);
        let (out, _values) = Emitter::channel();
        assert_eq!(code(ports.listen("v2", &a, &out).await), denied);
        ports.post("", &a, text("x")).expect("host code may");

        assert_eq!(code(ports.transfer("v1", &b, "v9")), "not_found");
        assert_eq!(code(ports.transfer("v1", &b, "worker:w9")), "not_found");
        assert_eq!(code(ports.transfer("v1", &b, "worker:w2")), denied);
        ports.transfer("v1", &b, "worker:w1").expect("handed over");
        assert_eq!(code(ports.post("v1", &b, text("x"))), denied);
        let mut at_b = listen(&ports, "worker:w1", &b);
        assert_eq!(next(&mut at_b).await, Some(r#"{"data":"x"}"#.into()));
        let mut at_a = listen(&ports, "v1", &a);
        tokio::task::yield_now().await;
        ports.drop_owner("worker:w1");
        assert_eq!(next(&mut at_a).await, Some(r#"{"closed":true}"#.into()));
        assert_eq!(next(&mut at_b).await, None);
    }

    #[tokio::test]
    async fn an_end_nobody_reads_fills_up() {
        let ports = ports();
        let [a, _] = ports.channel(&"v1".into());
        for _ in 0..MAX_QUEUED {
            ports.post("v1", &a, Value::Null).expect("room");
        }
        assert_eq!(code(ports.post("v1", &a, Value::Null)), "port_full");
        let huge = Value::Bytes(vec![0; MAX_MESSAGE + 1].into());
        assert_eq!(code(ports.post("v1", &a, huge)), "too_large");
    }
}
