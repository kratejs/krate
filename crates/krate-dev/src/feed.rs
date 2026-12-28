//! What `krate dev` prints: a header, then a line for each thing that
//! happened, in one format:
//!
//! ```text
//!   14:02:11  + /                         ssg                 22 ms
//!   14:02:40  ~ src/components/Nav.tsx    12 pages, reloaded  38 ms
//!   14:02:52  ~ src/pages/global.css      styles swapped       9 ms  x5
//! ```
//!
//! On a terminal the same thing happening again changes its line, unless
//! something was printed since. The formats are functions of their data; what
//! user code prints passes by untouched.

use std::sync::Mutex;
use std::time::Duration;

use krate_diag::console::{self, Stream};
use krate_diag::term::StreamCaps;
use krate_diag::text::{cut, cut_middle, width};

const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
const DIM: &str = "\x1b[90m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

/// Columns of the first two fields. Longer text pushes the next one on.
const WHAT: usize = 32;
const HOW: usize = 26;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Something was built.
    Done,
    /// An edit was taken over.
    Change,
    /// The server started again.
    Restart,
    Failed,
    Note,
}

impl Mark {
    fn show(self, unicode: bool) -> (&'static str, &'static str) {
        match (self, unicode) {
            (Mark::Done, true) => (GREEN, "\u{2713}"),
            (Mark::Done, false) => (GREEN, "+"),
            (Mark::Change, true) => (CYAN, "\u{21bb}"),
            (Mark::Change, false) => (CYAN, "~"),
            (Mark::Restart, true) => (YELLOW, "\u{27f3}"),
            (Mark::Restart, false) => (YELLOW, "*"),
            (Mark::Failed, true) => (RED, "\u{2717}"),
            (Mark::Failed, false) => (RED, "x"),
            (Mark::Note, _) => (DIM, "-"),
        }
    }
}

/// Something that happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub mark: Mark,
    /// The page, the file or the part of the server.
    pub what: String,
    /// What came of it.
    pub how: String,
    pub took: Option<Duration>,
}

impl Event {
    pub fn new(mark: Mark, what: impl Into<String>, how: impl Into<String>) -> Event {
        Event {
            mark,
            what: what.into(),
            how: how.into(),
            took: None,
        }
    }

    pub fn took(mut self, d: Duration) -> Event {
        self.took = Some(d);
        self
    }

    /// The same thing happened, whatever time it took.
    fn repeats(&self, other: &Event) -> bool {
        (self.mark, &self.what, &self.how) == (other.mark, &other.what, &other.how)
    }
}

/// "22 ms", "1.9 s".
pub fn time(d: Duration) -> String {
    match d.as_millis() {
        ms if ms < 1000 => format!("{ms} ms"),
        ms => format!("{}.{} s", ms / 1000, ms % 1000 / 100),
    }
}

fn pad(text: &str, columns: usize) -> String {
    let missing = columns.saturating_sub(width(text));
    format!("{text}{}", " ".repeat(missing))
}

/// The line of an event that happened `count` times, the last at `clock`.
pub fn line(e: &Event, clock: &str, count: usize, columns: usize, unicode: bool) -> String {
    let (color, mark) = e.mark.show(unicode);
    let took = e.took.map(time).unwrap_or_default();
    let times = match count {
        0 | 1 => String::new(),
        n if unicode => format!("  \u{d7}{n}"),
        n => format!("  x{n}"),
    };
    // What is left for the two texts and the gap between them.
    let ends = 6 + width(clock) + 2 + took.len().max(6) + width(&times);
    let room = columns.saturating_sub(1 + ends).max(12);
    let wide = room >= WHAT + 2 + HOW;
    // The name matters most: what came of it gives way on a narrow terminal.
    let least = if wide { room - 2 - WHAT } else { room * 2 / 5 };
    let how = cut(&e.how, least.max(room.saturating_sub(2 + width(&e.what))));
    let how_field = if wide {
        HOW.max(width(&how))
    } else {
        width(&how)
    };
    let what = cut_middle(&e.what, room - 2 - how_field);
    let what_field = if wide {
        WHAT.min(room - 2 - how_field)
    } else {
        room - 2 - how_field
    };
    let how_color = if e.mark == Mark::Failed { RED } else { DIM };
    let text = format!(
        "  {DIM}{clock}{RESET}  {color}{mark}{RESET} {}  {how_color}{}{RESET}  {DIM}{took:>6}{RESET}{YELLOW}{times}{RESET}",
        pad(&what, what_field),
        pad(&how, how_field),
    );
    if e.took.is_none() && times.is_empty() {
        trim(&text)
    } else {
        text
    }
}

/// Drops the spaces before the closing colours of an empty last field.
fn trim(text: &str) -> String {
    let mut t = text.trim_end();
    let mut end = String::new();
    loop {
        let before = t.len();
        for code in [RESET, DIM, YELLOW] {
            if let Some(rest) = t.strip_suffix(code) {
                if code == RESET && end.is_empty() {
                    end.push_str(RESET);
                }
                t = rest;
            }
        }
        t = t.trim_end();
        if t.len() == before {
            return format!("{t}{end}");
        }
    }
}

/// What the header says.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub version: String,
    pub ready: Duration,
    pub local: String,
    pub network: Vec<String>,
    pub pages: usize,
    pub api_routes: usize,
    /// The .env files read.
    pub env: Vec<String>,
    /// The port that was asked for, when another is used.
    pub busy: Option<u16>,
    pub keys: bool,
}

pub fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The keys of a running server and what they do.
pub const KEYS: [(char, &str); 5] = [
    ('o', "open"),
    ('r', "restart"),
    ('c', "clear"),
    ('q', "quit"),
    ('?', "more"),
];

/// The header of a terminal.
pub fn header(h: &Header) -> String {
    let mut out = format!(
        "\n  {BOLD}{CYAN}krate{RESET} {DIM}{}{RESET}   {GREEN}ready in {}{RESET}\n\n",
        h.version,
        time(h.ready)
    );
    let mut row = |label: &str, value: &str| {
        out.push_str(&format!("  {DIM}{label:<8}{RESET}  {value}\n"));
    };
    row("Local", &format!("{CYAN}{}{RESET}", h.local));
    for url in &h.network {
        row("Network", &format!("{CYAN}{url}{RESET}"));
    }
    if let Some(port) = h.busy {
        row("", &format!("{YELLOW}port {port} was busy{RESET}"));
    }
    row("Project", &project(h));
    if h.keys {
        out.push('\n');
        out.push_str(&keys_line());
    }
    out + "\n"
}

/// "143 pages, 3 API routes, .env.local".
pub fn project(h: &Header) -> String {
    let mut parts = vec![count(h.pages, "page")];
    if h.api_routes > 0 {
        parts.push(count(h.api_routes, "API route"));
    }
    parts.extend(h.env.iter().cloned());
    parts.join(", ")
}

pub fn keys_line() -> String {
    let keys: Vec<String> = KEYS
        .iter()
        .map(|(k, what)| format!("{BOLD}{k}{RESET} {DIM}{what}{RESET}"))
        .collect();
    format!("  {DIM}press{RESET} {}\n", keys.join("  "))
}

/// The header as plain lines.
pub fn plain_header(h: &Header) -> String {
    let mut out = format!(
        "{BOLD}{GREEN}  Krate dev server ready in {}{RESET}\n  Local: {}\n",
        time(h.ready),
        h.local
    );
    for url in &h.network {
        out.push_str(&format!("  Network: {url}\n"));
    }
    if let Some(port) = h.busy {
        out.push_str(&format!("  {YELLOW}port {port} was busy{RESET}\n"));
    }
    out + &format!("  Project: {}\n", project(h))
}

/// Prints events, folding repeats.
#[derive(Debug, Default)]
pub struct Feed(Mutex<Option<Last>>);

#[derive(Debug)]
struct Last {
    event: Event,
    count: usize,
    /// How much had been printed right after it.
    printed: u64,
}

impl Feed {
    pub fn print(&self, event: Event) {
        let caps = krate_diag::term::caps().out;
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let text = next(
            &mut last,
            event,
            console::printed(),
            &clock(),
            caps,
            krate_diag::term::size().map(|s| s.0),
        );
        // The logs have a format of their own (see Hub::event).
        console::direct(Stream::Out, &text);
        if let Some(l) = last.as_mut() {
            l.printed = console::printed();
        }
    }
}

/// What to write for an event after the last one.
fn next(
    last: &mut Option<Last>,
    event: Event,
    printed: u64,
    clock: &str,
    caps: StreamCaps,
    columns: Option<usize>,
) -> String {
    let columns = columns.filter(|_| caps.terminal).unwrap_or(120);
    let again = last
        .as_ref()
        .filter(|l| l.event.repeats(&event))
        .filter(|l| caps.live && l.printed == printed);
    let count = again.map_or(1, |l| l.count + 1);
    let text = line(&event, clock, count, columns, caps.unicode);
    // The line above is this event's: one row, as it was cut to the width.
    let over = if count > 1 { "\x1b[1A\r\x1b[2K" } else { "" };
    *last = Some(Last {
        event,
        count,
        printed,
    });
    format!("{over}{text}\n")
}

/// The local time, HH:MM:SS.
fn clock() -> String {
    krate_diag::term::local_clock()
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_diag::term::plain;

    const LIVE: StreamCaps = StreamCaps {
        terminal: true,
        color: true,
        live: true,
        unicode: true,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn events_stand_in_columns() {
        let events = [
            Event::new(Mark::Done, "/", "ssg").took(ms(22)),
            Event::new(Mark::Done, "/blog/[slug]", "ssr").took(ms(1931)),
            Event::new(Mark::Change, "src/components/Nav.tsx", "12 pages, reloaded").took(ms(38)),
            Event::new(Mark::Failed, "/pricing", "failed").took(ms(4)),
        ];
        let lines: Vec<String> = events
            .iter()
            .map(|e| plain(&line(e, "14:02:11", 1, 120, false)))
            .collect();
        assert_eq!(
            lines,
            [
                "  14:02:11  + /                                 ssg                          22 ms",
                "  14:02:11  + /blog/[slug]                      ssr                          1.9 s",
                "  14:02:11  ~ src/components/Nav.tsx            12 pages, reloaded           38 ms",
                "  14:02:11  x /pricing                          failed                        4 ms",
            ]
        );
        let note = Event::new(Mark::Note, "dependencies", "");
        assert_eq!(
            plain(&line(&note, "1", 1, 120, false)),
            "  1  - dependencies"
        );
    }

    #[test]
    fn lines_fit_the_terminal() {
        let e = Event::new(
            Mark::Change,
            "src/components/\u{65e5}\u{672c}\u{8a9e}/very/deep/folders/for/a/file/Navigation.tsx",
            "1200 pages, styles swapped, no reload",
        )
        .took(ms(12_345));
        for columns in 40..200 {
            let l = plain(&line(&e, "14:02:11", 25, columns, true));
            assert!(width(&l) < columns, "{columns}: {} {l}", width(&l));
            assert!(l.ends_with("\u{d7}25"), "{l}");
            assert!(columns < 60 || l.contains("tion.tsx"), "{l}");
        }
        // Nothing is cut while there is room.
        let e = Event::new(
            Mark::Failed,
            "krate.config.ts",
            "still using the previous settings",
        );
        for columns in [80, 120] {
            let l = plain(&line(&e, "14:02:11", 1, columns, true));
            assert!(
                l.contains("krate.config.ts") && l.ends_with("previous settings"),
                "{l}"
            );
        }
    }

    #[test]
    fn repeats_change_their_line_until_something_else_is_printed() {
        let mut last = None;
        let mut put =
            |e: Event, printed, caps| next(&mut last, e, printed, "09:00:00", caps, Some(100));
        let save = |t| Event::new(Mark::Change, "a.css", "styles swapped").took(ms(t));
        assert!(!put(save(9), 1, LIVE).contains("\x1b[1A"));
        // Another time is the same event.
        let twice = put(save(8), 1, LIVE);
        assert!(
            twice.starts_with("\x1b[1A\r\x1b[2K") && twice.contains("\u{d7}2"),
            "{twice:?}"
        );
        assert!(put(save(8), 1, LIVE).contains("\u{d7}3"));
        // User code printed a line: that line must stay.
        let after = put(save(8), 2, LIVE);
        assert!(
            !after.contains("\x1b[1A") && !after.contains('\u{d7}'),
            "{after:?}"
        );
        // Without a terminal every event has a line.
        let pipe = StreamCaps::default();
        put(save(1), 2, pipe);
        let text = put(save(1), 2, pipe);
        assert!(
            !text.contains("\x1b[1A") && !text.contains("x2"),
            "{text:?}"
        );
    }

    #[test]
    fn headers() {
        let h = Header {
            version: "0.7.0-alpha.4".into(),
            ready: ms(48),
            local: "http://localhost:3000/".into(),
            network: vec!["http://192.168.1.20:3000/".into()],
            pages: 143,
            api_routes: 1,
            env: vec![".env.local".into()],
            busy: None,
            keys: true,
        };
        assert_eq!(
            plain(&header(&h)),
            "
  krate 0.7.0-alpha.4   ready in 48 ms

  Local     http://localhost:3000/
  Network   http://192.168.1.20:3000/
  Project   143 pages, 1 API route, .env.local

  press o open  r restart  c clear  q quit  ? more

"
        );
        assert_eq!(
            plain(&plain_header(&h)),
            "  Krate dev server ready in 48 ms
  Local: http://localhost:3000/
  Network: http://192.168.1.20:3000/
  Project: 143 pages, 1 API route, .env.local
"
        );
    }
}
