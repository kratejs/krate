//! The window and webview layer of Krate Native. The shell sees traits; each
//! operating system has one module that implements them.

mod request;

pub use request::{Body, Handler, Request, Response, ResponseFuture, ViewRef, percent_decode};
