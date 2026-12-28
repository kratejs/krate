//! The functions, streams and signals an app can call by id.
//!
//! Every entry knows the permission that gates it, and [`Registry`] checks it
//! in one place. Callers are either a page, a worker or another program with
//! a scope ([`Caller::Scoped`]), or trusted code of the app itself.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};

use krate_native_proto::permission::PermissionSet;
use krate_native_proto::wire::Payload;
use krate_native_proto::{HostError, error::HostResult};
use tokio::sync::{mpsc, watch};

/// What a function learns about the call.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    /// The window, view or worker that made the call; empty for host code.
    pub window: Arc<str>,
}

impl Ctx {
    pub fn from_window(window: impl Into<Arc<str>>) -> Self {
        Self {
            window: window.into(),
        }
    }
}

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Answers one call. Dropping the future cancels the call.
pub type FuncFn = dyn Fn(Ctx, Payload) -> BoxFuture<HostResult<Payload>> + Send + Sync;
/// Produces the values of one stream. Dropping the future ends it.
pub type StreamFn = dyn Fn(Ctx, Payload, Emitter) -> BoxFuture<HostResult<()>> + Send + Sync;
/// Starts watching a signal. The value is `None` until the first one is
/// known. Dropping the receiver ends the subscription.
pub type SignalFn = dyn Fn() -> watch::Receiver<Option<Payload>> + Send + Sync;

/// Where a stream's producer puts its values.
#[derive(Debug, Clone)]
pub struct Emitter(mpsc::Sender<Payload>);

impl Emitter {
    /// Creates an emitter and the end that reads from it. One value may wait
    /// for the reader; the producer waits with the next one.
    pub fn channel() -> (Self, mpsc::Receiver<Payload>) {
        let (tx, rx) = mpsc::channel(1);
        (Self(tx), rx)
    }

    /// Sends one value. Fails when the reader is gone; the producer should
    /// return then.
    pub async fn send(&self, value: Payload) -> HostResult<()> {
        self.0.send(value).await.map_err(|_| HostError::canceled())
    }

    /// Completes when the reader is gone.
    pub async fn closed(&self) {
        self.0.closed().await;
    }
}

#[derive(Clone)]
pub enum Export {
    Func(Arc<FuncFn>),
    Stream(Arc<StreamFn>),
    Signal(Arc<SignalFn>),
}

/// How an entry may be reached from outside the app's own code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Pages need this permission; the empty name needs none.
    Permission(String),
    /// Only host code reaches it.
    HostOnly,
}

#[derive(Clone)]
struct Entry {
    export: Export,
    access: Access,
    owner: Arc<str>,
}

/// One id with its implementation.
pub struct Registration {
    pub id: String,
    pub export: Export,
    pub access: Access,
}

impl Registration {
    pub fn func<F, Fut>(id: impl Into<String>, access: Access, f: F) -> Self
    where
        F: Fn(Ctx, Payload) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HostResult<Payload>> + Send + 'static,
    {
        Self {
            id: id.into(),
            export: Export::Func(Arc::new(move |c, a| Box::pin(f(c, a)))),
            access,
        }
    }

    pub fn stream<F, Fut>(id: impl Into<String>, access: Access, f: F) -> Self
    where
        F: Fn(Ctx, Payload, Emitter) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HostResult<()>> + Send + 'static,
    {
        Self {
            id: id.into(),
            export: Export::Stream(Arc::new(move |c, a, e| Box::pin(f(c, a, e)))),
            access,
        }
    }

    pub fn signal<F>(id: impl Into<String>, access: Access, f: F) -> Self
    where
        F: Fn() -> watch::Receiver<Option<Payload>> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            export: Export::Signal(Arc::new(f)),
            access,
        }
    }
}

/// App code that no permission gates.
pub const OPEN: Access = Access::Permission(String::new());

/// Who asks for an id.
#[derive(Debug, Clone, Copy)]
pub enum Caller<'a> {
    /// The app's own host code and child processes.
    Trusted,
    /// A page or worker, limited by the app's permissions and its own scope.
    Scoped(&'a str),
}

pub struct Registry {
    permissions: PermissionSet,
    entries: RwLock<HashMap<String, Entry>>,
}

impl Registry {
    pub fn new(permissions: PermissionSet) -> Self {
        Self {
            permissions,
            entries: RwLock::default(),
        }
    }

    pub fn permissions(&self) -> &PermissionSet {
        &self.permissions
    }

    /// Replaces everything `owner` registered before with `list`. Nothing
    /// changes when an id belongs to another owner or appears twice.
    pub fn register(
        &self,
        owner: &str,
        list: impl IntoIterator<Item = Registration>,
    ) -> Result<(), String> {
        let owner: Arc<str> = owner.into();
        let mut fresh = HashMap::new();
        for r in list {
            let entry = Entry {
                export: r.export,
                access: r.access,
                owner: owner.clone(),
            };
            if fresh.insert(r.id.clone(), entry).is_some() {
                return Err(format!("{:?} is registered twice", r.id));
            }
        }
        let mut entries = self.entries.write().unwrap_or_else(PoisonError::into_inner);
        let taken = fresh
            .keys()
            .find(|id| entries.get(*id).is_some_and(|e| e.owner != owner));
        if let Some(id) = taken {
            return Err(format!(
                "{id:?} is already registered by {}",
                entries[id].owner
            ));
        }
        entries.retain(|_, e| e.owner != owner);
        entries.extend(fresh);
        Ok(())
    }

    /// Finds an id for a caller. An id that host code alone may use does not
    /// exist for anybody else.
    pub fn find(&self, id: &str, caller: Caller) -> HostResult<Option<Export>> {
        let entries = self.entries.read().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = entries.get(id) else {
            return Ok(None);
        };
        match (caller, &entry.access) {
            (Caller::Trusted, _) => {}
            (Caller::Scoped(_), Access::HostOnly) => return Ok(None),
            (Caller::Scoped(who), Access::Permission(p)) => {
                if !self.permissions.allows_for(who, p) {
                    return Err(HostError::denied(p));
                }
            }
        }
        Ok(Some(entry.export.clone()))
    }

    /// The ids that start with `prefix`, sorted.
    pub fn ids(&self, prefix: &str) -> Vec<String> {
        let entries = self.entries.read().unwrap_or_else(PoisonError::into_inner);
        let mut ids: Vec<_> = entries
            .keys()
            .filter(|id| id.starts_with(prefix))
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// Calls a function from the app's own code.
    pub async fn invoke(&self, ctx: Ctx, id: &str, args: Payload) -> HostResult<Payload> {
        match self.find(id, Caller::Trusted)? {
            Some(Export::Func(f)) => crate::scheme::guard(f(ctx, args))
                .await
                .unwrap_or_else(|p| Err(p.into_error(true))),
            _ => Err(HostError::not_found(format!("no such function {id:?}"))),
        }
    }
}
