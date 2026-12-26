//! Loads an app directory and runs it in windows or in a browser.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http::{Method, StatusCode};
use krate_native_platform::backend::{Backend, Renderer, WEBVIEW};
use krate_native_platform::engine::DEFAULT_PORT;
use krate_native_platform::{
    App, Desktop, Event, Handler, Options, Request, Response, ResponseFuture, WindowOptions,
};
use krate_native_proto::manifest::{MANIFEST_FILE, Manifest, check_icon};
use krate_native_proto::permission::PermissionTable;
use krate_native_proto::route::RouteMatcher;
use tokio::runtime::Runtime;
use tokio::sync::Notify;

use crate::browser::Browser;
use crate::chrome;
use crate::control::{Control, read_commands};
use crate::devtools::{DevTools, HMR};
use crate::files::AppFiles;
use crate::hosts::Hosts;
use crate::inject::{self, inject};
use crate::memory;
use crate::query::Queries;
use crate::registry::{Registration, Registry};
use crate::reports::{self, Reports};
use crate::scheme::{self, Server, Upstream};
use crate::sdk::app::{self, AppArea, Capabilities};
use crate::sdk::badge::BadgeArea;
use crate::sdk::crash::CrashArea;
use crate::sdk::desk::Desk;
use crate::sdk::dirs::{AppDirs, AppInfo};
use crate::sdk::extension::ExtensionArea;
use crate::sdk::fs::Scope;
use crate::sdk::media::Media;
use crate::sdk::notify::{self, NotifyArea};
use crate::sdk::power::PowerArea;
use crate::sdk::remote::RemoteArea;
use crate::sdk::shortcut::ShortcutArea;
use crate::sdk::theme::ThemeArea;
use crate::sdk::tray::TrayArea;
use crate::sdk::updater::{self, UpdaterArea};
use crate::sdk::worker::Workers;
use crate::sdk::{self};
use crate::windows::Windows;
use crate::worker_host::WorkerHost;

/// The identity of a request whose webview the shell cannot place. Its scope
/// is empty, so it can use nothing.
const UNKNOWN_VIEW: &str = "?unknown-view";
const MAIN: &str = "main";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Window,
    /// Serves on this loopback address instead of opening a window.
    Browser(String),
}

pub struct RunOptions {
    pub files: AppFiles,
    pub mode: Mode,
    /// Developer tools, stacks in errors, and commands on stdin.
    pub dev: bool,
    /// The dev server that has the pages of the app.
    pub pages: Option<Upstream>,
    /// Receives the lines of the control protocol.
    pub out: Arc<dyn Fn(&str) + Send + Sync>,
    pub backends: Backends,
}

/// What can draw pages next to the webview of the system. They are linked into
/// the program.
pub type Backends = &'static [&'static dyn Backend];

/// The library of the compiled pages, and the hash to check it by when it was
/// unpacked from the program.
fn unpack_logic(m: &Manifest, o: &RunOptions, logic: &str) -> Option<(PathBuf, Option<String>)> {
    let cache = || Some(AppDirs::find(&m.app_id).ok()?.cache.join("logic"));
    o.files
        .logic_library(logic, cache)?
        .map_err(|e| {
            log(format_args!(
                "the compiled pages: {e}; they run on the engine"
            ))
        })
        .ok()
}

/// What draws the pages of this app. Never the webview in place of a backend
/// that is missing: the pages may be made for that one.
fn choose_backend(
    m: &Manifest,
    o: &RunOptions,
) -> Result<(Option<&'static dyn Backend>, Renderer), String> {
    let (name, window) = m.renderer_choice(|name| std::env::var(name).ok())?;
    let backend = o.backends.iter().copied().find(|b| b.name() == name);
    if backend.is_none() && name != WEBVIEW {
        return Err(format!(
            "the app asks for the renderer {name:?}, which is not in this krate-shell. Set native.renderer to {WEBVIEW:?} in krate.config.ts to show its pages in the webview of the system"
        ));
    }
    let compiled = o
        .files
        .read("logic.json")
        .ok()
        .and_then(|b| String::from_utf8(b).ok());
    let (library, library_sha256) = compiled
        .as_deref()
        .and_then(|c| unpack_logic(m, o, c))
        .unzip();
    let renderer = Renderer {
        name,
        window,
        logic: m.logic.clone(),
        app_dir: o.files.dir().to_owned(),
        compiled,
        library,
        library_sha256: library_sha256.flatten(),
        fallbacks: m
            .fallbacks
            .iter()
            .map(|f| (f.pattern.clone(), f.file.clone()))
            .collect(),
    };
    Ok((backend, renderer))
}

/// A loaded app.
pub(crate) struct Shell {
    pub manifest: Manifest,
    pub windows: Arc<Windows>,
    pub desk: Arc<Desk>,
    app: Arc<AppArea>,
    #[cfg_attr(not(windows), allow(dead_code))]
    notify: Arc<NotifyArea>,
    power: Arc<PowerArea>,
    theme: Arc<ThemeArea>,
    crash: Arc<CrashArea>,
    remote: Arc<RemoteArea>,
    updater: Arc<UpdaterArea>,
    workers: Arc<Workers<WorkerHost>>,
    extensions: Arc<ExtensionArea>,
    pub queries: Queries,
    pub dev: Option<Arc<DevTools>>,
    server: Arc<Server>,
    pages: Option<Upstream>,
    files: AppFiles,
    pub hosts: Arc<Hosts>,
    /// More elements for every page.
    scripts: String,
    /// The pages draw a title bar, which their style may tell elsewhere.
    own_bar: bool,
}

pub(crate) fn log(message: impl std::fmt::Display) {
    eprintln!("krate-shell: {message}");
}

impl Shell {
    fn load(o: &RunOptions) -> Result<Arc<Self>, String> {
        let table: Arc<PermissionTable> = Arc::default();
        let manifest = read_manifest(&o.files, &table)?;
        if !manifest.plugins.is_empty() {
            log("app.json has plugins, which this shell does not run");
        }
        if !o.files.has_dir(&manifest.assets) && o.pages.is_none() {
            return Err(format!(
                "assets directory {:?} not found in the app",
                manifest.assets
            ));
        }
        let permissions = manifest.permission_set(&table).map_err(|e| e.to_string())?;
        let nothing: [&str; 0] = [];
        permissions
            .scope(UNKNOWN_VIEW, &nothing)
            .map_err(|e| e.to_string())?;
        let windows = Windows::new(permissions.clone());
        let dev = o.dev.then(DevTools::new);

        let (sdk, areas) = sdk_areas(&manifest, &windows, o)?;
        let registry = Arc::new(Registry::new(permissions));
        registry
            .register("sdk", areas)
            .map_err(|e| format!("registering the SDK: {e}"))?;
        let mut options = scheme::Options::new(registry.clone());
        options.assets = Some(o.files.assets(&manifest.assets));
        options.fallbacks = RouteMatcher::new(
            manifest
                .fallbacks
                .iter()
                .map(|f| (f.pattern.as_str(), f.file.as_str())),
        )?;
        options.dev = o.dev;
        options.upstream = o.pages;
        let views = windows.clone();
        options.identify = Some(Box::new(move |r| identify(&views, r)));
        if let Some(dev) = dev.clone() {
            options.observe = Some(Box::new(move |e| dev.record(e)));
        }
        let chrome = manifest.window.chrome.as_ref();
        let own_bar = o.mode == Mode::Window && chrome.is_some_and(|c| c.needs_script());
        let hosts = Arc::new(Hosts::new(
            registry,
            o.files.clone(),
            sdk.cache.clone(),
            o.dev,
            sdk.crash.clone(),
        ));
        let Sdk {
            desk,
            app,
            notify,
            power,
            theme,
            crash,
            remote,
            updater,
            workers,
            extensions,
            cache: _,
        } = sdk;
        workers.run_with(WorkerHost {
            hosts: hosts.clone(),
            manifest: manifest.clone(),
        });
        Ok(Arc::new(Self {
            manifest,
            windows,
            desk,
            app,
            notify,
            power,
            theme,
            crash,
            remote,
            updater,
            workers,
            extensions,
            queries: Queries::default(),
            server: Server::new(options),
            hosts,
            files: o.files.clone(),
            own_bar,
            scripts: if o.dev {
                inject::DEV_ERRORS.into()
            } else {
                String::new()
            },
            dev,
            pages: o.pages,
        }))
    }

    /// Loads the TypeScript host code again. The manifest is read again too,
    /// because a build may have moved the bundle.
    pub async fn reload_js(&self) -> Result<(), String> {
        self.hosts.reload_js(&self.current_manifest()?).await
    }

    pub async fn restart_go(&self) -> Result<(), String> {
        self.hosts.restart_go(&self.current_manifest()?).await
    }

    pub async fn restart_rust(&self) -> Result<(), String> {
        self.hosts.restart_rust(&self.current_manifest()?).await
    }

    fn current_manifest(&self) -> Result<Manifest, String> {
        read_manifest(&self.files, self.windows.permissions().table())
    }
}

/// The parts of the SDK that the shell itself needs.
struct Sdk {
    cache: PathBuf,
    desk: Arc<Desk>,
    app: Arc<AppArea>,
    notify: Arc<NotifyArea>,
    power: Arc<PowerArea>,
    theme: Arc<ThemeArea>,
    crash: Arc<CrashArea>,
    remote: Arc<RemoteArea>,
    updater: Arc<UpdaterArea>,
    workers: Arc<Workers<WorkerHost>>,
    extensions: Arc<ExtensionArea>,
}

/// The SDK of this app. Registered before any host code, which can therefore
/// not take one of its ids.
fn sdk_areas(
    m: &Manifest,
    windows: &Arc<Windows>,
    o: &RunOptions,
) -> Result<(Sdk, Vec<Registration>), String> {
    let info = AppInfo {
        id: m.app_id.clone(),
        name: m.product_name.clone(),
        version: m.version.clone(),
    };
    let dirs = Arc::new(AppDirs::find(&info.id)?);
    let files = Scope::of_app(&dirs).map_err(|e| format!("the app's directories: {e}"))?;
    let decisions = dirs.data.join("permissions.json");
    let media = Media::new(&info.name, m.media.as_ref(), Some(decisions));
    let desk = Desk::new(windows.clone(), Arc::new(files), media);
    let mut areas = sdk::permission::area(windows.permissions().clone());
    areas.extend(sdk::os::area(&info, &dirs));
    areas.extend(sdk::login::area(&info));
    areas.extend(sdk::fs::area(&desk.files));
    #[cfg(feature = "sqlite")]
    {
        let db = sdk::db::Database::of_app(&dirs);
        areas.extend(sdk::db::area(&db));
        areas.extend(sdk::kv::area(&db));
    }
    areas.extend(sdk::window::area(&desk));
    areas.extend(sdk::chrome::area(&desk));
    areas.extend(sdk::dialog::area(&desk));
    areas.extend(sdk::cookies::area(&desk));
    areas.extend(sdk::downloads::area(&desk));
    areas.extend(sdk::page::area(&desk));
    areas.extend(sdk::media::area(&desk));
    areas.extend(sdk::screen::area(&desk));
    areas.extend(sdk::offscreen::area(&desk));
    areas.extend(sdk::menu::area(&desk));
    areas.extend(sdk::clipboard::area(&desk));
    let here = std::env::current_dir().unwrap_or_default();
    let launched = AppArea::new(desk.clone(), &app::launch_args(), &here);
    let updater = UpdaterArea::new(m.updater.as_ref(), &info, &dirs, &launched, o.dev);
    areas.extend(updater::area(&updater));
    let notify = NotifyArea::new(&info);
    areas.extend(notify::area(&notify));
    let tray = TrayArea::new(&info, &desk);
    areas.extend(sdk::tray::area(&tray));
    let badge = BadgeArea::new(&info.id, &desk);
    areas.extend(sdk::badge::area(&badge));
    let power = PowerArea::new(&info.id, &desk);
    areas.extend(sdk::power::area(&power));
    let theme = ThemeArea::new(&desk);
    areas.extend(sdk::theme::area(&theme));
    let crash = CrashArea::new(&desk, Reports::new(dirs.log.join("crashes"), &info));
    areas.extend(sdk::crash::area(&crash));
    let remote = RemoteArea::new(&desk);
    areas.extend(sdk::remote::area(&remote));
    let shortcuts = ShortcutArea::new(&desk);
    areas.extend(sdk::shortcut::area(&shortcuts));
    areas.extend(sdk::port::area(&desk.ports));
    let workers = Workers::new(&m.workers, &desk.ports);
    areas.extend(sdk::worker::area(&workers));
    areas.extend(sdk::automation::area(&desk, o.dev || m.debug));
    let extensions = ExtensionArea::new(&desk, o.files.dir(), &m.extensions);
    areas.extend(sdk::extension::area(&extensions));
    let mut has = Capabilities::default();
    has.add("notify", &notify, |a| async move {
        a.notifier.available().await
    });
    has.add("tray", &tray, |a| async move { a.available().await });
    has.add("power", &power, |a| async move { a.available() });
    has.add("theme", &theme, |a| async move { a.available() });
    has.add("badge", &badge, |a| async move { a.available().await });
    has.add(
        "shortcut",
        &shortcuts,
        |a| async move { a.available().await },
    );
    has.add(
        "extension",
        &extensions,
        |a| async move { a.available().await },
    );
    has.add("worker", &workers, |a| async move { a.declared() });
    has.add("updater", &updater, |a| async move { a.available() });
    areas.extend(app::area(&launched, has));
    let sdk = Sdk {
        cache: dirs.cache.clone(),
        desk,
        app: launched,
        notify,
        power,
        theme,
        crash,
        remote,
        updater,
        workers,
        extensions,
    };
    Ok((sdk, sdk::all(areas)))
}

fn read_manifest(files: &AppFiles, table: &Arc<PermissionTable>) -> Result<Manifest, String> {
    let path = files.dir().join(MANIFEST_FILE);
    let json = files
        .read(MANIFEST_FILE)
        .map_err(|e| format!("reading the app manifest {}: {e}", path.display()))?;
    Manifest::parse(&json, &path.display().to_string(), table)
}

/// The window or view a request came from. The page has no say in it.
fn identify(windows: &Windows, r: &Request) -> Option<Arc<str>> {
    let view = r.view?;
    Some(windows.id_of(view).unwrap_or_else(|| UNKNOWN_VIEW.into()))
}

impl Handler for Shell {
    fn compiled(&self, file: &str) -> Option<Vec<u8>> {
        self.files.read(file).ok()
    }

    fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
        Box::pin(async move {
            // The engine has no way here for a page of the web. This is for
            // the day it finds one.
            let view = identify(&self.windows, &r).and_then(|id| self.windows.find(&id));
            if view.is_some_and(|v| v.remote) {
                return Response::text(StatusCode::FORBIDDEN, "a page of the web has no app\n");
            }
            if let Some(dev) = &self.dev {
                if r.path() == memory::PATH {
                    return if r.method == Method::GET {
                        self.serve_memory().await
                    } else {
                        Response::wrong_method("GET")
                    };
                }
                if let Some(pages) = self.pages.filter(|_| r.path() == HMR) {
                    return pages.news(&r).await;
                }
                let window = identify(&self.windows, &r).filter(|w| **w != *UNKNOWN_VIEW);
                if let Some(answer) = self
                    .queries
                    .serve(&r)
                    .or_else(|| dev.serve(&r, window.as_deref()))
                {
                    return answer;
                }
            }
            if r.path() == chrome::PATH {
                return chrome::serve(&self.desk, &r).await;
            }
            let page = inject::is_page_request(&r);
            let method = r.method.clone();
            let response = self.server.clone().handle(r).await;
            if page {
                self.updater.page_served();
                inject(&method, response, &self.scripts, self.own_bar).await
            } else {
                response
            }
        })
    }
}

/// Runs an app until it quits. Must be called on the main thread.
pub fn run(o: RunOptions) -> Result<(), String> {
    // Known before an update can move the program.
    updater::program();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("krate-worker")
        .enable_all()
        .build()
        .map_err(|e| format!("starting the runtime: {e}"))?;
    let result = Shell::load(&o).and_then(|shell| {
        // Pages in the browser of the user need none.
        let shown = match o.mode {
            Mode::Window => Some(choose_backend(&shell.manifest, &o)?),
            Mode::Browser(_) => None,
        };
        #[cfg(windows)]
        if o.mode == Mode::Window && runtime.block_on(shell.notify.clicked(&shell.app)) {
            // The running copy has the click.
            return Ok(());
        }
        if shell.manifest.single_instance && o.mode == Mode::Window {
            match runtime.block_on(shell.app.single(&shell.manifest.app_id)) {
                Ok(true) => {}
                // The running copy has the launch and shows itself.
                Ok(false) => return Ok(()),
                Err(e) => log(format_args!("single instance: {e}; starting another copy")),
            }
        }
        // Before anything that a new version could break. A dev run has no
        // installed files.
        if !o.dev && shell.updater.boot().is_break() {
            return Ok(());
        }
        // An app without a place for its logs runs without reports.
        let _log = shell.crash.reports().watch_process().inspect_err(|e| {
            log(format_args!("crash reports are off: {e}"));
        });
        let started = runtime.block_on(async {
            shell.reload_js().await?;
            shell.restart_go().await?;
            shell.restart_rust().await
        });
        let ran = started.and_then(|()| {
            reports::guard(shell.crash.reports(), || match (&o.mode, shown) {
                (Mode::Browser(addr), _) => run_browser(&runtime, &shell, &o, addr),
                (Mode::Window, shown) => {
                    run_windows(&runtime, &shell, &o, shown.unwrap_or_default())
                }
            })
        });
        if ran.is_ok() {
            shell.updater.quits();
        }
        runtime.block_on(async {
            shell.workers.stop_all().await;
            shell.hosts.stop().await;
        });
        ran
    });
    // Blocking work that is still going on does not hold the exit up.
    runtime.shutdown_timeout(Duration::from_millis(200));
    result
}

/// Completes when the system asks the process to stop.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

fn announce(runtime: &tokio::runtime::Handle, control: Control, o_dev: bool) {
    control.reply("ready");
    if o_dev {
        // The end of stdin means that the process that drives us is gone.
        runtime.spawn(control.serve(read_commands(std::io::stdin())));
    }
}

fn run_browser(
    runtime: &Runtime,
    shell: &Arc<Shell>,
    o: &RunOptions,
    addr: &str,
) -> Result<(), String> {
    runtime.block_on(async {
        let browser = Browser::bind(addr).await?;
        (o.out)(&format!("url {}", browser.url));
        if shell.theme.available() {
            tokio::spawn(shell.theme.clone().follow());
        }
        shell.workers.autostart();
        let quit = Arc::new(Notify::new());
        let control = Control::new(shell.clone(), None, o.out.clone(), {
            let quit = quit.clone();
            move || quit.notify_one()
        });
        announce(&tokio::runtime::Handle::current(), control, o.dev);
        tokio::select! {
            () = browser.serve(shell.clone()) => {}
            () = quit.notified() => {}
            () = stop_signal() => {}
        }
        Ok(())
    })
}

/// Adds the parameter that tells a scoped window's page which window it is.
pub(crate) fn scoped_path(path: &str, id: &str) -> String {
    let (path, fragment) = match path.split_once('#') {
        Some((p, f)) => (p, format!("#{f}")),
        None => (path, String::new()),
    };
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}__krate_win={id}{fragment}")
}

fn open_main(shell: &Shell, desktop: &dyn Desktop) -> Result<(), String> {
    let spec = &shell.manifest.window;
    let claim = shell
        .windows
        .claim(MAIN)
        .ok_or("the main window is already open")?;
    let mut path = spec.path.clone();
    if let Some(list) = &spec.permissions {
        claim
            .scope("", Some(list))
            .map_err(|e| format!("window.permissions: {e}"))?;
        path = scoped_path(&path, MAIN);
    }
    let size = |n: i64| i32::try_from(n).unwrap_or(i32::MAX);
    let (window, view) = desktop
        .open_window(WindowOptions {
            title: spec.title.clone(),
            width: size(spec.width),
            height: size(spec.height),
            resizable: spec.is_resizable(),
            path,
            chrome: spec.chrome.clone().unwrap_or_default(),
            ..WindowOptions::default()
        })
        .map_err(|e| format!("opening the window: {e}"))?;
    // Requests of the page arrive on this thread, so none can come before
    // the view is registered.
    claim.open_window(window, view);
    Ok(())
}

/// The port for tools of developers, which a released app does not open.
fn remote_port(m: &Manifest, on: bool) -> Option<u16> {
    let wanted = m.automation.as_ref()?;
    if !on {
        log("app.json asks for automation, which runs only in a dev run or with native.debug");
        return None;
    }
    Some(match u16::try_from(wanted.port) {
        Ok(port) if port > 0 => port,
        _ => DEFAULT_PORT,
    })
}

/// The image of the app. One that is of no use stops no app.
fn icon(shell: &Shell) -> Option<Vec<u8>> {
    let name = &*shell.manifest.icon;
    if name.is_empty() {
        return None;
    }
    let read = shell.files.read(name).map_err(|e| format!("icon: {e}"));
    let read = read.and_then(|data| check_icon(name, &data).map(|()| data));
    read.map_err(log).ok()
}

fn run_windows(
    runtime: &Runtime,
    shell: &Arc<Shell>,
    o: &RunOptions,
    (backend, renderer): (Option<&dyn Backend>, Renderer),
) -> Result<(), String> {
    let m = &shell.manifest;
    let (desk, area) = (shell.desk.clone(), shell.app.clone());
    let (power, theme) = (shell.power.clone(), shell.theme.clone());
    let (crash, remote) = (shell.crash.clone(), shell.remote.clone());
    // Opt-in diagnostics for installed apps. Do not enable the dev server
    // or log page URLs, app data or the contents of the manifest.
    let trace =
        (std::env::var_os("KRATE_RENDERER_TRACE").as_deref() == Some("1".as_ref())).then(|| {
            match backend {
                Some(b) => format!("renderer={} window={}", b.name(), renderer.window),
                None => format!("renderer={WEBVIEW} window=system"),
            }
        });
    let options = Options {
        app_id: m.app_id.clone(),
        handler: shell.clone(),
        runtime: runtime.handle().clone(),
        choose_download: shell.desk.chooser(),
        decide_permission: shell.desk.permission_decider(),
        judge: shell.remote.judge(),
        on_event: Box::new(move |desktop, event| {
            match &event {
                Event::NavigationBlocked { url, .. } => {
                    log(format_args!("blocked navigation to {url:?}"));
                }
                Event::DisplaysChanged => desk.displays_changed(desktop),
                Event::Power(kind) => power.told(*kind),
                Event::ThemeChanged => theme.changed(),
                Event::Remote { view, event } => remote.told(*view, event),
                Event::ViewCrashed { view, reason } => crash.view_crashed(*view, reason),
                _ => {}
            }
            desk.event(&event);
            area.event(event);
        }),
        debug: o.dev || m.debug,
        memory: m.memory_profile(),
        features: m.webview_features(),
        remote_port: remote_port(m, o.dev || m.debug),
        extensions: !m.extensions.is_empty(),
        keep_alive: m.window.keep_alive,
        agent: m.mac.as_ref().is_some_and(|mac| mac.agent),
        icon: icon(shell),
        renderer,
    };
    let app = match backend {
        Some(backend) => App::with(backend, options),
        None => App::new(options),
    };
    let app = app.map_err(|e| e.to_string())?;
    if let Some(trace) = trace {
        log(trace);
    }
    let handle = app.handle();
    shell.desk.attach(handle.clone());
    runtime.spawn(shell.theme.clone().follow());
    {
        let _in_runtime = runtime.enter();
        shell.workers.autostart();
    }
    runtime.spawn({
        let handle = handle.clone();
        async move {
            stop_signal().await;
            handle.quit();
        }
    });
    let failed: Arc<Mutex<Option<String>>> = Arc::default();
    let control = Control::new(
        shell.clone(),
        Some(handle.clone()),
        o.out.clone(),
        move || {
            handle.quit();
        },
    );
    let (first, failure) = (shell.clone(), failed.clone());
    let (rt, dev) = (runtime.handle().clone(), o.dev);
    app.run(move |desktop| match open_main(&first, desktop) {
        Ok(()) => {
            if let Some(e) = desktop.endpoint() {
                log(format_args!("automation endpoint ({}): {}", e.kind, e.url));
            }
            let extensions = first.extensions.clone();
            rt.spawn(async move { extensions.load_all().await });
            announce(&rt, control, dev);
        }
        Err(e) => {
            *failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
            desktop.quit();
        }
    })
    .map_err(|e| e.to_string())?;
    let failure = failed.lock().unwrap_or_else(PoisonError::into_inner).take();
    failure.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scoped_window_learns_its_id_from_the_url() {
        assert_eq!(scoped_path("/", "main"), "/?__krate_win=main");
        assert_eq!(scoped_path("/a?x=1#top", "w2"), "/a?x=1&__krate_win=w2#top");
    }
}
