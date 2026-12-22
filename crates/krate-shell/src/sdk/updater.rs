//! Updates of the app: check, download, apply and start again.
//!
//! After an update the new version has to show that it starts, or the next
//! start brings the version before back. The shell does that for the app a few
//! seconds after its first page, unless the app wants to do it itself
//! (`native.updater.confirm` is `app`).

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::manifest::UpdaterSpec;
use krate_native_proto::wire::{Date, Payload};
use krate_native_update::boot::{self, Boot, BootConfig, DEFAULT_STARTS, DEFAULT_WITHIN, Guard};
use krate_native_update::install::Place;
use krate_native_update::{Config, Error, Phase, RollbackEvent, StateDir, Update, this_target};
use serde::Serialize;
use tokio::sync::{Mutex as Turn, mpsc};

use super::app::AppArea;
use super::dirs::{AppDirs, AppInfo};
use super::dist::Distribution;
use super::{Args, encode, func, stream};
use crate::registry::{Emitter, Registration};
use crate::shell::log;

/// The time between the first page and the confirmation, in milliseconds, for
/// tests.
const GRACE: &str = "KRATE_UPDATER_HEALTH_GRACE_MS";
/// Brings the files back and does not start them, for tests.
const NO_RELAUNCH: &str = "KRATE_UPDATER_ROLLBACK_NO_RELAUNCH";
/// Lets the feed be on this machine without TLS, for tests. Dev runs only.
const INSECURE: &str = "KRATE_UPDATER_ALLOW_HTTP";

const TELL_EVERY: Duration = Duration::from_millis(100);

/// The program as it was started. Once an update has moved it, the system
/// tells its new place.
pub fn program() -> &'static PathBuf {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let program = std::env::current_exe().unwrap_or_default();
        program.canonicalize().map_or(program, simple)
    })
}

/// Without the prefix that Windows puts before a canonical path.
fn simple(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) && !rest.starts_with("UNC\\") => rest.into(),
        _ => path,
    }
}

/// The AppImage this program runs from.
fn app_image() -> Option<PathBuf> {
    let image = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty());
    image.filter(|_| cfg!(target_os = "linux")).map(Into::into)
}

/// What to start to have the app again: the installed program, or the
/// AppImage it came from.
pub fn installed() -> PathBuf {
    app_image().unwrap_or_else(|| program().clone())
}

fn error(e: Error) -> HostError {
    let code = match &e {
        Error::BadSignature => "bad_signature",
        Error::NotDownloaded => "not_downloaded",
        Error::NotConfigured => "unsupported",
        Error::Canceled => return HostError::canceled(),
        Error::Failed(_) => "internal",
    };
    HostError::new(code, e.to_string())
}

pub struct UpdaterArea {
    spec: UpdaterSpec,
    /// Why there are no updates here.
    config: Result<Config, String>,
    app: Arc<AppArea>,
    /// The update the feed offered. Whoever works on it holds it.
    pending: Turn<Option<Update>>,
    guard: OnceLock<Guard>,
    served: AtomicBool,
}

impl UpdaterArea {
    pub fn new(
        spec: Option<&UpdaterSpec>,
        info: &AppInfo,
        dirs: &AppDirs,
        app: &Arc<AppArea>,
        dev: bool,
    ) -> Arc<Self> {
        let spec = spec.cloned().unwrap_or_default();
        Arc::new(Self {
            config: Self::configure(&spec, info, dirs, dev),
            spec,
            app: app.clone(),
            pending: Turn::default(),
            guard: OnceLock::new(),
            served: AtomicBool::new(false),
        })
    }

    fn configure(
        spec: &UpdaterSpec,
        info: &AppInfo,
        dirs: &AppDirs,
        dev: bool,
    ) -> Result<Config, String> {
        if spec.url.is_empty() || spec.public_key.is_empty() {
            return Err(Error::NotConfigured.to_string());
        }
        let program = program();
        let distribution = Distribution::find(program);
        if let Some(why) = distribution.updated_by() {
            return Err(format!("updates are not available here: {why}"));
        }
        let place = Place::of(program, app_image().as_deref(), std::env::consts::OS);
        let target = distribution.target;
        Ok(Config {
            url: spec.url.clone(),
            public_key: spec.public_key.clone(),
            app_id: info.id.clone(),
            version: info.version.clone(),
            target: if target.is_empty() {
                this_target()
            } else {
                target
            },
            channel: spec.channel.clone(),
            state: StateDir::new(dirs.data.join("updater")),
            cache: dirs.cache.clone(),
            program: program.clone(),
            place: place.map_err(|e| e.to_string())?,
            agent: crate::jshost::web::agent().clone(),
            insecure: dev && std::env::var_os(INSECURE).is_some_and(|v| v == "1"),
            log: Arc::new(|line| log(format_args!("updater: {line}"))),
        })
    }

    fn config(&self) -> HostResult<&Config> {
        self.config.as_ref().map_err(HostError::unsupported)
    }

    pub fn available(&self) -> bool {
        self.config.is_ok()
    }

    /// Runs before anything of the app does. `Break` when the version before
    /// was brought back and started, and this process has to end.
    pub fn boot(&self) -> ControlFlow<()> {
        let Ok(config) = &self.config else {
            return ControlFlow::Continue(());
        };
        let starts = u32::try_from(self.spec.max_starts).ok().filter(|n| *n > 0);
        let within = u64::try_from(self.spec.health_timeout).ok();
        let within = within.filter(|n| *n > 0).map(Duration::from_secs);
        let found = boot::boot(
            &BootConfig {
                state: &config.state,
                version: &config.version,
                place: &config.place,
                starts: starts.unwrap_or(DEFAULT_STARTS),
                within: within.unwrap_or(DEFAULT_WITHIN),
                log: &|line| (config.log)(line),
            },
            Date::now(),
        );
        match found {
            Ok(Boot::Watched(guard)) => drop(self.guard.set(guard)),
            Ok(Boot::Normal) => {
                let (state, place) = (config.state.clone(), config.place.clone());
                std::thread::spawn(move || boot::clean_up(&state, &place));
            }
            Ok(Boot::Busy) => {}
            Ok(Boot::RolledBack(_)) => {
                self.app.give_up_place();
                if std::env::var_os(NO_RELAUNCH).is_none_or(|v| v != "1")
                    && let Err(e) = boot::start(config.place.start(program()))
                {
                    log(format_args!("starting the version before: {e}"));
                }
                return ControlFlow::Break(());
            }
            Err(e) => log(format_args!("updater: {e}")),
        }
        ControlFlow::Continue(())
    }

    fn confirm(&self) -> HostResult<()> {
        self.guard
            .get()
            .map_or(Ok(()), |g| g.confirm())
            .map_err(error)
    }

    fn confirms_itself(&self) -> bool {
        self.spec.confirm == "app"
    }

    /// The first page was served. A crash right after it still counts.
    pub fn page_served(self: &Arc<Self>) {
        if self.guard.get().is_none()
            || self.confirms_itself()
            || self.served.swap(true, Ordering::Relaxed)
        {
            return;
        }
        let grace = std::env::var(GRACE).ok().and_then(|ms| ms.parse().ok());
        let grace = Duration::from_millis(grace.unwrap_or(3000));
        let area = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            if let Err(e) = area.confirm() {
                log(format_args!("updater: {}", e.message));
            }
        });
    }

    /// The app ends because it wants to, so it runs well.
    pub fn quits(&self) {
        if self.served.load(Ordering::Relaxed) {
            let _ = self.confirm();
        }
    }
}

/// Runs something of the updater on a thread that may wait.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> HostResult<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(done) => done.map_err(error),
        Err(e) => match e.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => Err(HostError::canceled()),
        },
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Offer<'a> {
    version: &'a str,
    notes: &'a str,
    pub_date: &'a str,
    size: u64,
    critical: bool,
    required: bool,
    delta: bool,
    download_size: u64,
}

#[derive(Serialize)]
struct Status {
    version: String,
    channel: String,
    unconfirmed: bool,
    rollback: Option<RollbackEvent>,
}

#[derive(Clone, Copy, Serialize)]
struct Progress {
    done: u64,
    total: u64,
}

fn none_pending() -> HostError {
    HostError::new("no_update", "no update is pending: call check first")
}

fn busy() -> HostError {
    HostError::new("busy", "a download is already running")
}

async fn check(area: Arc<UpdaterArea>, args: Args) -> HostResult<Payload> {
    args.done()?;
    let config = area.config()?.clone();
    let mut pending = area.pending.try_lock().map_err(|_| busy())?;
    let found = blocking(move || krate_native_update::check(&config, Date::now())).await?;
    *pending = found;
    encode(&pending.as_ref().map(|u| Offer {
        version: &u.version,
        notes: &u.notes,
        pub_date: &u.pub_date,
        size: u.size,
        critical: u.critical,
        required: u.required,
        delta: u.has_patch(),
        download_size: u.download_size(),
    }))
}

/// Works on the pending update on another thread. It stays pending, also when
/// nobody waits for the answer any more.
async fn work<T: Send + 'static>(
    area: Arc<UpdaterArea>,
    f: impl FnOnce(&mut Update) -> Result<T, Error> + Send + 'static,
) -> HostResult<T> {
    area.config()?;
    let turn = tokio::task::spawn_blocking(move || {
        let mut pending = area.pending.try_lock().map_err(|_| busy())?;
        let update = pending.as_mut().ok_or_else(none_pending)?;
        f(update).map_err(error)
    });
    match turn.await {
        Ok(done) => done,
        Err(e) => match e.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => Err(HostError::canceled()),
        },
    }
}

async fn download(area: Arc<UpdaterArea>, args: Args, out: Emitter) -> HostResult<()> {
    args.done()?;
    let (tx, mut told) = mpsc::channel::<Progress>(16);
    let mut last: Option<Instant> = None;
    let working = work(area, move |update| {
        update.download(&mut |done, total| {
            if done != total && last.is_some_and(|at| at.elapsed() < TELL_EVERY) {
                return !tx.is_closed();
            }
            last = Some(Instant::now());
            // The page is gone when nobody takes it.
            tx.blocking_send(Progress { done, total }).is_ok()
        })
    });
    let mut working = std::pin::pin!(working);
    loop {
        tokio::select! {
            biased;
            Some(progress) = told.recv() => out.send(encode(&progress)?).await?,
            done = &mut working => {
                while let Ok(progress) = told.try_recv() {
                    out.send(encode(&progress)?).await?;
                }
                return done;
            }
        }
    }
}

pub fn area(area: &Arc<UpdaterArea>) -> Vec<Registration> {
    macro_rules! on {
        ($id:literal, $f:expr) => {{
            let area = area.clone();
            func($id, move |_, args| $f(area.clone(), args))
        }};
    }
    type Area = Arc<UpdaterArea>;
    let downloads = area.clone();
    vec![
        on!("krate/updater.check", check),
        stream("krate/updater.download", move |_, args, out| {
            download(downloads.clone(), args, out)
        }),
        on!("krate/updater.apply", async |area: Area, args: Args| {
            args.done()?;
            work(area, |update| update.apply(Date::now())).await?;
            Ok(Payload::null())
        }),
        on!("krate/updater.relaunch", async |area: Area, args: Args| {
            args.done()?;
            area.app.start_again()?;
            tokio::spawn(async move {
                // The page gets its answer first.
                tokio::time::sleep(Duration::from_millis(150)).await;
                area.app.quit();
            });
            Ok(Payload::null())
        }),
        on!(
            "krate/updater.markHealthy",
            async |area: Area, args: Args| {
                args.done()?;
                blocking(move || area.guard.get().map_or(Ok(()), |g| g.confirm())).await?;
                Ok(Payload::null())
            }
        ),
        on!("krate/updater.status", async |area: Area, args: Args| {
            args.done()?;
            let config = area.config()?;
            let state = config.state.load();
            encode(&Status {
                version: config.version.clone(),
                channel: config.channel(),
                unconfirmed: state.phase == Phase::Pending && state.to == config.version,
                rollback: state.event,
            })
        }),
        on!(
            "krate/updater.ackRollback",
            async |area: Area, args: Args| {
                args.done()?;
                let state = area.config()?.state.clone();
                blocking(move || state.acknowledge()).await?;
                Ok(Payload::null())
            }
        ),
        on!(
            "krate/updater.setChannel",
            async |area: Area, mut args: Args| {
                let name: String = args.required("channel")?;
                args.done()?;
                let config = area.config()?;
                if !krate_native_update::is_channel(&name) {
                    return Err(HostError::bad_args(format!(
                        "setChannel: {name:?} is not the name of a channel"
                    )));
                }
                let mut pending = area.pending.try_lock().map_err(|_| busy())?;
                // It may not be on the new channel.
                *pending = None;
                let state = config.state.clone();
                blocking(move || state.set_channel(&name)).await?;
                Ok(Payload::null())
            }
        ),
    ]
}
