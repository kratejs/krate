//! The SDK: what pages and host code can ask of the desktop.
//!
//! Every operation is a function or stream with an id of the table in
//! `krate_native_proto::ids`, which also names its permission. An area is a
//! module that returns its [`Registration`]s.

pub mod app;
pub mod automation;
pub mod badge;
pub mod chrome;
pub mod clipboard;
pub mod cookies;
pub mod crash;
#[cfg(feature = "sqlite")]
pub mod db;
pub mod desk;
pub mod dialog;
pub mod dirs;
pub mod dist;
pub mod downloads;
pub mod extension;
pub mod fs;
pub mod instance;
#[cfg(feature = "sqlite")]
pub mod kv;
pub mod login;
pub mod media;
pub mod menu;
pub mod notify;
pub mod offscreen;
pub mod os;
pub mod page;
pub mod permission;
pub mod port;
pub mod power;
pub mod remote;
pub mod screen;
pub mod shortcut;
pub mod theme;
pub mod topic;
pub mod tray;
pub mod updater;
pub mod window;
pub mod worker;

use std::future::Future;

use bytes::Bytes;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::ids;
use krate_native_proto::wire::{Payload, Value, from_value};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::registry::{Access, Ctx, Emitter, Registration};

/// The arguments of one call, read in order.
pub struct Args {
    id: &'static str,
    items: std::vec::IntoIter<Value>,
    read: usize,
}

impl Args {
    pub fn new(id: &'static str, args: &Payload) -> HostResult<Self> {
        match args.to_value() {
            Ok(Value::Array(items)) => Ok(Self {
                id,
                items: items.into_iter(),
                read: 0,
            }),
            Ok(other) => Err(HostError::bad_args(format!(
                "{id}: expected an array of arguments, found {}",
                other.kind()
            ))),
            Err(e) => Err(HostError::bad_args(format!("{id}: {e}"))),
        }
    }

    /// The next argument as it came.
    pub fn value(&mut self, name: &str) -> HostResult<Value> {
        let n = self.read;
        self.read += 1;
        self.items.next().ok_or_else(|| {
            HostError::bad_args(format!("{}: missing argument {n} ({name})", self.id))
        })
    }

    fn wrong(&self, name: &str, why: impl std::fmt::Display) -> HostError {
        HostError::bad_args(format!(
            "{}: argument {} ({name}): {why}",
            self.id,
            self.read - 1
        ))
    }

    pub fn required<T: DeserializeOwned>(&mut self, name: &str) -> HostResult<T> {
        let v = self.value(name)?;
        from_value(v).map_err(|e| self.wrong(name, e))
    }

    /// `None` when the argument is missing or null.
    pub fn optional<T: DeserializeOwned>(&mut self, name: &str) -> HostResult<Option<T>> {
        if self.items.len() == 0 {
            return Ok(None);
        }
        self.required(name)
    }

    /// Binary data, not copied.
    pub fn bytes(&mut self, name: &str) -> HostResult<Bytes> {
        match self.value(name)? {
            Value::Bytes(b) => Ok(b),
            other => Err(self.wrong(name, format_args!("expected bytes, found {}", other.kind()))),
        }
    }

    /// Refuses arguments nobody read.
    pub fn done(self) -> HostResult<()> {
        if self.items.len() > 0 {
            return Err(HostError::bad_args(format!(
                "{}: too many arguments",
                self.id
            )));
        }
        Ok(())
    }
}

/// The access the id table gives an SDK id. An id that is not in the table is
/// not for pages.
fn access(id: &str) -> Access {
    ids::lookup(id).map_or(Access::HostOnly, |row| {
        Access::Permission(row.permission.clone())
    })
}

pub fn encode<T: Serialize + ?Sized>(value: &T) -> HostResult<Payload> {
    Payload::encode(value).map_err(|e| HostError::internal(format!("encoding the result: {e}")))
}

/// An operation that waits for something.
pub fn func<F, Fut>(id: &'static str, f: F) -> Registration
where
    F: Fn(Ctx, Args) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = HostResult<Payload>> + Send + 'static,
{
    let f = std::sync::Arc::new(f);
    Registration::func(id, access(id), move |ctx, args| {
        let f = f.clone();
        async move { f(ctx, Args::new(id, &args)?).await }
    })
}

/// An operation that answers with many values.
pub fn stream<F, Fut>(id: &'static str, f: F) -> Registration
where
    F: Fn(Ctx, Args, Emitter) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = HostResult<()>> + Send + 'static,
{
    let f = std::sync::Arc::new(f);
    Registration::stream(id, access(id), move |ctx, args, out| {
        let f = f.clone();
        async move { f(ctx, Args::new(id, &args)?, out).await }
    })
}

/// An operation that blocks its thread: files, databases, the system.
pub fn blocking<F>(id: &'static str, f: F) -> Registration
where
    F: Fn(Args) -> HostResult<Payload> + Send + Sync + 'static,
{
    let f = std::sync::Arc::new(f);
    func(id, move |_, args| {
        let f = f.clone();
        async move {
            tokio::task::spawn_blocking(move || f(args))
                .await
                .unwrap_or_else(|e| match e.try_into_panic() {
                    // Up to the guard of the call, which reports it.
                    Ok(panic) => std::panic::resume_unwind(panic),
                    Err(_) => Err(HostError::canceled()),
                })
        }
    })
}

/// Every area this shell has, and an `unsupported` answer for each id of the
/// table it lacks: pages know that code from systems without a feature.
pub fn all(areas: Vec<Registration>) -> Vec<Registration> {
    let have: std::collections::HashSet<String> = areas.iter().map(|r| r.id.clone()).collect();
    let missing = ids::sdk_ids()
        .iter()
        .filter(|row| !have.contains(&row.id))
        .map(|row| {
            let id: &'static str = &row.id;
            func(id, move |_, _| async move {
                Err(HostError::unsupported(format!(
                    "{id} is not available in this shell"
                )))
            })
        });
    let missing: Vec<_> = missing.collect();
    areas.into_iter().chain(missing).collect()
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::registry::Export;

    /// A desk without windows, as in browser mode.
    pub fn desk(dir: &std::path::Path) -> std::sync::Arc<desk::Desk> {
        let dirs = dirs::AppDirs {
            data: dir.join("data"),
            cache: dir.join("cache"),
            config: dir.join("config"),
            log: dir.join("log"),
            temp: dir.join("temp"),
        };
        let scope = fs::Scope::of_app(&dirs).expect("a scope");
        let table = std::sync::Arc::<krate_native_proto::permission::PermissionTable>::default();
        let set = table.parse(&["*"; 0]).expect("no permissions");
        let windows = crate::windows::Windows::new(set);
        let media = media::Media::new("App", None, None);
        desk::Desk::new(windows, scope.into(), media)
    }

    /// Calls an operation of an area with JSON; the error is its code.
    pub async fn call(area: &[Registration], id: &str, args: &str) -> Result<String, String> {
        let entry = area.iter().find(|r| r.id == id).expect(id);
        let Export::Func(f) = &entry.export else {
            panic!("{id} is no function");
        };
        let args = krate_native_proto::wire::Frame::from_json(args.to_owned());
        match f(Ctx::default(), args.payload().clone()).await {
            Ok(value) => Ok(value.json().to_owned()),
            Err(e) => Err(e.code.to_string()),
        }
    }
}
