//! The first start of a new version.
//!
//! An installed update waits until the version has shown that it starts. When
//! it crashes, ends early or says nothing for too long, the next start brings
//! the version before back.

use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;

use krate_native_proto::wire::Date;

use crate::Result;
use crate::install::{Place, rename};
use crate::state::{InstallLock, Phase, RollbackEvent, State, StateDir};

pub const DEFAULT_STARTS: u32 = 1;
pub const DEFAULT_WITHIN: Duration = Duration::from_secs(60);

pub struct BootConfig<'a> {
    pub state: &'a StateDir,
    /// The one that runs.
    pub version: &'a str,
    pub place: &'a Place,
    /// How many starts a new version has.
    pub starts: u32,
    /// How long one may take.
    pub within: Duration,
    pub log: &'a dyn Fn(&str),
}

#[derive(Debug)]
pub enum Boot {
    /// Nothing waits.
    Normal,
    /// The version has to show that it starts.
    Watched(Guard),
    /// Another copy of the app is doing that right now.
    Busy,
    /// The version before is back, and has to be started.
    RolledBack(RollbackEvent),
}

/// What to do with a saved state.
#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// It is about files that are not here any more.
    Forget,
    Watch,
    Undo(String),
}

fn decide(state: &State, c: &BootConfig) -> Step {
    if state.phase != Phase::Pending {
        return Step::Nothing;
    }
    // Somebody else replaced the app, or wrote the file.
    let ours = state.prev.as_ref().is_some_and(|p| c.place.is_of(p));
    if state.to != c.version || !ours {
        return Step::Forget;
    }
    if !state.unhealthy.is_empty() {
        return Step::Undo(state.unhealthy.clone());
    }
    if state.starts >= c.starts.max(1) {
        return Step::Undo(format!(
            "version {} started {} time(s) without confirming a healthy start (it crashed or exited first)",
            state.to, state.starts
        ));
    }
    Step::Watch
}

/// Has to run early in every start, before anything that a new version might
/// break.
pub fn boot(c: &BootConfig, now: Date) -> Result<Boot> {
    if decide(&c.state.load(), c) == Step::Nothing {
        return Ok(Boot::Normal);
    }
    // A second copy that starts while the first one still shows that it runs
    // must not take that for a crash. The lock ends with its process.
    let Some(lock) = c.state.lock()? else {
        return Ok(Boot::Busy);
    };
    // Once more, now that nobody changes it.
    let state = c.state.load();
    match decide(&state, c) {
        Step::Nothing => Ok(Boot::Normal),
        Step::Forget => {
            (c.log)("the record of an update is not about this app, and is ignored");
            c.state.change(State::settle)?;
            Ok(Boot::Normal)
        }
        Step::Watch => {
            c.state.change(|s| s.starts += 1)?;
            Ok(Boot::Watched(Guard::new(c, lock)))
        }
        Step::Undo(reason) => {
            let previous = state.prev.unwrap_or_default();
            let undone = c.place.restore(&previous, &rename);
            let mut event = RollbackEvent {
                failed: state.to.clone(),
                restored: state.from,
                reason,
                at: now.to_string(),
            };
            if let Err(e) = &undone {
                event.reason.push_str(&format!("; {e}"));
            }
            let kept = c.state.change(|s| {
                s.settle();
                if !s.failed.contains(&state.to) {
                    s.failed.push(state.to.clone());
                }
                s.event = Some(event.clone());
                if undone.is_ok() {
                    s.phase = Phase::RolledBack;
                }
            });
            undone?;
            (c.log)(&format!(
                "version {} was undone, {} is back: {}",
                event.failed, event.restored, event.reason
            ));
            if let Err(e) = kept {
                (c.log)(&e.to_string());
            }
            Ok(Boot::RolledBack(event))
        }
    }
}

/// Waits for a version to show that it starts.
#[derive(Debug)]
pub struct Guard {
    state: StateDir,
    version: String,
    /// Ends the wait, once.
    done: Mutex<Option<(SyncSender<()>, InstallLock)>>,
}

impl Guard {
    fn new(c: &BootConfig, lock: InstallLock) -> Self {
        let (done, wait) = sync_channel(1);
        let (state, version, within) = (c.state.clone(), c.version.to_owned(), c.within);
        std::thread::spawn(move || {
            // The sender goes away with the process or the guard.
            if wait.recv_timeout(within) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            let late = state.change(|s| {
                if s.phase == Phase::Pending && s.to == version {
                    s.unhealthy = format!(
                        "version {version} did not confirm a healthy start within {} s",
                        within.as_secs_f64()
                    );
                }
            });
            // Then the number of starts has to do.
            let _ = late;
        });
        Self {
            state: c.state.clone(),
            version: c.version.to_owned(),
            done: Mutex::new(Some((done, lock))),
        }
    }

    /// The version runs. The files before it are removed.
    pub fn confirm(&self) -> Result<()> {
        // The lock is given up at the end of this.
        let done = self.done.lock().map_or(None, |mut d| d.take());
        if let Some((done, _)) = &done {
            let _ = done.try_send(());
        }
        let previous = self.state.change(|s| {
            let ours = s.phase == Phase::Pending && s.to == self.version;
            let previous = s.prev.clone().filter(|_| ours);
            if ours {
                s.settle();
            }
            previous
        })?;
        if let Some(previous) = previous {
            previous.discard();
        }
        Ok(())
    }
}

/// Removes what earlier updates left, unless a copy of the app is installing
/// one or waits to show that it starts.
pub fn clean_up(state: &StateDir, place: &Place) {
    if let Ok(Some(_lock)) = state.lock()
        && state.load().phase != Phase::Pending
    {
        place.clean_up();
    }
}

/// Starts the app again, with the arguments of this process, so that it goes
/// on when this one ends.
pub fn start(program: &Path) -> std::io::Result<()> {
    let mut command = std::process::Command::new(program);
    command
        .args(std::env::args_os().skip(1))
        .stdin(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        const DETACHED: u32 = 0x8;
        const OWN_GROUP: u32 = 0x200;
        std::os::windows::process::CommandExt::creation_flags(&mut command, DETACHED | OWN_GROUP);
    }
    let mut child = command.spawn()?;
    // Collected in case this process stays.
    std::thread::spawn(move || child.wait());
    Ok(())
}
