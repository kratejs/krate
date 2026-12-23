//! In the place of the VM, in a shell for apps without TypeScript host code.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::registry::{Registration, Registry};

pub struct Options {
    pub memory_mb: usize,
    pub watchdog: Duration,
    pub dev: bool,
    pub env: HashMap<String, String>,
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
}

/// There is none.
pub struct JsHost(Infallible);

impl JsHost {
    pub fn start(
        _: Options,
        _: Weak<Registry>,
        _: tokio::runtime::Handle,
    ) -> Result<Arc<Self>, String> {
        Err("this shell runs no TypeScript host code; build the app again with krate native build --release".into())
    }

    pub async fn load(
        self: &Arc<Self>,
        _: String,
        _: Option<Vec<u8>>,
        _: &str,
    ) -> Result<Vec<Registration>, String> {
        match self.0 {}
    }

    pub fn collect_garbage(&self) {
        match self.0 {}
    }

    pub fn close(&self) {
        match self.0 {}
    }
}
