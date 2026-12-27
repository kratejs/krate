use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::install::Previous;
use crate::rollout::is_channel;
use crate::sign::hex;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    #[serde(rename = "")]
    Idle,
    /// An update was installed and has not shown yet that it starts.
    Pending,
    /// It did not, and the version before runs again. The app has not said
    /// that it knows.
    RolledBack,
}

/// An update that was undone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackEvent {
    pub failed: String,
    pub restored: String,
    pub reason: String,
    pub at: String,
}

/// What is known between runs, as `state.json`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub phase: Phase,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub to: String,
    /// The starts of `to` that said nothing.
    pub starts: u32,
    /// Why a start that ran for a while still counts as failed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unhealthy: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub applied_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev: Option<Previous>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<RollbackEvent>,
    /// Versions that were undone, which are not offered again.
    #[serde(deserialize_with = "or_none", skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// The channel the user chose.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub channel: String,
}

/// Go writes an empty list as null.
fn or_none<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

impl State {
    pub(crate) fn settle(&mut self) {
        *self = Self {
            event: self.event.take(),
            failed: std::mem::take(&mut self.failed),
            channel: std::mem::take(&mut self.channel),
            ..Self::default()
        };
    }
}

/// Where the state of an install is, in the data directory of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDir(PathBuf);

#[derive(Debug)]
pub(crate) struct InstallLock(File);

impl Drop for InstallLock {
    fn drop(&mut self) {
        // A child forked by another thread can hold a duplicate until exec.
        // Release the lock as soon as this owner finishes.
        let _ = self.0.unlock();
    }
}

/// One at a time in this process, for all directories.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn make_private(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)
}

impl StateDir {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self(dir.into())
    }

    /// One that cannot be read says nothing.
    pub fn load(&self) -> State {
        let json = std::fs::read(self.0.join("state.json"));
        let state = json.ok().and_then(|j| serde_json::from_slice(&j).ok());
        state.unwrap_or_default()
    }

    /// Keeps other copies of the app from working on the installed files, for as
    /// long as the lock is held. `None` when one of them does right now.
    pub(crate) fn lock(&self) -> Result<Option<InstallLock>> {
        let at = || Error::at("locking the installed files");
        make_private(&self.0).map_err(at())?;
        let file = File::create(self.0.join("lock")).map_err(at())?;
        match file.try_lock() {
            Ok(()) => Ok(Some(InstallLock(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(at()(e)),
        }
    }

    /// Changes the state in one step.
    pub fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> Result<T> {
        let _turn = turn();
        let mut state = self.load();
        let result = f(&mut state);
        let json = serde_json::to_vec_pretty(&state).map_err(Error::failed)?;
        let write = || {
            make_private(&self.0)?;
            let new = self.0.join("state.json.tmp");
            std::fs::write(&new, json)?;
            std::fs::rename(&new, self.0.join("state.json"))
        };
        write().map_err(Error::at("keeping the state of the updater"))?;
        Ok(result)
    }

    pub fn set_channel(&self, name: &str) -> Result<()> {
        if !is_channel(name) {
            return Err(Error::failed(format!(
                "{name:?} is not the name of a channel (lower-case letters, digits, . _ -)"
            )));
        }
        self.change(|s| name.clone_into(&mut s.channel))
    }

    /// The app knows of the rollback.
    pub fn acknowledge(&self) -> Result<()> {
        self.change(|s| {
            s.event = None;
            if s.phase == Phase::RolledBack {
                s.phase = Phase::Idle;
            }
        })
    }

    /// The random id of this install, made when it is first needed. When it
    /// cannot be kept it lasts for this call.
    pub fn install_id(&self) -> String {
        let _turn = turn();
        let file = self.0.join("install-id");
        let read = || {
            let id = std::fs::read_to_string(&file).ok()?;
            let id = id.trim();
            (16..=128).contains(&id.len()).then(|| id.to_owned())
        };
        if let Some(id) = read() {
            return id;
        }
        let mut random = [0; 16];
        // Without one the install is in no small rollout.
        let _ = getrandom::fill(&mut random);
        let id = hex(&random);
        let made = make_private(&self.0).and_then(|()| {
            let mut options = std::fs::OpenOptions::new();
            let mut new = options.write(true).create_new(true).open(&file)?;
            std::io::Write::write_all(&mut new, format!("{id}\n").as_bytes())
        });
        match made {
            Ok(()) => id,
            // Another process may have been first.
            Err(_) => read().unwrap_or(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn dropping_the_install_lock_releases_it_even_with_a_duplicate() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = StateDir::new(dir.path());
        let held = state.lock().expect("lock").expect("available");
        let inherited = held.0.try_clone().expect("duplicate");
        assert!(state.lock().expect("try again").is_none());
        drop(held);
        let _next = state.lock().expect("lock again").expect("released");
        drop(inherited);
    }

    #[test]
    fn what_go_wrote_is_understood() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = StateDir::new(dir.path().join("updater"));
        assert_eq!(state.load(), State::default());
        std::fs::create_dir(&state.0).expect("a directory");
        let go = r#"{"phase":"pending","from":"1.0.0","to":"1.1.0","starts":1,
            "applied_at":"2026-12-01T10:00:00.123456789+01:00","failed":null,
            "prev":{"kind":"tree","target":"/opt/a","exe":"/opt/a/a","dir":"/opt/a/.krate-prev",
                    "placed":["a"],"trashed":["a"]},"channel":"beta"}"#;
        std::fs::write(state.0.join("state.json"), go).expect("written");
        let read = state.load();
        assert_eq!((read.phase, read.starts), (Phase::Pending, 1));
        assert_eq!(read.prev.expect("files").placed, ["a"]);
        let channel = state.change(|s| {
            s.settle();
            s.channel.clone()
        });
        assert_eq!(
            channel.as_deref(),
            Ok("beta"),
            "that is no part of an update"
        );
        assert_eq!(state.load().prev, None);
        std::fs::write(state.0.join("state.json"), "{").expect("written");
        assert_eq!(state.load(), State::default());
    }

    #[test]
    fn an_install_keeps_its_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = StateDir::new(dir.path().join("a"));
        let id = state.install_id();
        assert_eq!((id.len(), &id), (32, &state.install_id()));
        let other = StateDir::new(dir.path().join("b"));
        assert_ne!(other.install_id(), id);
        state.set_channel("Beta!").expect_err("no name");
        state.set_channel("beta").expect("kept");
        assert_eq!(state.load().channel, "beta");
    }
}
