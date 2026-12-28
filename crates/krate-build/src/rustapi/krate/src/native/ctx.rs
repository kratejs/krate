use std::sync::Arc;

use serde::de::DeserializeOwned;
use tokio::sync::watch;

use crate::wire::{Payload, Value};
use crate::{Error, Result};

/// Who called a host function, and whether they still wait for it. A function
/// that wants it takes it as its first parameter; the page does not see that.
#[derive(Clone, Debug)]
pub struct Ctx {
    window: Arc<str>,
    gone: watch::Receiver<bool>,
}

/// Cancels a [`Ctx`] when it is dropped.
pub(super) struct Alive(#[allow(dead_code)] watch::Sender<bool>);

impl Ctx {
    pub(super) fn new(window: &str) -> (Ctx, Alive) {
        let (alive, gone) = watch::channel(false);
        let ctx = Ctx {
            window: window.into(),
            gone,
        };
        (ctx, Alive(alive))
    }

    /// The id of the window that called. Empty when it was no window.
    pub fn window(&self) -> &str {
        &self.window
    }

    /// Whether the caller does not wait any more. For functions that are not
    /// async; the future of an async one is dropped.
    pub fn is_cancelled(&self) -> bool {
        self.gone.has_changed().is_err()
    }

    /// Resolves once the caller does not wait any more.
    pub async fn cancelled(&self) {
        let mut gone = self.gone.clone();
        while gone.changed().await.is_ok() {}
    }
}

/// The arguments of a call.
pub struct Args {
    function: &'static str,
    values: std::vec::IntoIter<Value>,
}

impl Args {
    pub(super) fn read(function: &'static str, payload: &Payload) -> Result<Args> {
        match payload.to_value() {
            Ok(Value::Array(values)) => Ok(Args {
                function,
                values: values.into_iter(),
            }),
            Ok(other) => Err(bad(function, format!("got {}, not a list", other.kind()))),
            Err(e) => Err(bad(function, e)),
        }
    }

    /// The next argument. A missing one is `null`, which an `Option` takes.
    pub fn next<T: DeserializeOwned>(&mut self, name: &str) -> Result<T> {
        let given = self.values.next();
        let missing = given.is_none();
        crate::wire::from_value(given.unwrap_or(Value::Null)).map_err(|e| {
            if missing {
                bad(self.function, format_args!("missing {name}"))
            } else {
                bad(self.function, format_args!("{name}: {e}"))
            }
        })
    }

    pub fn end(mut self) -> Result<()> {
        match self.values.next() {
            None => Ok(()),
            Some(_) => Err(bad(self.function, "too many arguments")),
        }
    }
}

fn bad(function: &str, why: impl std::fmt::Display) -> Error {
    Error::new("bad_args", format!("{function}: {why}"))
}
