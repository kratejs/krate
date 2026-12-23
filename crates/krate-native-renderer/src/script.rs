//! What stands in for `krate-script` in a program without the script engine:
//! the same names, and an engine that never runs. Pages load, are styled and laid
//! out, and take input; their scripts are not fetched.

use std::rc::Rc;
use std::time::Duration;

use krate_doc::Doc;

pub const NO_ENGINE: &str = "this shell was built without the script engine";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
}

#[derive(Clone, Debug)]
pub struct ConsoleEntry {
    pub level: Level,
    pub message: String,
    pub file: String,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct FetchRequest {
    pub id: u64,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct FetchSink;

impl FetchSink {
    pub fn head(&self, _: u16, _: &str, _: Vec<(String, String)>) {}
    pub fn chunk_held(&self, _: Vec<u8>, _: Box<dyn Send>) {}
    pub fn end(&self) {}
    pub fn error(&self, _: &str) {}
}

/// Nobody calls it here.
#[allow(dead_code)]
pub trait Host {
    fn fetch(&self, request: FetchRequest, sink: FetchSink);
    fn fetch_abort(&self, id: u64);
    fn console(&self, entry: &ConsoleEntry);
    fn clipboard_write(&self, text: &str);
    fn clipboard_read(&self) -> Option<String>;
    fn clipboard_write_formats(&self, formats: Vec<krate_doc::editing::transfer::Format>);
    fn clipboard_formats(&self) -> Option<Vec<String>>;
    fn clipboard_read_format(&self, format: &str) -> Option<Vec<u8>>;
    fn open_external(&self, url: &str);
    fn close(&self);
    fn wake(&self);
    fn announces_answers(&self) -> bool;
    fn dialog(&self, kind: u8, message: &str, default: &str) -> Option<(bool, String)>;
}

#[derive(Clone, Debug)]
pub struct Navigation {
    pub url: String,
}

#[derive(Default)]
pub struct Tick {
    pub navigation: Option<Navigation>,
    pub again: Option<Duration>,
    pub frame: bool,
}

pub enum Evaluation {}

#[derive(Default)]
pub struct LocalStore;

impl LocalStore {
    pub fn new(_: Option<std::path::PathBuf>) -> Self {
        Self
    }
}

pub struct Session;

impl Session {
    pub fn sharing(_: Rc<LocalStore>) -> Self {
        Self
    }
}

pub struct Embed;

impl Embed {
    pub fn with_session(_: bool, _: Session) -> Self {
        Self
    }

    pub fn set_host(&mut self, _: Rc<dyn Host>) {}

    pub fn set_late_scripts(&mut self, _: bool) {}

    pub fn collect_garbage(&mut self, _: &mut Doc) {}

    pub fn running(&self) -> bool {
        false
    }

    pub fn unloading(&mut self, _: &mut Doc) {}

    pub fn loaded(&mut self, _: &mut Doc, _: Option<&Navigation>) {}

    pub fn tick(&mut self, _: &mut Doc) -> Tick {
        Tick::default()
    }

    pub fn frame(&mut self, _: &mut Doc) -> bool {
        false
    }

    pub fn environment_changed(&mut self, _: &mut Doc, _resized: bool) {}

    pub fn start(&mut self, _: &mut Doc, _source: &str) -> Result<Evaluation, String> {
        Err(NO_ENGINE.into())
    }

    pub fn value(&mut self, _: &mut Doc, of: &Evaluation) -> Option<Result<String, String>> {
        match *of {}
    }

    pub fn eval(&mut self, _: &mut Doc, _source: &str) -> Result<String, String> {
        Err("scripts are off".into())
    }

    pub fn eval_detached(&mut self, _: &mut Doc, _source: &str) -> Result<(), String> {
        Err(NO_ENGINE.into())
    }
}
