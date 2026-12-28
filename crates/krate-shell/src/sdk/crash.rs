//! Crashes: of the process that shows a page, of the Go host, and of the
//! shell when it ran the last time.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use krate_native_platform::ViewRef;
use krate_native_proto::HostError;
use krate_native_proto::wire::Payload;
use serde::Serialize;

use super::desk::Desk;
use super::{blocking, encode, func};
use crate::child::Death;
use crate::registry::Registration;
use crate::reports::{Report, Reports, Summary};
use crate::shell::log;

/// So many times in this time a page that crashes is loaded again. One that
/// crashes as it loads would go on forever.
const RELOADS: usize = 3;
const WITHIN: Duration = Duration::from_secs(30);

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Crashed {
    kind: String,
    reason: String,
    window: String,
    view: String,
    /// Empty when it could not be written.
    report_id: String,
    reloaded: bool,
}

/// When views were loaded again.
#[derive(Default)]
struct Limiter(HashMap<ViewRef, Vec<Instant>>);

impl Limiter {
    fn allows(&mut self, view: ViewRef, now: Instant) -> bool {
        let times = self.0.entry(view).or_default();
        times.retain(|t| now.duration_since(*t) < WITHIN);
        let ok = times.len() < RELOADS;
        if ok {
            times.push(now);
        }
        ok
    }
}

pub struct CrashArea {
    desk: Arc<Desk>,
    reports: Reports,
    reload: AtomicBool,
    limiter: Mutex<Limiter>,
}

fn failed(e: io::Error) -> HostError {
    HostError::internal(format!("crash reports: {e}"))
}

impl CrashArea {
    pub fn new(desk: &Arc<Desk>, reports: Reports) -> Arc<Self> {
        Arc::new(Self {
            desk: desk.clone(),
            reports,
            reload: AtomicBool::new(false),
            limiter: Mutex::default(),
        })
    }

    pub fn reports(&self) -> &Reports {
        &self.reports
    }

    /// The process of a view is gone. Called on the main thread.
    pub fn view_crashed(self: &Arc<Self>, view: ViewRef, reason: &str) {
        let on = self.desk.windows.views();
        let on = on.into_iter().find(|v| v.view == view);
        let mut told = Crashed {
            kind: "webview".into(),
            reason: reason.into(),
            ..Crashed::default()
        };
        if let Some(on) = on {
            (told.window, told.view) = (on.window.to_string(), on.id.to_string());
        }
        let wanted = self.reload.load(Ordering::Relaxed) && {
            let mut limiter = self.limiter.lock().unwrap_or_else(PoisonError::into_inner);
            limiter.allows(view, Instant::now())
        };
        let (area, Ok(app)) = (self.clone(), self.desk.app()) else {
            return;
        };
        // Not while the engine still tells of the crash.
        app.post(move |desktop| {
            told.reloaded = wanted && desktop.reload(view).is_ok();
            // Files are not for the main thread.
            std::thread::spawn(move || area.report(told));
        });
    }

    fn report(&self, mut told: Crashed) {
        let report = Report {
            kind: told.kind.clone(),
            reason: told.reason.clone(),
            process: "webview".into(),
            window: told.window.clone(),
            view: told.view.clone(),
            ..Report::default()
        };
        match self.reports.write(report, SystemTime::now()) {
            Ok(written) => told.report_id = written.id,
            Err(e) => log(format_args!("the report of a crash: {e}")),
        }
        self.desk.crash_events.publish(&told);
    }

    /// Reports a program of host code that ended by itself.
    pub fn host_died(&self, death: &Death) {
        let mut lines = death.words.lines().filter(|l| !l.trim().is_empty());
        // What the runtime says, or else the last line of all.
        let told = |l: &&str| l.trim().starts_with("thread '");
        let first = lines.clone().find(told).or_else(|| lines.next_back());
        let report = Report {
            kind: "fatal".into(),
            reason: match first {
                Some(line) => line.trim().into(),
                None => format!("the program ended with the code {}", death.code),
            },
            process: "host".into(),
            stack: death.words.clone(),
            ..Report::default()
        };
        log(format_args!("the Rust host has ended: {}", report.reason));
        match self.reports.write(report, SystemTime::now()) {
            Ok(written) => self.tell(vec![written]),
            Err(e) => log(format_args!("the report of a crash: {e}")),
        }
    }

    fn tell(&self, new: Vec<Summary>) {
        for s in new {
            self.desk.crash_events.publish(&Crashed {
                kind: s.kind,
                reason: s.reason,
                report_id: s.id,
                ..Crashed::default()
            });
        }
    }

    /// Looks for the last words of a child that has ended.
    pub fn collect(&self) {
        self.tell(self.reports.collect());
    }

    fn list(&self) -> Vec<Summary> {
        let (all, new) = self.reports.list();
        self.tell(new);
        all
    }
}

pub fn area(area: &Arc<CrashArea>) -> Vec<Registration> {
    let [list, read, delete, reload] = [(); 4].map(|()| area.clone());
    let none = |id: &str| HostError::not_found(format!("no such report: {id:?}"));
    vec![
        area.desk.crash_events.stream("krate/crash.events"),
        blocking("krate/crash.list", move |args| {
            args.done()?;
            encode(&list.list())
        }),
        blocking("krate/crash.read", move |mut args| {
            let id: String = args.required("id")?;
            args.done()?;
            let report = read.reports.read(&id).map_err(failed)?;
            encode(&report.ok_or_else(|| none(&id))?)
        }),
        blocking("krate/crash.delete", move |mut args| {
            let id: String = args.required("id")?;
            args.done()?;
            if delete.reports.delete(&id).map_err(failed)? {
                Ok(Payload::null())
            } else {
                Err(none(&id))
            }
        }),
        func("krate/crash.setAutoReload", move |_, mut args| {
            let area = reload.clone();
            async move {
                let on: bool = args.required("on")?;
                args.done()?;
                area.desk.app()?;
                area.reload.store(on, Ordering::Relaxed);
                Ok(Payload::null())
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::testing::{call, desk};
    use super::*;
    use crate::sdk::dirs::AppInfo;

    #[test]
    fn a_page_is_not_loaded_forever() {
        let mut limiter = Limiter::default();
        let start = Instant::now();
        let after = |s| start + Duration::from_secs(s);
        let (a, b) = (ViewRef(1), ViewRef(2));
        for s in 0..RELOADS as u64 {
            assert!(limiter.allows(a, after(s)));
        }
        assert!(!limiter.allows(a, after(5)));
        assert!(limiter.allows(b, after(5)), "another view");
        assert!(limiter.allows(a, after(30)), "the first one is long ago");
        assert!(!limiter.allows(a, after(30)));
    }

    #[tokio::test]
    async fn reports_as_pages_see_them() {
        let dir = tempfile::tempdir().expect("a directory");
        let reports = Reports::new(dir.path().join("crashes"), &AppInfo::default());
        let crash = CrashArea::new(&desk(dir.path()), reports);
        let area = area(&crash);
        let list = call(&area, "krate/crash.list", "[]").await;
        assert_eq!(list.as_deref(), Ok("[]"));
        let report = Report {
            kind: "panic".into(),
            ..Report::default()
        };
        let written = crash.reports.write(report, SystemTime::now());
        let id = format!("[{:?}]", written.expect("written").id);
        let read = call(&area, "krate/crash.read", &id).await.expect("read");
        assert!(read.contains(r#""kind":"panic""#), "{read}");
        for (name, args, answer) in [
            ("krate/crash.delete", &*id, Ok("null")),
            ("krate/crash.read", &*id, Err("not_found")),
            ("krate/crash.delete", r#"["../x"]"#, Err("not_found")),
            ("krate/crash.setAutoReload", "[true]", Err("unsupported")),
        ] {
            let got = call(&area, name, args).await;
            assert_eq!(got.as_deref().map_err(String::as_str), answer, "{name}");
        }
    }
}
