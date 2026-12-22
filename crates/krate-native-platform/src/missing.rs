//! Systems whose layer is not written yet: everything but the types.

use crate::{AppHandle, Error, Options, Result, probe};

pub struct App(AppHandle);

impl App {
    pub fn new(_: Options) -> Result<Self> {
        Err(Error::Unsupported("the Rust shell".into()))
    }

    pub fn handle(&self) -> AppHandle {
        self.0.clone()
    }

    pub fn run(self) -> Result<()> {
        Err(Error::Unsupported("the Rust shell".into()))
    }
}

pub fn probe() -> probe::Info {
    probe::info()
}
