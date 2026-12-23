//! A backend from outside the platform crate: windows that are only numbers and
//! pages that are only text. It shows that nothing private is needed for one,
//! and that the shell uses the one `app.json` names.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::Method;
use krate_native_platform::backend::{
    Backend, Client, Core, Evaluated, EventLoop, Found, Native, Queue, route,
};
use krate_native_platform::chrome::{ChromeChange, ChromeState, Feature, Look};
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::{MenuItem, PageCommand};
use krate_native_platform::page::FindOptions;
use krate_native_platform::remote::Page;
use krate_native_platform::screen::Display;
use krate_native_platform::{
    AppHandle, Error, Options, Queried, Request, Result, ViewRef, WindowCommand, WindowOptions,
    WindowRef, WindowState, probe,
};

use crate::binary::{Shell, WAIT, app};

/// The program of the test runs the shell itself when this names an app.
const APP: &str = "KRATE_TEST_BACKEND_APP";

#[derive(Default)]
struct Numbers {
    ended: Cell<bool>,
    titles: RefCell<HashMap<WindowRef, String>>,
    /// The address and the text of each page.
    pages: RefCell<HashMap<ViewRef, (String, String)>>,
}

thread_local! {
    static CORE: OnceCell<Rc<Core<Numbers>>> = const { OnceCell::new() };
}

fn no<T>(what: &str) -> Result<T> {
    Err(Error::Unsupported(what.into()))
}

impl Native for Numbers {
    type Window = WindowRef;
    type Webview = ViewRef;
    const DIVIDER: i32 = 1;
    const SLOP: i32 = 0;

    fn current() -> Rc<Core<Self>> {
        CORE.with(|c| c.get().cloned()).expect("an app")
    }

    fn new_window(&self, id: WindowRef, o: &WindowOptions, _: &Look) -> Result<WindowRef> {
        self.titles.borrow_mut().insert(id, o.title.clone());
        Ok(id)
    }

    fn show_first(&self, _: &WindowRef) {}

    fn new_webview(
        &self,
        _: &WindowRef,
        view: ViewRef,
        remote: Option<&Rc<Page>>,
    ) -> Result<Option<ViewRef>> {
        match remote {
            Some(_) => no("a page of the web"),
            None => Ok(Some(view)),
        }
    }

    fn destroy_webview(&self, view: ViewRef) {
        self.pages.borrow_mut().remove(&view);
    }

    fn destroy_window(&self, window: &WindowRef) {
        Self::current().window_gone(*window);
    }

    fn command(&self, window: &WindowRef, command: &WindowCommand) {
        if let WindowCommand::SetTitle(title) = command {
            self.titles.borrow_mut().insert(*window, title.clone());
        }
    }

    fn state(&self, window: &WindowRef) -> WindowState {
        WindowState {
            title: self.titles.borrow()[window].clone(),
            ..WindowState::default()
        }
    }

    fn frame(&self, _: &WindowRef) -> Rect {
        Rect::new(0, 0, 800, 600)
    }

    fn displays(&self) -> Result<Vec<Display>> {
        let all = Rect::new(0, 0, 1920, 1080);
        Ok(vec![Display::placed(all, all)])
    }

    fn client(&self, _: &WindowRef) -> Client {
        Client {
            width: 800,
            height: 600,
            scale: 1.0,
        }
    }

    fn place(&self, _: &ViewRef, _: Rect) {}
    fn dividers_moved(&self, _: &WindowRef) {}
    fn focus(&self, _: &WindowRef, _: &ViewRef) {}

    /// Asks the handler of the app, as an engine does for its document.
    fn load(&self, view: &ViewRef, url: &str) {
        let core = Self::current();
        let (view, url) = (*view, url.to_owned());
        let mut request = Request::new(Method::GET, route(&url).unwrap_or("/"));
        request.view = Some(view);
        let answer = Arc::clone(&core.options.handler).handle(request);
        let handle = core.handle.clone();
        core.options.runtime.spawn(async move {
            let mut body = answer.await.body;
            let mut text = Vec::new();
            while let Some(chunk) = body.chunk().await {
                text.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&text).into_owned();
            handle.post(move |_| {
                let core = Self::current();
                core.native.pages.borrow_mut().insert(view, (url, text));
                core.page_loaded(view);
            });
        });
    }

    fn url(&self, view: &ViewRef) -> String {
        let pages = self.pages.borrow();
        pages.get(view).map(|p| p.0.clone()).unwrap_or_default()
    }

    fn run(&self, _: &ViewRef, _: &str) {}

    fn ask(&self, _: &ViewRef, _: &str, answer: Evaluated) {
        answer(String::new());
    }

    fn query(&self, view: &ViewRef, expression: &str, answer: Answer<Queried>) -> Result<()> {
        let pages = self.pages.borrow();
        let page = pages.get(view).ok_or(Error::Closed)?;
        answer(match expression {
            "document.title" => {
                let rest = page.1.split_once("<title>").map_or("", |(_, r)| r);
                let title = rest.split_once("</title>").map_or("", |(t, _)| t);
                Ok(format!("{title:?}"))
            }
            other => Err(format!("this page cannot evaluate {other:?}")),
        });
        Ok(())
    }

    fn page_command(&self, _: &ViewRef, _: &PageCommand) -> Result<()> {
        no("the command")
    }

    fn zoom(&self, _: &ViewRef) -> Result<f64> {
        Ok(1.0)
    }

    fn set_zoom(&self, _: &ViewRef, _: f64) -> Result<()> {
        no("zoom")
    }

    fn find(&self, _: &ViewRef, _: &str, _: FindOptions, _: bool, found: Found) {
        found(0);
    }

    fn capture(&self, _: &ViewRef, _: Answer<Result<Bytes>>) -> Result<()> {
        no("a picture")
    }

    fn set_bar(&self, _: Option<&WindowRef>, _: &[MenuItem]) -> Result<()> {
        no("a menu bar")
    }

    fn popup(&self, _: WindowRef, _: &WindowRef, _: &[MenuItem], _: Option<(i32, i32)>) {}

    fn file_dialog(&self, _: Option<WindowRef>, _: &FileDialog, answer: Answer<Chosen>) {
        answer(Chosen::default());
    }

    fn message_dialog(&self, _: Option<WindowRef>, _: &MessageDialog, answer: Answer<Pressed>) {
        answer(Pressed::default());
    }

    fn read_clipboard(&self, _: &str) -> Result<Option<Bytes>> {
        no("the clipboard")
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        no("the clipboard")
    }

    fn write_clipboard(&self, _: Vec<Entry>) -> Result<()> {
        no("the clipboard")
    }

    fn features(&self) -> Vec<Feature> {
        Vec::new()
    }

    fn set_look(&self, _: &WindowRef, _: &Look, _: &Look) -> Result<()> {
        Ok(())
    }

    fn read_chrome(&self, _: &WindowRef, _: &mut ChromeState) {}

    fn change_chrome(&self, _: &WindowRef, change: &ChromeChange) -> Result<()> {
        no(&format!("{change:?}"))
    }

    fn quit(&self) {
        self.ended.set(true);
    }
}

struct Loop {
    core: Rc<Core<Numbers>>,
    queue: Arc<Queue>,
    woken: Receiver<()>,
}

impl EventLoop for Loop {
    fn handle(&self) -> AppHandle {
        self.core.handle.clone()
    }

    fn run(self: Box<Self>) -> Result<()> {
        while !self.core.native.ended.get() && self.woken.recv().is_ok() {
            self.queue.run(|job| job(&*self.core));
        }
        self.queue.stop();
        Ok(())
    }
}

struct Text;

impl Backend for Text {
    fn name(&self) -> &'static str {
        "native"
    }

    fn probe(&self) -> probe::Info {
        probe::info()
    }

    fn start(&self, options: Options) -> Result<Box<dyn EventLoop>> {
        eprintln!("started with {:?}", options.renderer);
        let (wake, woken) = channel();
        let wake = Mutex::new(wake);
        let queue = Arc::new(Queue::new(Box::new(move || {
            let _ = wake.lock().expect("alive").send(());
        })));
        let handle = AppHandle::new(queue.clone());
        let core = Core::new(Numbers::default(), options, handle);
        CORE.with(|c| c.set(core.clone()).ok()).expect("one app");
        Ok(Box::new(Loop { core, queue, woken }))
    }
}

/// Not a test of its own: the shell that the next one starts.
#[test]
fn the_shell_with_a_backend() {
    let Some(app) = std::env::var_os(APP) else {
        return;
    };
    let args = vec!["--dev".into(), app];
    let ended = krate_shell::cli::main(args, &[&Text]);
    assert_eq!(ended, std::process::ExitCode::SUCCESS);
}

const NATIVE: &str = r#"{"appId":"dev.krate.backend","renderer":"native","rendererWindow":"gpui",
    "logic":{"library":"liblogic.so","pages":2,"native":1}}"#;

#[test]
fn a_backend_shows_the_app() {
    let dir = app(NATIVE);
    let mut command = Command::new(std::env::current_exe().expect("this program"));
    command
        .args(["backend::the_shell_with_a_backend", "--exact"])
        .arg("--nocapture")
        .env(APP, dir.path());
    let mut shell = Shell::spawn(&mut command);
    shell.logs(r#"name: "native", window: "gpui", logic: Some(LogicSpec { library: "liblogic.so""#);
    // The test runner talks first.
    while !shell.line().starts_with("ready") {}
    let end = Instant::now() + WAIT;
    let title = loop {
        let answer = shell.send("query document.title");
        if answer.starts_with("ok") {
            break answer;
        }
        assert!(Instant::now() < end, "{answer}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(title, "ok \"bin ok\"");
    assert_eq!(
        shell.send("query 1 + 1"),
        "error this page cannot evaluate \"1 + 1\""
    );
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// Its pages may be made for the missing backend, so they never open in the
/// webview instead.
#[test]
fn a_backend_that_is_not_there_is_an_error() {
    let dir = app(NATIVE);
    let run = Command::new(env!("CARGO_BIN_EXE_krate-shell"))
        .arg(dir.path())
        .output()
        .expect("the shell runs");
    let error = String::from_utf8_lossy(&run.stderr).into_owned();
    assert_eq!(run.status.code(), Some(1), "{error}");
    assert!(
        error.contains("asks for the renderer \"native\"")
            && error.contains("native.renderer to \"webview\""),
        "{error}"
    );
}
