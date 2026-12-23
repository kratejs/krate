//! What host functions return, by the traits the type has.

use std::fmt::Display;
use std::sync::{Mutex, PoisonError};

use futures_core::Stream;
use serde::Serialize;

use crate::wire::Payload;
use crate::{Error, Result};

/// A returned value on its way to the page.
pub struct Reply<T>(Mutex<Option<T>>);

impl<T> Reply<T> {
    pub fn new(value: T) -> Self {
        Self(Mutex::new(Some(value)))
    }

    fn take(&self) -> T {
        let mut value = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        value.take().expect("a reply is taken once")
    }
}

fn encode<T: Serialize>(value: &T) -> Result<Payload> {
    Payload::encode(value).map_err(|e| Error::new("bad_result", e.to_string()))
}

fn shown(e: impl Display) -> Error {
    Error::new("internal", e.to_string())
}

/// A `Result` whose error is an [`Error`] or becomes one with `?`.
pub trait ReplyFallible {
    fn reply(&self) -> Result<Payload>;
}

impl<T: Serialize, E: Into<Error>> ReplyFallible for &&Reply<Result<T, E>> {
    fn reply(&self) -> Result<Payload> {
        encode(&self.take().map_err(Into::into)?)
    }
}

/// A `Result` whose error is a text, or has one: `String`, `anyhow::Error`.
pub trait ReplyShown {
    fn reply(&self) -> Result<Payload>;
}

impl<T: Serialize, E: Display> ReplyShown for &Reply<Result<T, E>> {
    fn reply(&self) -> Result<Payload> {
        encode(&self.take().map_err(shown)?)
    }
}

/// Any other value.
pub trait ReplyPlain {
    fn reply(&self) -> Result<Payload>;
}

impl<T: Serialize> ReplyPlain for Reply<T> {
    fn reply(&self) -> Result<Payload> {
        encode(&self.take())
    }
}

pub trait OpenFallible {
    type Stream;
    fn open(&self) -> Result<Self::Stream>;
}

impl<S: Stream, E: Into<Error>> OpenFallible for &&Reply<Result<S, E>> {
    type Stream = S;
    fn open(&self) -> Result<S> {
        self.take().map_err(Into::into)
    }
}

pub trait OpenShown {
    type Stream;
    fn open(&self) -> Result<Self::Stream>;
}

impl<S: Stream, E: Display> OpenShown for &Reply<Result<S, E>> {
    type Stream = S;
    fn open(&self) -> Result<S> {
        self.take().map_err(shown)
    }
}

pub trait OpenPlain {
    type Stream;
    fn open(&self) -> Result<Self::Stream>;
}

impl<S: Stream> OpenPlain for Reply<S> {
    type Stream = S;
    fn open(&self) -> Result<S> {
        Ok(self.take())
    }
}
