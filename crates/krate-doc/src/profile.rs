//! Time spent per phase of a frame, for the window's benchmarks. Spans add
//! to counters of the thread that makes frames; a benchmark takes them
//! after every frame. A span costs two clock reads.

use std::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Input, events and the page's tasks between frames.
    Events,
    /// Animation frame callbacks, observers and scroll listeners.
    Script,
    /// Compiled logic's frame callbacks.
    Logic,
    /// Style and layout.
    Resolve,
    /// Recording the drawing commands of the viewport.
    Record,
    /// Splitting fixed layers and describing commands for the tiles.
    Describe,
    /// Choosing the commands of each tile and keying it.
    Key,
    /// Rasterizing tiles that the cache lacks.
    Raster,
    /// Copying tiles into the window's buffer.
    Blit,
    /// Handing the buffer to the display.
    Present,
}

pub const PHASES: [Phase; 10] = [
    Phase::Events,
    Phase::Script,
    Phase::Logic,
    Phase::Resolve,
    Phase::Record,
    Phase::Describe,
    Phase::Key,
    Phase::Raster,
    Phase::Blit,
    Phase::Present,
];

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Events => "events",
            Phase::Script => "script",
            Phase::Logic => "logic",
            Phase::Resolve => "resolve",
            Phase::Record => "record",
            Phase::Describe => "describe",
            Phase::Key => "key",
            Phase::Raster => "raster",
            Phase::Blit => "blit",
            Phase::Present => "present",
        }
    }
}

/// Work done in a frame, besides time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    /// Times the document was restyled and laid out with something to do,
    /// before a frame or for a script's layout read.
    pub resolves: u64,
    /// Layout reads of scripts (each brings style and layout up to date).
    pub flushes: u64,
    /// Drawing commands recorded.
    pub commands: u64,
    /// Tiles rasterized, of the page and of layers.
    pub rasters: u64,
    /// Of those, copies of the tile before in which a part was drawn.
    pub patches: u64,
    /// Of those, tiles of the page (the opaque canvas layer).
    pub page_rasters: u64,
    /// Tiles of the page shown in this frame and not in the one before.
    pub exposed: u64,
    /// Backdrops filtered anew.
    pub backdrops: u64,
}

const ZERO: Counts = Counts {
    resolves: 0,
    flushes: 0,
    commands: 0,
    rasters: 0,
    patches: 0,
    page_rasters: 0,
    exposed: 0,
    backdrops: 0,
};

thread_local! {
    static TIMES: Cell<[f64; PHASES.len()]> = const { Cell::new([0.0; PHASES.len()]) };
    static COUNTS: Cell<Counts> = const { Cell::new(ZERO) };
}

pub fn add(phase: Phase, ms: f64) {
    TIMES.with(|t| {
        let mut v = t.get();
        v[phase as usize] += ms;
        t.set(v);
    });
}

pub fn count(f: impl FnOnce(&mut Counts)) {
    COUNTS.with(|c| {
        let mut v = c.get();
        f(&mut v);
        c.set(v);
    });
}

/// The times and counts since the last call, which start again from zero.
pub fn take() -> ([f64; PHASES.len()], Counts) {
    (
        TIMES.with(|t| t.replace([0.0; PHASES.len()])),
        COUNTS.with(|c| c.replace(Counts::default())),
    )
}

/// Adds the time until it is dropped to a phase.
pub struct Span(Phase, Instant);

pub fn span(phase: Phase) -> Span {
    Span(phase, Instant::now())
}

impl Drop for Span {
    fn drop(&mut self) {
        add(self.0, self.1.elapsed().as_secs_f64() * 1000.0);
    }
}

/// The file `KRATE_FRAME_LOG` names, for the tools that measure a shell.
fn log() -> Option<&'static Mutex<File>> {
    static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    let open = || {
        let path = std::env::var_os("KRATE_FRAME_LOG")?;
        File::create(path).ok().map(Mutex::new)
    };
    LOG.get_or_init(open).as_ref()
}

/// A span that only a frame log has a use for: nothing without one.
pub fn logged(phase: Phase) -> Option<Span> {
    log().map(|_| span(phase))
}

/// Writes what was counted since the last picture to the frame log, as one
/// line of JSON. `ended` is when the picture was with the display, in
/// milliseconds of the system's clock.
pub fn log_frame() {
    let Some(log) = log() else { return };
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed();
    let ended = since.map_or(0.0, |t| t.as_secs_f64() * 1000.0);
    let (times, c) = take();
    let mut line = format!("{{\"ended\":{ended:.3}");
    for (phase, ms) in PHASES.iter().zip(times) {
        line += &format!(",\"{}\":{ms:.3}", phase.name());
    }
    line += &format!(
        ",\"resolves\":{},\"flushes\":{},\"commands\":{},\"rasters\":{},\"exposed\":{}}}\n",
        c.resolves, c.flushes, c.commands, c.rasters, c.exposed
    );
    if let Ok(mut file) = log.lock() {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Writes a line with a name to the frame log: where the start of an app is.
/// With what the calling thread and all threads together ran by then, how long
/// the calling one waited for a processor, and its page faults, where the
/// system says so in files.
pub fn mark(name: &str) {
    let Some(log) = log() else { return };
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed();
    let at = since.map_or(0.0, |t| t.as_secs_f64() * 1000.0);
    let numbers = |path: &std::path::Path| -> Vec<f64> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let after = text.rsplit(')').next().unwrap_or_default();
        let words = after.split_whitespace();
        words.map(|w| w.parse().unwrap_or(0.0)).collect()
    };
    let at_index = |v: &[f64], i: usize| v.get(i).copied().unwrap_or(0.0);
    let ran = numbers("/proc/thread-self/schedstat".as_ref());
    let stat = numbers("/proc/thread-self/stat".as_ref());
    let all: f64 = std::fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten()
        .map(|t| at_index(&numbers(&t.path().join("schedstat")), 0))
        .sum();
    let line = format!(
        "{{\"mark\":{name:?},\"at\":{at:.3},\"ran\":{:.3},\"waited\":{:.3},\"all\":{:.3},\"faults\":{},\"major\":{}}}\n",
        at_index(&ran, 0) / 1e6,
        at_index(&ran, 1) / 1e6,
        all / 1e6,
        at_index(&stat, 7),
        at_index(&stat, 9),
    );
    if let Ok(mut file) = log.lock() {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Per-phase samples of a run of frames.
#[derive(Default)]
pub struct Breakdown {
    phases: Vec<crate::control::Samples>,
    other: crate::control::Samples,
    totals: Counts,
    frames: u64,
    /// Frames that restyled or laid out anything.
    pub styled_frames: u64,
    /// The most tiles one frame rasterized.
    pub max_rasters: u64,
    /// Page tiles frames rasterized beyond those they exposed: tiles the
    /// page changed in (a sticky box that moves over it) or that a scroll
    /// step should not have needed.
    pub extra_page_rasters: u64,
    /// The most of them in one frame.
    pub max_extra_page_rasters: u64,
    /// The most tiles of layers one frame rasterized.
    pub max_layer_rasters: u64,
}

impl Breakdown {
    /// Adds a frame that took `total` milliseconds; the phases are what
    /// `take` returns.
    pub fn push(&mut self, total: f64) {
        let (times, counts) = take();
        if self.phases.is_empty() {
            self.phases = (0..PHASES.len()).map(|_| Default::default()).collect();
        }
        for (samples, ms) in self.phases.iter_mut().zip(times) {
            samples.push(ms);
        }
        self.other
            .push((total - times.iter().sum::<f64>()).max(0.0));
        self.frames += 1;
        let t = &mut self.totals;
        t.resolves += counts.resolves;
        t.flushes += counts.flushes;
        t.commands += counts.commands;
        t.rasters += counts.rasters;
        t.patches += counts.patches;
        t.page_rasters += counts.page_rasters;
        t.exposed += counts.exposed;
        if counts.resolves > 0 {
            self.styled_frames += 1;
        }
        self.max_rasters = self.max_rasters.max(counts.rasters);
        self.extra_page_rasters += counts.page_rasters.saturating_sub(counts.exposed);
        self.max_extra_page_rasters = self
            .max_extra_page_rasters
            .max(counts.page_rasters.saturating_sub(counts.exposed));
        self.max_layer_rasters = self
            .max_layer_rasters
            .max(counts.rasters - counts.page_rasters);
    }

    /// `phases events=p50/p99 ... other=p50/p99 counts frames=.. ...`.
    pub fn summary(&self) -> String {
        let mut out = String::from("phases");
        for (phase, samples) in PHASES.iter().zip(&self.phases) {
            out += &format!(
                " {}={:.2}/{:.2}",
                phase.name(),
                samples.percentile(50.0),
                samples.percentile(99.0)
            );
        }
        let t = &self.totals;
        let frames = self.frames.max(1);
        out += &format!(
            " other={:.2}/{:.2} counts frames={} styled_frames={} resolves={} flushes={} \
             commands_per_frame={} rasters={} patches={} page_rasters={} exposed={} max_rasters={} \
             extra_page_rasters={} max_extra_page_rasters={} max_layer_rasters={}",
            self.other.percentile(50.0),
            self.other.percentile(99.0),
            self.frames,
            self.styled_frames,
            t.resolves,
            t.flushes,
            t.commands / frames,
            t.rasters,
            t.patches,
            t.page_rasters,
            t.exposed,
            self.max_rasters,
            self.extra_page_rasters,
            self.max_extra_page_rasters,
            self.max_layer_rasters,
        );
        out
    }
}
