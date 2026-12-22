//! The app itself: quitting, starting again, a second launch, and the files
//! and links it is opened with.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};

use krate_native_platform::clipboard::local_paths;
use krate_native_platform::{Event, WindowCommand};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Serialize;

use super::desk::Desk;
use super::extension::ExtensionArea;
use super::instance::{self, Instance, Launch};
use super::notify::NotifyArea;
use super::shortcut::ShortcutArea;
use super::topic::Topic;
use super::tray::TrayArea;
use super::{encode, func};
use crate::registry::Registration;
use crate::shell::log;

const MAX_OPENED: usize = 4096;

/// How the app came to open files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    SecondInstance,
    /// The running app was asked to, as macOS does.
    System,
}

#[derive(Serialize)]
struct Opened<'a> {
    paths: &'a [String],
    /// The place of the first one in the list of all, so that a page can
    /// tell what it has seen.
    index: usize,
    source: Source,
}

#[derive(Serialize)]
struct Second<'a> {
    args: &'a [String],
    dir: &'a str,
    urls: Vec<&'a str>,
}

pub struct AppArea {
    desk: Arc<Desk>,
    /// Every file the app was opened with, in order.
    opened: Mutex<Vec<String>>,
    launches: Arc<Topic>,
    files: Arc<Topic>,
    instance: Mutex<Option<Instance>>,
}

/// Arguments that are links, such as `myapp://task/7`.
fn links(args: &[String]) -> Vec<&str> {
    let is_link = |a: &&str| a.find("://").is_some_and(|i| i > 0);
    args.iter().map(String::as_str).filter(is_link).collect()
}

/// The file an argument names, if it can name one.
fn path_of(arg: &str, dir: &Path) -> Option<PathBuf> {
    if arg.is_empty() || arg.starts_with('-') {
        return None;
    }
    if arg
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("file://"))
    {
        return local_paths(arg).pop();
    }
    if let Some((scheme, _)) = arg.split_once("://")
        && !scheme.is_empty()
        && !scheme.contains(['/', '\\'])
    {
        return None;
    }
    std::path::absolute(dir.join(arg)).ok()
}

/// The files among arguments, each once. `dir` is what relative ones are
/// about.
fn files_in(args: &[String], dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in args.iter().filter_map(|a| path_of(a, dir)) {
        let name = path.to_string_lossy().into_owned();
        if path.is_file() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The command line without the name of the program.
pub fn launch_args() -> Vec<String> {
    let args = std::env::args_os().skip(1);
    args.map(|a| a.to_string_lossy().into_owned()).collect()
}

impl AppArea {
    pub fn new(desk: Arc<Desk>, args: &[String], dir: &Path) -> Arc<Self> {
        let opened = files_in(args, dir);
        for path in &opened {
            // Whoever opens a file with the app hands it over, as in a dialog.
            desk.granted(Path::new(path));
        }
        Arc::new(Self {
            desk,
            opened: Mutex::new(opened),
            launches: Topic::new(),
            files: Topic::new(),
            instance: Mutex::default(),
        })
    }

    /// Takes files the running app is asked to open.
    pub fn open(&self, source: Source, mut paths: Vec<String>) {
        let index = {
            let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
            paths.truncate(MAX_OPENED.saturating_sub(opened.len()));
            let index = opened.len();
            opened.extend(paths.iter().cloned());
            index
        };
        if paths.is_empty() {
            return;
        }
        for path in &paths {
            self.desk.granted(Path::new(path));
        }
        self.files.publish(&Opened {
            paths: &paths,
            index,
            source,
        });
    }

    /// Another copy of the app was started and has handed over its command
    /// line.
    fn launched(&self, launch: &Launch) {
        self.open(
            Source::SecondInstance,
            files_in(&launch.args, Path::new(&launch.dir)),
        );
        self.launches.publish(&Second {
            args: &launch.args,
            dir: &launch.dir,
            urls: links(&launch.args),
        });
        self.raise();
    }

    /// What the system asks of the running app.
    pub fn event(&self, event: Event) {
        match event {
            Event::Opened { files, urls } => {
                let files = files.iter().map(|f| f.to_string_lossy().into_owned());
                self.open(Source::System, files.collect());
                if !urls.is_empty() {
                    self.launches.publish(&Second {
                        args: &urls,
                        dir: "",
                        urls: urls.iter().map(String::as_str).collect(),
                    });
                }
                self.raise();
            }
            Event::Reopened => self.raise(),
            _ => {}
        }
    }

    /// Brings the main window to the front, also one without webviews.
    pub(crate) fn raise(&self) {
        let (Ok(app), Ok(main)) = (self.desk.app(), self.desk.window("")) else {
            return;
        };
        app.post(move |d| {
            for command in [WindowCommand::Show, WindowCommand::Focus] {
                if let Err(e) = d.control(main.on, command) {
                    log(format_args!("showing the main window: {e}"));
                }
            }
        });
    }

    /// Whether this process is the first copy of the app. A later one has
    /// handed its command line over when this returns `false`.
    pub async fn single(self: &Arc<Self>, app_id: &str) -> std::io::Result<bool> {
        let launch = Launch {
            args: launch_args(),
            dir: std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        };
        // Weak: the area owns the instance.
        let area = Arc::downgrade(self);
        let on_launch = Arc::new(move |launch: Launch| {
            if let Some(area) = area.upgrade() {
                area.launched(&launch);
            }
        });
        let instance = instance::acquire(None, app_id, &launch, on_launch).await?;
        let first = instance.is_some();
        *self.held() = instance;
        Ok(first)
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Option<Instance>> {
        self.instance.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn relaunch(&self) -> HostResult<()> {
        let app = self.desk.app()?;
        let failed = |e: std::io::Error| HostError::internal(format!("starting again: {e}"));
        let program = std::env::current_exe().map_err(failed)?;
        // Given up first, or the new process would hand its launch to this
        // one, which is about to end.
        drop(self.held().take());
        std::process::Command::new(program)
            .args(std::env::args_os().skip(1))
            .stdin(Stdio::null())
            .spawn()
            .map_err(failed)?;
        app.quit();
        Ok(())
    }
}

/// Whether the shell can do something on this system.
fn supports(desk: &Desk, capability: &str) -> bool {
    // Browser mode has no windows of its own.
    let native = desk.app().is_ok();
    let wayland = cfg!(target_os = "linux")
        && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    match capability {
        "window" | "port" => true,
        // A Wayland compositor decides these by itself.
        "window:alwaysOnTop" | "window:position" => native && !wayland,
        "window:fullscreen" | "window:frameless" | "window:release" | "dialog" | "menu"
        | "clipboard" | "clipboard:image" | "clipboard:files" | "clipboard:html"
        | "clipboard:rtf" | "clipboard:formats" | "cookies" | "downloads" | "page" | "media"
        | "offscreen" | "automation" => native,
        _ => false,
    }
}

/// `more` are capabilities that this app has, on whatever system.
pub fn area(
    app: &Arc<AppArea>,
    notify: &Arc<NotifyArea>,
    tray: &Arc<TrayArea>,
    shortcuts: &Arc<ShortcutArea>,
    extensions: &Arc<ExtensionArea>,
    more: Vec<&'static str>,
) -> Vec<Registration> {
    let (notify, tray, shortcuts) = (notify.clone(), tray.clone(), shortcuts.clone());
    let (more, extensions): (Arc<[&str]>, _) = (more.into(), extensions.clone());
    let (quit, relaunch, single, desk, opened) = (
        app.desk.clone(),
        app.clone(),
        app.clone(),
        app.desk.clone(),
        app.clone(),
    );
    vec![
        app.launches.stream("krate/app.events"),
        app.files.stream("krate/app.openFileEvents"),
        func("krate/app.quit", move |_, args| {
            let desk = quit.clone();
            async move {
                args.done()?;
                desk.app()?.quit();
                Ok(Payload::null())
            }
        }),
        func("krate/app.relaunch", move |_, args| {
            let app = relaunch.clone();
            async move {
                args.done()?;
                app.relaunch()?;
                Ok(Payload::null())
            }
        }),
        func("krate/app.supports", move |_, mut args| {
            let (desk, notify, tray) = (desk.clone(), notify.clone(), tray.clone());
            let (shortcuts, more) = (shortcuts.clone(), more.clone());
            let extensions = extensions.clone();
            async move {
                let capability: String = args.required("capability")?;
                args.done()?;
                if capability == "os.secrets" {
                    return encode(&krate_native_platform::secrets::available().await);
                }
                if capability == "shortcut" {
                    return encode(&shortcuts.keys.available(desk.app().ok()).await);
                }
                if capability == "tray" {
                    return encode(&tray.icon.available(desk.app().ok()).await);
                }
                if capability == "notify" {
                    return encode(&notify.notifier.available().await);
                }
                if capability == "extension" {
                    return encode(&extensions.available().await);
                }
                if capability.starts_with("chrome") {
                    return encode(&super::chrome::supports(&desk, &capability).await);
                }
                encode(&(more.contains(&&*capability) || supports(&desk, &capability)))
            }
        }),
        // Host code only: they are not in the table of ids.
        func("krate/app.launchArgs", |_, args| async move {
            args.done()?;
            let launch = launch_args();
            // A launcher puts this before arguments that look like flags of
            // the shell.
            let own = launch.strip_prefix(&["--".to_owned()]);
            encode(own.unwrap_or(&launch))
        }),
        func("krate/app.singleInstance", move |_, mut args| {
            let app = single.clone();
            async move {
                let id: String = args.required("appId")?;
                let _: Vec<String> = args.optional("args")?.unwrap_or_default();
                args.done()?;
                if app.held().is_some() {
                    return encode(&true);
                }
                let first = app.single(&id).await;
                encode(&first.map_err(|e| HostError::internal(format!("app: {e}")))?)
            }
        }),
        func("krate/app.openedFiles", move |_, args| {
            let app = opened.clone();
            async move {
                args.done()?;
                let list = app.opened.lock().unwrap_or_else(PoisonError::into_inner);
                encode(&*list)
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn files_are_told_from_flags_links_and_folders() {
        let dir = tempfile::tempdir().expect("a directory");
        let file = dir.path().join("a b\u{e9}.txt");
        std::fs::write(&file, "x").expect("a file");
        let uri = krate_native_platform::clipboard::file_uri(&file);
        let args = strings(&[
            "--dev",
            "",
            ".",
            "missing.txt",
            "a b\u{e9}.txt",
            &uri,
            &file.to_string_lossy(),
            "myapp://task/7",
            "https://example.com/a.txt",
        ]);
        assert_eq!(files_in(&args, dir.path()), [file.to_string_lossy()]);
        assert_eq!(
            links(&args),
            [&uri, "myapp://task/7", "https://example.com/a.txt"]
        );
        assert_eq!(links(&strings(&["://x", "a:b"])), [""; 0]);
    }
}
