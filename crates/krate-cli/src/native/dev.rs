//! `krate native dev [dir]`: the app with the dev server of `krate dev` behind
//! its pages, in a window or, with `--browser`, at a loopback address.

use std::net::TcpListener;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use krate_dev::{ConfigSnapshot, DevOptions, Exit};
use krate_diag::console;
use krate_native::app::{Build, Develop, Lookup};
use krate_native::dev::debug::{self, Delve};
use krate_native::dev::inspect::Inspector;
use krate_native::dev::shell::{Launch, Shell, Told};
use krate_native::dev::{Dev, bundle};
use serde_json::Value;

use crate::cli::{
    C_BOLD, C_CYAN, C_GRAY, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, Project, VERSION, fail, report,
};
use crate::dev::{Pressed, changed};

/// The app directory of a dev run, below the root.
const OUT: &str = ".krate/native/dev";
const PAGES: &str = ".krate/native/dev-pages";
/// Where debuggers of Node look first.
const INSPECT: u16 = 9229;

/// What ends a run or starts it again.
#[derive(Default)]
struct Session {
    pressed: Arc<Pressed>,
    /// The window was closed.
    closed: tokio::sync::Notify,
    stopping: AtomicBool,
    shell: Mutex<Option<Arc<Shell>>>,
}

pub fn run(cli: &Cli) -> ExitCode {
    let flags = &cli.flags.native;
    let delve = match flags.debug_go.then(|| Delve::find(&flags.debug_addr)) {
        Some(Err(why)) => return fail("Error", why),
        found => found.and_then(Result::ok),
    };
    if !matches!(&*flags.debug_config, "" | "vscode") {
        let given = &flags.debug_config;
        return fail(
            "Error",
            format!("--debug-config knows vscode, not {given:?}"),
        );
    }
    let rt = tokio::runtime::Builder::new_multi_thread();
    let rt = match { rt }.enable_all().build() {
        Ok(rt) => rt,
        Err(e) => return fail("Error", e),
    };
    let session = Arc::new(Session::default());
    if flags.inspector {
        inspector(session.clone());
    }
    let mut first = true;
    let mut logs = None;
    let mut restarted = None;
    loop {
        let snapshot = ConfigSnapshot::capture(Path::new(cli.dir()));
        let project = cli.load();
        if logs.is_none()
            && let Ok(project) = &project
        {
            let files = (
                krate_dev::devlog::tee(&project.root),
                project.log("native dev"),
            );
            let direct = krate_dev::devlog::direct();
            let lines = console::redirect(|stream, text| {
                krate_dev::devlog::mirror(text);
                console::raw(stream, text);
            });
            logs = Some((lines, direct, files));
        }
        let made = project.and_then(|p| prepare(cli, &p, delve.as_ref()).map(|dev| (p, dev)));
        let (project, (mut options, dev)) = match made {
            Ok(made) => made,
            Err(code) if first => return code,
            // A broken edit of the config or the host code: the next one may
            // repair it.
            Err(_) => {
                krate_diag::errln!("  waiting for a change...");
                if rt.block_on(changed(&snapshot, Path::new(cli.dir()))) {
                    continue;
                }
                return ExitCode::SUCCESS;
            }
        };
        // The config says which shell the app needs, and may say another now.
        let lookup = Lookup::for_app(&flags.shell, &project.config);
        let program = match lookup.find(&Default::default()) {
            Ok(program) => program,
            Err(why) => return fail("Error", why),
        };
        options.snapshot = snapshot;
        options.restarted = restarted.take();
        let invocation = cli.invocation();
        options.check_config = Some(Arc::new(move || {
            krate_config::cli::load_command(&invocation).map(|_| ())
        }));
        let browser = flags
            .browser
            .then(|| format!("127.0.0.1:{}", cli.flags.port.unwrap_or(0)));
        let env = delve.as_ref().map(Delve::env).unwrap_or_default();
        let (started, own, program) = (Instant::now(), session.clone(), program);
        let product = dev.manifest().product_name;
        // A Mac knows an app by the bundle it runs in.
        let program = if cfg!(target_os = "macos") && browser.is_none() {
            let dir = project.root.join(".krate/native/bundle");
            let made = bundle::prepare(&dir, &program, &dev.manifest().app_id, &product);
            made.unwrap_or_else(|e| {
                krate_diag::errln!("{C_YELLOW}  ! no bundle for the dev run: {e}{C_RESET}");
                program
            })
        } else {
            program
        };
        options.on_ready = Some(Box::new(move |server, site| {
            let launch = Launch {
                browser,
                pages: Some(format!("http://{}", server.addr)),
                env,
            };
            let hub = site.inner().hub.clone();
            let log = move |line: &str| {
                hub.log("host", &format!("  {C_GRAY}{line}{C_RESET}"), true);
            };
            let (tell, told) = channel();
            match Shell::start(&program, &dev.app(), &launch, tell, log) {
                Ok(shell) => {
                    let shell = Arc::new(shell);
                    dev.attach(shell.clone());
                    *own.shell.lock().unwrap_or_else(PoisonError::into_inner) = Some(shell);
                    std::thread::spawn(move || own.follow(&told, &product, started, first));
                }
                Err(e) => {
                    krate_diag::errln!("{C_RED}Error:{C_RESET} starting the shell: {e}");
                    own.stopping.store(true, Ordering::SeqCst);
                    own.closed.notify_one();
                }
            }
        }));
        let done = rt.block_on(krate_dev::run(options, session.ended()));
        let shell = session
            .shell
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(shell) = shell {
            shell.quit();
        }
        drop(project);
        match done {
            Ok(Exit::Stopped) if session.stopping.load(Ordering::SeqCst) => {
                return ExitCode::SUCCESS;
            }
            Ok(Exit::Stopped) => restarted = Some(("the app".into(), Instant::now())),
            Ok(Exit::Restart(name)) => restarted = Some((name, Instant::now())),
            Err(e) => return fail("Error", e),
        }
        first = false;
    }
}

/// Reads the commands of the inspector for as long as the run lasts.
fn inspector(session: Arc<Session>) {
    krate_diag::outln!("  {C_GRAY}inspector: type help{C_RESET}");
    std::thread::spawn(move || {
        let mut inspector = Inspector::default();
        for line in std::io::stdin().lines().map_while(Result::ok) {
            // The lock is not held while the page answers.
            let shell = session
                .shell
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let said = match shell {
                Some(shell) => inspector.run(&line, &shell),
                None => "the app is not running yet".into(),
            };
            if !said.is_empty() {
                krate_diag::outln!("{said}");
            }
        }
    });
}

/// Builds the app directory and says how the dev server has to run.
fn prepare(
    cli: &Cli,
    project: &Project,
    delve: Option<&Delve>,
) -> Result<(DevOptions, Arc<Dev>), ExitCode> {
    let flags = &cli.flags.native;
    let mut builder = project.builder();
    builder.dev_mode = true;
    let root = builder.root.clone();
    let inspect = if flags.debug_host {
        free_ports(INSPECT, 4)
    } else {
        Vec::new()
    };
    let build = Build {
        verbose: cli.flags.verbose,
        develop: Some(Develop {
            inspect,
            debug_go: delve.is_some(),
        }),
        ..Build::new(&root, OUT)
    };
    let made = {
        let _progress = crate::display::start(project.simple);
        Dev::start(&mut builder, build)
    };
    let (dev, notes, warnings) = made.map_err(|errors| {
        report(&root, &errors);
        ExitCode::FAILURE
    })?;
    report(&root, &warnings);
    for note in notes {
        krate_diag::outln!("  {C_YELLOW}! {note}{C_RESET}");
    }
    let mut configurations = delve.and_then(|d| tell_delve(&dev, d));
    if flags.debug_host {
        configurations
            .get_or_insert_default()
            .extend(tell_inspectors(&dev));
    }
    if let Some(all) = configurations.filter(|_| flags.debug_config == "vscode") {
        write_vscode(&root, &all);
    }
    let dev = Arc::new(dev);
    let mut options = DevOptions::new(root.clone(), builder.config.clone());
    options.native = Some(krate_dev::Native {
        overlays: dev.overlays.clone(),
        host: dev.clone(),
    });
    options.host = "127.0.0.1".into();
    options.out_dir = Some(krate_diag::paths::native(root.join(PAGES)));
    options.eager = cli.flags.eager;
    options.warm = cli.flags.warm;
    options.verbose = cli.flags.verbose;
    options.env_mode = Some(cli.flags.mode.clone());
    Ok((options, dev))
}

/// Free ports in a row, for debuggers.
fn free_ports(from: u16, count: usize) -> Vec<String> {
    let free = (from..from + 100).filter(|p| TcpListener::bind(("127.0.0.1", *p)).is_ok());
    free.take(count).map(|p| format!("127.0.0.1:{p}")).collect()
}

/// Says how to debug the Go host, and gives the configuration for VS Code.
fn tell_delve(dev: &Dev, delve: &Delve) -> Option<Vec<Value>> {
    if dev.manifest().go_host.is_none() {
        krate_diag::outln!(
            "  {C_YELLOW}! --debug-go: this app has no Go host code, so there is nothing to debug{C_RESET}"
        );
        return None;
    }
    let at = delve.address;
    if delve.moved {
        krate_diag::outln!(
            "  {C_YELLOW}! {} is in use; Delve listens on {at} instead{C_RESET}",
            debug::DEFAULT
        );
    }
    krate_diag::outln!("{C_BOLD}{C_CYAN}  Debugging the Go host: Delve listens on {at}{C_RESET}");
    for line in [
        "The app runs at once: attach a debugger any time.".to_owned(),
        "After a Go edit the host restarts: attach again (breakpoints are not kept).".to_owned(),
        format!(
            "dlv connect {at}   |   VS Code: Krate: attach to the Go host   |   GoLand: Go Remote"
        ),
    ] {
        krate_diag::outln!("  {C_GRAY}{line}{C_RESET}");
    }
    Some(vec![delve.vscode()])
}

fn write_vscode(root: &Path, configurations: &[Value]) {
    match debug::write_vscode(root, configurations) {
        Ok(true) => krate_diag::outln!("  {C_GRAY}wrote .vscode/launch.json{C_RESET}"),
        Ok(false) => {
            krate_diag::outln!(
                "  {C_YELLOW}! .vscode/launch.json has comments, so it was left alone; add this to its configurations:{C_RESET}"
            );
            for c in configurations {
                krate_diag::outln!("{}", serde_json::to_string_pretty(c).unwrap_or_default());
            }
        }
        Err(e) => krate_diag::outln!("  {C_YELLOW}! writing .vscode/launch.json: {e}{C_RESET}"),
    }
}

/// Says where the host children can be debugged, and gives the configurations
/// for VS Code.
fn tell_inspectors(dev: &Dev) -> Vec<Value> {
    let mut configurations = Vec::new();
    let children = dev.manifest().host_children;
    if children.is_empty() {
        krate_diag::outln!(
            "  {C_YELLOW}! --debug-host: no host code of this app runs on Node, Bun or Deno; the shell's own engine has no debugger{C_RESET}"
        );
    }
    for child in children {
        let at = child
            .command
            .iter()
            .find_map(|word| word.strip_prefix("--inspect="));
        krate_diag::outln!(
            "{C_BOLD}{C_CYAN}  Inspecting the {} host: --inspect on {}{C_RESET}",
            child.runtime,
            at.unwrap_or("no free port")
        );
        // The debugger of Bun is a page of its own.
        let at = at.and_then(|a| a.parse().ok());
        if let Some(at) = at.filter(|_| child.runtime != "bun") {
            configurations.push(debug::vscode_child(&child.runtime, at));
        }
    }
    configurations
}

impl Session {
    /// Resolves when the run has to end: at Ctrl+C, `q`, `r`, or with the
    /// window.
    async fn ended(self: &Arc<Self>) {
        tokio::select! {
            _ = krate_serve::shutdown_signal() => {
                self.stopping.store(true, Ordering::SeqCst);
                krate_diag::outln!("\n  Shutting down (press Ctrl+C again to force)...");
                tokio::spawn(async {
                    krate_serve::shutdown_signal().await;
                    krate_diag::errln!("  Forced exit.");
                    crate::display::exit(130);
                });
            }
            () = self.pressed.quit.notified() => self.stopping.store(true, Ordering::SeqCst),
            () = self.closed.notified() => self.stopping.store(true, Ordering::SeqCst),
            () = self.pressed.restart.notified() => {}
        }
    }

    /// Follows what the shell says until it is gone.
    fn follow(&self, told: &Receiver<Told>, product: &str, started: Instant, first: bool) {
        let mut url = String::new();
        for event in told {
            match event {
                Told::Url(at) => url = at,
                Told::Ready if first => {
                    let keys = Pressed::listen(&self.pressed);
                    let took = krate_dev::feed::time(started.elapsed());
                    krate_diag::outln!(
                        "\n  {C_BOLD}{C_GREEN}Krate Native{C_RESET} {VERSION}  {C_GRAY}{product}, ready in {took}{C_RESET}"
                    );
                    if url.is_empty() {
                        krate_diag::outln!("  Close the window or press Ctrl+C to stop.");
                    } else {
                        krate_diag::outln!("  Local  {C_CYAN}{url}{C_RESET}");
                        self.pressed.url.lock().expect("url").clone_from(&url);
                    }
                    if keys {
                        krate_diag::outln!("{}", krate_dev::feed::keys_line());
                    }
                }
                Told::Ready => {}
                Told::Gone => break,
            }
        }
        let shell = self.shell.lock().unwrap_or_else(PoisonError::into_inner);
        // A restart has taken it before it ends it.
        if shell.is_some() {
            self.closed.notify_one();
        }
    }
}
