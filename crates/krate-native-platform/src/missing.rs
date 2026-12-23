//! Systems whose layer is not written yet: everything but the types.

use crate::probe::{Info, info};
use crate::{AppHandle, Error, Options, Result};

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

pub fn probe() -> Info {
    info()
}

pub mod media {
    use crate::permission::{Consent, Kind, Source};
    use crate::{AppHandle, Error, Result};

    pub async fn consent(_: Kind) -> Result<Consent> {
        Ok(Consent::Unknown)
    }

    pub async fn ask_consent(_: &AppHandle, _: Kind) -> Result<Consent> {
        Ok(Consent::Unknown)
    }

    pub fn sources(_: u32) -> Result<Vec<Source>> {
        Err(Error::Unsupported("a list of screens and windows".into()))
    }
}
