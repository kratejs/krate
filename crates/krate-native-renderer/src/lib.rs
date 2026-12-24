//! Pages of Krate Native without a webview.
//!
//! [`Renderer`] is a backend of `krate_native_platform`. `krate_doc` styles, lays
//! out and draws the documents, `krate_script` runs their scripts, and a
//! [`window::WindowSystem`] shows them. What is the same for every backend
//! (windows and views by number, layouts, releasing and restoring) comes from the
//! `Core` of the platform crate.
//!
//! ```text
//! krate-shell    the app: host code, SDK, requests
//! Core           windows, views, layouts
//! this crate     pages, input, menus, dialogs, find, zoom, pictures
//! window::*      one implementation for each window library
//! ```
//!
//! Everything here lives on the main thread. The requests of a page run on the
//! async runtime of the shell and wake the main thread when a part of an answer
//! is there.

mod access;
mod cookies;
mod dialog;
mod ime;
mod input;
mod logic;
mod menu;
mod native;
mod net;
mod page;
mod popup;
#[cfg(feature = "script")]
use krate_script as script;
#[cfg(not(feature = "script"))]
mod script;
mod storage;
mod tooltip;
mod touch;
mod view;
pub mod window;

use krate_doc::profile::mark;
use krate_native_platform::backend::{Backend, EventLoop};
use krate_native_platform::{AppHandle, Error, Options, Result, probe};

use crate::window::{Loop, WindowSystem};

#[doc(hidden)]
#[doc(hidden)]
pub use logic::load as load_logic;
pub use logic::provide as provide_logic;

/// The value of `renderer` in `app.json`.
pub const NAME: &str = "native";

/// The backend, with the kinds of window it can show pages in. The first one is
/// that of an app that names none.
pub struct Renderer {
    pub windows: &'static [&'static dyn WindowSystem],
}

impl Renderer {
    fn window_system(&self, name: &str) -> Result<&'static dyn WindowSystem> {
        let mut all = self.windows.iter().copied();
        let found = if name.is_empty() {
            all.next()
        } else {
            all.find(|w| w.name() == name)
        };
        found.ok_or_else(|| {
            let known: Vec<_> = self.windows.iter().map(|w| w.name()).collect();
            Error::failed(format!(
                "the app asks for the window {name:?} of the native renderer, and this krate-shell has: {}. Set native.rendererWindow in krate.config.ts to one of them",
                known.join(", ")
            ))
        })
    }
}

/// What the window opens while it runs has to be there.
#[cfg(target_os = "linux")]
fn check_libraries(out: &mut probe::Webview) {
    use krate_native_proto::libraries::RENDERER;
    let names: Vec<&str> = RENDERER.iter().map(|l| l.soname).collect();
    let (found, missing) = krate_native_platform::backend::libraries(&names);
    out.libraries = found;
    if !missing.is_empty() {
        let wanted = RENDERER
            .iter()
            .filter(|l| missing.iter().any(|m| m == l.soname));
        let packages: Vec<&str> = wanted.map(|l| l.deb).collect();
        out.ok = false;
        out.error = format!("cannot load {}", missing.join(", "));
        out.hint = format!("on Debian and Ubuntu: apt install {}", packages.join(" "));
    }
}

impl Backend for Renderer {
    fn name(&self) -> &'static str {
        NAME
    }

    fn probe(&self) -> probe::Info {
        let display = self.windows.first().map(|w| w.probe());
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut webview = probe::Webview {
            name: "Krate native renderer".into(),
            present: true,
            version: env!("CARGO_PKG_VERSION").into(),
            ok: true,
            ..probe::Webview::default()
        };
        #[cfg(target_os = "linux")]
        check_libraries(&mut webview);
        probe::Info {
            webview,
            display: display.unwrap_or_default(),
            ..probe::info()
        }
    }

    fn start(&self, options: Options) -> Result<Box<dyn EventLoop>> {
        mark("renderer");
        let chosen = &options.renderer;
        let system = self.window_system(&chosen.window)?;
        let logic = logic::App::load(&options.renderer);
        if chosen.logic.is_some() && logic.is_none() && cfg!(not(feature = "script")) {
            return Err(Error::Unsupported("the compiled logic of pages".into()));
        }
        // The first document needs them after the window is open.
        let library = logic.as_ref().and_then(|logic| logic.prepare());
        // One thread for both: each has a stack and a heap of its own.
        options.runtime.spawn_blocking(move || {
            if let Some(library) = library {
                library();
                mark("logic ready");
            }
            krate_doc::prepare();
            mark("fonts ready");
        });
        let ends = system.start(&options)?;
        mark("window system");
        let storage = storage::of_app(&options.app_id);
        let core = native::Renderer::start(ends.toolkit(), options, storage, logic)?;
        mark("event loop");
        Ok(Box::new(Running {
            handle: core.handle.clone(),
            ends,
        }))
    }
}

struct Running {
    handle: AppHandle,
    ends: Box<dyn Loop>,
}

impl EventLoop for Running {
    fn handle(&self) -> AppHandle {
        self.handle.clone()
    }

    fn run(self: Box<Self>) -> Result<()> {
        let ran = self.ends.run(std::rc::Rc::new(native::Events));
        native::Renderer::stop();
        ran
    }
}
