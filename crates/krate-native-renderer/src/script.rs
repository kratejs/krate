//! What stands in for `krate-script` in a program without the script engine:
//! the same names, and an engine that never runs. Pages load, are styled and laid
//! out, and take input; their scripts are not fetched.

use std::cell::{Cell, RefCell};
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
    fn page_hidden(&self) -> bool;
    fn fetch(&self, request: FetchRequest, sink: FetchSink);
    fn fetch_abort(&self, id: u64);
    fn console(&self, entry: &ConsoleEntry);
    fn clipboard_write(&self, text: &str);
    fn clipboard_read(&self) -> Option<String>;
    fn clipboard_write_formats(&self, formats: Vec<krate_doc::editing::transfer::Format>);
    fn clipboard_formats(&self) -> Option<Vec<String>>;
    fn clipboard_read_format(&self, format: &str) -> Option<Vec<u8>>;
    fn download(&self, url: &str, name: &str, body: Option<Vec<u8>>);
    fn open_external(&self, url: &str);
    fn close(&self);
    fn wake(&self);
    fn announces_answers(&self) -> bool;
    fn dialog(&self, kind: u8, message: &str, default: &str) -> Option<(bool, String)>;
}

#[derive(Clone, Debug)]
pub struct Navigation {
    pub url: String,
    pub replace: bool,
    pub history_index: Option<usize>,
}

#[derive(Default)]
pub struct Tick {
    pub navigation: Option<Navigation>,
    pub again: Option<Duration>,
    pub frame: bool,
}

pub enum Evaluation {}

#[derive(Default)]
pub struct LocalStore(RefCell<Vec<(String, String)>>);

impl LocalStore {
    pub fn new(_: Option<std::path::PathBuf>) -> Self {
        Self::default()
    }

    pub fn clear(&self) {}
}

/// The entries, cookies and storage of a view, as `krate_script::Session` keeps
/// them: compiled pages use them without an engine.
pub struct Session {
    history: RefCell<(Vec<Entry>, usize)>,
    docs: Cell<u64>,
    local: Rc<LocalStore>,
    session: RefCell<Vec<(String, String)>>,
    cookies: RefCell<Vec<(String, String)>>,
}

#[derive(Clone)]
struct Entry {
    url: String,
    state: String,
    doc: u64,
    scroll: (f64, f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Go {
    pub index: usize,
    pub url: String,
    pub state: String,
    pub same_document: bool,
    pub scroll: (f64, f64),
}

impl Session {
    pub fn sharing(local: Rc<LocalStore>) -> Self {
        Self {
            history: RefCell::default(),
            docs: Cell::new(0),
            local,
            session: RefCell::default(),
            cookies: RefCell::default(),
        }
    }

    pub fn enter(
        &self,
        url: &str,
        replace: bool,
        traverse: Option<usize>,
    ) -> (u64, Option<(f64, f64)>) {
        let doc = self.docs.get() + 1;
        self.docs.set(doc);
        let mut h = self.history.borrow_mut();
        if let Some(index) = traverse.filter(|i| *i < h.0.len()) {
            h.1 = index;
            let old = h.0[index].doc;
            h.0.iter_mut()
                .filter(|e| e.doc == old)
                .for_each(|e| e.doc = doc);
            return (doc, Some(h.0[index].scroll));
        }
        let entry = Entry {
            url: url.to_owned(),
            state: "null".to_owned(),
            doc,
            scroll: (0.0, 0.0),
        };
        let at = h.1;
        if replace && !h.0.is_empty() {
            h.0[at] = entry;
        } else {
            h.0.truncate(at + 1);
            h.0.push(entry);
            h.1 = h.0.len() - 1;
        }
        (doc, None)
    }

    pub fn push(&self, doc: u64, url: &str, state: &str, replace: bool, scroll: (f64, f64)) {
        let mut h = self.history.borrow_mut();
        let at = h.1;
        if let Some(e) = h.0.get_mut(at) {
            if replace {
                (e.url, e.state) = (url.to_owned(), state.to_owned());
                return;
            }
            e.scroll = scroll;
        }
        h.0.truncate(at + 1);
        h.0.push(Entry {
            url: url.to_owned(),
            state: state.to_owned(),
            doc,
            scroll: (0.0, 0.0),
        });
        h.1 = h.0.len() - 1;
    }

    pub fn go(&self, doc: u64, delta: i32, scroll: (f64, f64)) -> Option<Go> {
        let mut h = self.history.borrow_mut();
        let index = usize::try_from(h.1 as i64 + i64::from(delta)).ok()?;
        let entry = h.0.get(index)?.clone();
        let at = h.1;
        h.0[at].scroll = scroll;
        let same_document = entry.doc == doc;
        if same_document {
            h.1 = index;
        }
        Some(Go {
            index,
            url: entry.url,
            state: entry.state,
            same_document,
            scroll: entry.scroll,
        })
    }

    pub fn leave(&self, doc: u64, scroll: (f64, f64)) {
        let mut h = self.history.borrow_mut();
        let at = h.1;
        if let Some(e) = h.0.get_mut(at).filter(|e| e.doc == doc) {
            e.scroll = scroll;
        }
    }

    pub fn url(&self) -> Option<String> {
        let h = self.history.borrow();
        h.0.get(h.1).map(|e| e.url.clone())
    }

    pub fn state(&self) -> Option<String> {
        let h = self.history.borrow();
        h.0.get(h.1).map(|e| e.state.clone())
    }

    pub fn history_len(&self) -> usize {
        self.history.borrow().0.len()
    }

    pub fn cookies(&self) -> String {
        let cookies = self.cookies.borrow();
        let text = cookies.iter().map(|(k, v)| {
            if k.is_empty() {
                v.clone()
            } else {
                format!("{k}={v}")
            }
        });
        text.collect::<Vec<_>>().join("; ")
    }

    pub fn set_cookie(&self, text: &str) {
        let mut parts = text.split(';');
        let pair = parts.next().unwrap_or("").trim();
        let (name, value) = match pair.split_once('=') {
            Some((k, v)) => (k.trim().to_owned(), v.trim().to_owned()),
            None => (String::new(), pair.to_owned()),
        };
        if name.is_empty() && value.is_empty() {
            return;
        }
        let expired = parts.any(|a| {
            let a = a.trim().to_ascii_lowercase();
            a == "max-age=0"
                || a.starts_with("max-age=-")
                || a.starts_with("expires=thu, 01 jan 1970")
        });
        let mut cookies = self.cookies.borrow_mut();
        cookies.retain(|(k, _)| *k != name);
        if !expired {
            cookies.push((name, value));
        }
    }

    pub fn storage_area(&self, area: u32) -> &RefCell<Vec<(String, String)>> {
        if area == 0 {
            &self.local.0
        } else {
            &self.session
        }
    }

    /// Without the engine nothing is kept between runs.
    pub fn persist_local(&self) {}
}

pub struct Embed(Rc<Session>);

impl Embed {
    pub fn with_session(_: bool, session: Session) -> Self {
        Self(Rc::new(session))
    }

    pub fn set_host(&mut self, _: Rc<dyn Host>) {}

    pub fn set_late_scripts(&mut self, _: bool) {}

    pub fn session(&self) -> Rc<Session> {
        self.0.clone()
    }

    pub fn loaded_only(&mut self, _: &mut Doc, _: Option<&Navigation>, _: &[String]) -> bool {
        false
    }

    pub fn drawing(&mut self) {}

    pub fn collect_garbage(&mut self, _: &mut Doc) {}

    pub fn css_events(&mut self, _: &mut Doc, _: &[krate_doc::AnimationEventRecord]) {}

    pub fn set_join(&mut self, _: Option<u64>) {}

    pub fn traversed(&mut self, _: String, _: String) {}

    pub fn moved(&mut self, _: String, _: String) {}

    pub fn take_traversal(&mut self) -> Option<(String, String)> {
        None
    }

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

#[test]
fn engine_free_pages_keep_history_and_reject_scripts() {
    let options = krate_doc::Options::new("", "a/index.html");
    let mut doc = Doc::load("<main>Static</main><script>throw 1</script>", &options);
    let session = Session::sharing(Rc::new(LocalStore::new(None)));
    let (id, _) = session.enter("/a/", false, None);
    let mut page = Embed::with_session(true, session);
    page.loaded(&mut doc, None);
    assert!(!page.running());
    assert_eq!(page.eval_detached(&mut doc, "1").unwrap_err(), NO_ENGINE);
    let history = page.session();
    history.push(id, "/a/#next", "null", false, (0., 32.));
    let back = history.go(id, -1, (0., 0.)).expect("back entry");
    assert!(back.same_document);
    assert_eq!(back.url, "/a/");
    assert_eq!(back.scroll, (0., 32.));
}
