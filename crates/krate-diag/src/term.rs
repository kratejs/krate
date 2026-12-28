//! What the terminal can do, found out once. Nothing else asks the terminal
//! or the environment about it (the test in [`crate::console`] checks that):
//! code asks [`caps`] whether it may use colour, redraw lines, draw with
//! Unicode or read keys, and prints the plain form of the same information
//! when it may not.

use std::sync::OnceLock;

use crate::console::Stream;

/// The fewest columns and rows live output is drawn on.
const LEAST: (usize, usize) = (40, 8);

/// What was found out about one of stdout and stderr.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamFacts {
    pub terminal: bool,
    /// The terminal follows control sequences. Unix terminals do; a Windows
    /// console has to be switched to it, and old ones cannot be.
    pub sequences: bool,
}

/// Everything the decision depends on.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub windows: bool,
    /// `--simple`.
    pub simple: bool,
    pub no_color: bool,
    /// `FORCE_COLOR`: on for a value other than 0 or false.
    pub force_color: Option<bool>,
    pub ci: bool,
    /// `TERM`, "" when it is not set.
    pub term: String,
    /// The first of `LC_ALL`, `LC_CTYPE` and `LANG` that is set.
    pub locale: String,
    /// The Windows console's output code page is UTF-8.
    pub utf8_console: bool,
    pub stdin: bool,
    /// The process may read the terminal: in the background it would be
    /// stopped for trying.
    pub foreground: bool,
    pub stdout: StreamFacts,
    pub stderr: StreamFacts,
    /// Columns and rows, when known.
    pub size: Option<(usize, usize)>,
}

/// What output to a stream may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamCaps {
    /// Someone may be watching.
    pub terminal: bool,
    /// The 16 basic colours.
    pub color: bool,
    /// Lines may be redrawn in place.
    pub live: bool,
    /// Characters beyond ASCII for branches and marks.
    pub unicode: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub out: StreamCaps,
    pub err: StreamCaps,
    /// Single key presses may be read.
    pub keys: bool,
}

impl Caps {
    pub fn of(&self, stream: Stream) -> StreamCaps {
        match stream {
            Stream::Out => self.out,
            Stream::Err => self.err,
        }
    }

    /// Whether a display that both streams share may be redrawn.
    pub fn live(&self) -> bool {
        self.out.live && self.err.live
    }
}

/// The decision, from facts alone.
pub fn decide(f: &Facts) -> Caps {
    let dumb = f.term == "dumb";
    let locale = f.locale.to_ascii_lowercase();
    let utf8 = locale.contains("utf-8") || locale.contains("utf8");
    let fits = f
        .size
        .is_some_and(|(cols, rows)| cols >= LEAST.0 && rows >= LEAST.1);
    let quiet = f.simple || f.ci || dumb || (!f.windows && f.term.is_empty());
    let stream = |s: StreamFacts| {
        let shown = s.terminal && s.sequences && !dumb;
        StreamCaps {
            terminal: s.terminal,
            color: !f.no_color && f.force_color.unwrap_or(shown),
            live: s.terminal && s.sequences && fits && !quiet,
            unicode: if f.windows {
                // The standard library writes UTF-16 to a console, whatever
                // its code page; a pipe gets bytes.
                (s.terminal && s.sequences) || f.utf8_console
            } else {
                // The font of the Linux console lacks the marks.
                utf8 && !dumb && f.term != "linux"
            },
        }
    };
    Caps {
        out: stream(f.stdout),
        err: stream(f.stderr),
        keys: f.stdin && f.stdout.terminal && f.stdout.sequences && f.foreground && !quiet,
    }
}

static CAPS: OnceLock<Caps> = OnceLock::new();

/// Finds out what the terminal can do. Called first thing: a log of the run
/// puts pipes in the place of the terminal later.
pub fn init(simple: bool) {
    CAPS.get_or_init(|| decide(&facts(simple)));
}

pub fn caps() -> &'static Caps {
    CAPS.get_or_init(|| decide(&facts(false)))
}

/// Whether a variable is set to something that means yes.
pub fn env_on(name: &str) -> bool {
    let v = std::env::var(name).unwrap_or_default();
    !matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

fn facts(simple: bool) -> Facts {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let system = system::facts();
    Facts {
        windows: cfg!(windows),
        simple,
        no_color: var("NO_COLOR").or_else(|| var("KRATE_NO_COLOR")).is_some(),
        force_color: var("FORCE_COLOR").map(|_| env_on("FORCE_COLOR")),
        ci: env_on("CI"),
        term: var("TERM").unwrap_or_default(),
        locale: ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .find_map(var)
            .unwrap_or_default(),
        size: size(),
        ..system
    }
}

/// The terminal's columns and rows now.
pub fn size() -> Option<(usize, usize)> {
    system::size().filter(|(c, r)| *c > 0 && *r > 0)
}

/// Whether the process may read the terminal now.
pub fn foreground() -> bool {
    system::foreground()
}

/// Gives the terminal back the modes it had. Every way out of the process
/// comes by here.
pub fn restore() {
    system::end_keys();
    system::restore();
}

/// The local time as HH:MM:SS.
pub fn local_clock() -> String {
    let (h, m, s) = system::local_time();
    format!("{h:02}:{m:02}:{s:02}")
}

/// Single key presses, without Enter and without showing them. Ctrl+C works
/// as before.
pub struct Keys(());

/// Starts reading keys, where [`Caps::keys`] allows it. The terminal is as
/// it was once the result is dropped, or [`restore`] was called.
pub fn keys() -> Option<Keys> {
    (caps().keys && system::begin_keys()).then_some(Keys(()))
}

impl Keys {
    /// Waits for a key; None when there is no more input.
    pub fn press(&mut self) -> Option<char> {
        system::next_key()
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        system::end_keys();
    }
}

/// Before the process is stopped (Ctrl+Z): the shell gets its terminal.
pub fn pause() {
    system::pause_keys();
}

/// After it goes on. In the background the terminal is the shell's still.
pub fn resume() {
    if system::foreground() {
        system::resume_keys();
    }
}

/// The text without terminal control sequences.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters, then one final character.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC (titles, links): up to BEL or ST.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(unix)]
mod system {
    use std::io::IsTerminal;
    use std::sync::Mutex;

    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::termios::{
        LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcsetattr,
    };

    use super::{Facts, StreamFacts};

    pub fn facts() -> Facts {
        let stream = |terminal| StreamFacts {
            terminal,
            sequences: terminal,
        };
        Facts {
            stdin: std::io::stdin().is_terminal(),
            foreground: foreground(),
            stdout: stream(std::io::stdout().is_terminal()),
            stderr: stream(std::io::stderr().is_terminal()),
            ..Facts::default()
        }
    }

    pub fn size() -> Option<(usize, usize)> {
        rustix::termios::tcgetwinsize(std::io::stderr())
            .or_else(|_| rustix::termios::tcgetwinsize(std::io::stdout()))
            .ok()
            .map(|s| (s.ws_col.into(), s.ws_row.into()))
    }

    pub fn foreground() -> bool {
        rustix::termios::tcgetpgrp(std::io::stdin())
            .is_ok_and(|group| group == rustix::process::getpgrp())
    }

    pub fn restore() {}

    /// The terminal's modes from before keys were read.
    static COOKED: Mutex<Option<Termios>> = Mutex::new(None);

    pub fn begin_keys() -> bool {
        let Ok(before) = tcgetattr(std::io::stdin()) else {
            return false;
        };
        if let Ok(mut c) = COOKED.lock() {
            *c = Some(before);
        }
        resume_keys();
        true
    }

    pub fn resume_keys() {
        let Some(mut modes) = COOKED.lock().ok().and_then(|c| c.clone()) else {
            return;
        };
        // Signals, output and everything else stay as they are.
        modes.local_modes -= LocalModes::ICANON | LocalModes::ECHO;
        modes.special_codes[SpecialCodeIndex::VMIN] = 1;
        modes.special_codes[SpecialCodeIndex::VTIME] = 0;
        let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, &modes);
    }

    pub fn pause_keys() {
        if let Some(modes) = COOKED.lock().ok().and_then(|c| c.clone()) {
            let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, &modes);
        }
    }

    pub fn end_keys() {
        pause_keys();
        if let Ok(mut c) = COOKED.lock() {
            *c = None;
        }
    }

    pub fn next_key() -> Option<char> {
        let wait = Timespec {
            tv_sec: 0,
            tv_nsec: 250_000_000,
        };
        let mut buf = [0u8; 4];
        let mut len = 0;
        loop {
            // Reading in the background would stop the process.
            if !foreground() {
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }
            let stdin = std::io::stdin();
            let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
            match poll(&mut fds, Some(&wait)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => {}
                Err(_) => return None,
            }
            match rustix::io::read(&stdin, &mut buf[len..=len]) {
                Ok(0) => return None,
                Ok(_) => len += 1,
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return None,
            }
            match std::str::from_utf8(&buf[..len]) {
                Ok(s) => return s.chars().next(),
                // The rest of the character follows.
                Err(e) if e.error_len().is_none() && len < buf.len() => {}
                Err(_) => len = 0,
            }
        }
    }

    #[allow(unsafe_code)]
    pub fn local_time() -> (u32, u32, u32) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let now = now as libc::time_t;
        // SAFETY: both pointers are to locals, and `tm` is plain data.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut tm).is_null() {
                return (0, 0, 0);
            }
            (tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32)
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::os::windows::io::AsRawHandle as _;
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleOutputCP,
        GetConsoleScreenBufferInfo, SetConsoleMode,
    };
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    use super::{Facts, StreamFacts};

    /// The modes the consoles had: handle and mode.
    static BEFORE: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());

    /// The mode of a console; None for a file, a pipe, or the terminal of
    /// Git Bash, which is a pipe to native programs.
    fn mode(h: HANDLE) -> Option<u32> {
        let mut mode = 0;
        // SAFETY: a standard handle of this process and a local to write to.
        (unsafe { GetConsoleMode(h, &mut mode) } != 0).then_some(mode)
    }

    fn stream(h: HANDLE) -> StreamFacts {
        let Some(before) = mode(h) else {
            return StreamFacts::default();
        };
        let wanted = before | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        // SAFETY: a console handle of this process.
        let sequences = wanted == before || unsafe { SetConsoleMode(h, wanted) } != 0;
        if sequences
            && wanted != before
            && let Ok(mut all) = BEFORE.lock()
        {
            all.push((h as usize, before));
        }
        StreamFacts {
            terminal: true,
            sequences,
        }
    }

    pub fn facts() -> Facts {
        Facts {
            stdin: mode(std::io::stdin().as_raw_handle()).is_some(),
            foreground: true,
            // SAFETY: no arguments, no state.
            utf8_console: unsafe { GetConsoleOutputCP() } == 65001,
            stdout: stream(std::io::stdout().as_raw_handle()),
            stderr: stream(std::io::stderr().as_raw_handle()),
            ..Facts::default()
        }
    }

    pub fn size() -> Option<(usize, usize)> {
        let of = |h: HANDLE| {
            // SAFETY: the struct is plain data the call fills in.
            let info = unsafe {
                let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
                (GetConsoleScreenBufferInfo(h, &mut info) != 0).then_some(info)
            }?;
            let w = info.srWindow;
            let span = |a: i16, b: i16| usize::try_from(i32::from(b) - i32::from(a) + 1).ok();
            Some((span(w.Left, w.Right)?, span(w.Top, w.Bottom)?))
        };
        of(std::io::stderr().as_raw_handle()).or_else(|| of(std::io::stdout().as_raw_handle()))
    }

    pub fn foreground() -> bool {
        true
    }

    pub fn restore() {
        let modes = BEFORE.lock().map(|mut m| std::mem::take(&mut *m));
        for (h, before) in modes.unwrap_or_default().into_iter().rev() {
            // SAFETY: standard handles stay open as long as the process.
            unsafe { SetConsoleMode(h as HANDLE, before) };
        }
    }

    /// The input mode from before keys were read.
    static COOKED: Mutex<Option<u32>> = Mutex::new(None);

    pub fn begin_keys() -> bool {
        let Some(before) = mode(std::io::stdin().as_raw_handle()) else {
            return false;
        };
        if let Ok(mut c) = COOKED.lock() {
            *c = Some(before);
        }
        resume_keys();
        true
    }

    pub fn resume_keys() {
        if let Some(before) = COOKED.lock().ok().and_then(|c| *c) {
            // Ctrl+C stays a signal (ENABLE_PROCESSED_INPUT).
            set_input(before & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT));
        }
    }

    pub fn pause_keys() {
        if let Some(before) = COOKED.lock().ok().and_then(|c| *c) {
            set_input(before);
        }
    }

    pub fn end_keys() {
        pause_keys();
        if let Ok(mut c) = COOKED.lock() {
            *c = None;
        }
    }

    fn set_input(mode: u32) {
        // SAFETY: this process's standard input.
        unsafe { SetConsoleMode(std::io::stdin().as_raw_handle(), mode) };
    }

    pub fn next_key() -> Option<char> {
        // Without line input a read returns with the first key.
        let mut buf = [0u8; 4];
        let mut len = 0;
        loop {
            let n = std::io::Read::read(&mut std::io::stdin().lock(), &mut buf[len..=len]).ok()?;
            if n == 0 {
                // Ctrl+Z reads as the end of the input; a console has none.
                mode(std::io::stdin().as_raw_handle())?;
                std::thread::sleep(std::time::Duration::from_millis(50));
                continue;
            }
            len += 1;
            match std::str::from_utf8(&buf[..len]) {
                Ok(s) => return s.chars().next(),
                Err(e) if e.error_len().is_none() && len < buf.len() => {}
                Err(_) => len = 0,
            }
        }
    }

    pub fn local_time() -> (u32, u32, u32) {
        // SAFETY: the call fills in the plain struct it is given.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            GetLocalTime(&mut t);
            t
        };
        (t.wHour.into(), t.wMinute.into(), t.wSecond.into())
    }
}

#[cfg(not(any(unix, windows)))]
mod system {
    pub fn facts() -> super::Facts {
        super::Facts::default()
    }
    pub fn size() -> Option<(usize, usize)> {
        None
    }
    pub fn foreground() -> bool {
        false
    }
    pub fn restore() {}
    pub fn begin_keys() -> bool {
        false
    }
    pub fn resume_keys() {}
    pub fn pause_keys() {}
    pub fn end_keys() {}
    pub fn next_key() -> Option<char> {
        None
    }
    pub fn local_time() -> (u32, u32, u32) {
        (0, 0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTY: StreamFacts = StreamFacts {
        terminal: true,
        sequences: true,
    };
    const PIPE: StreamFacts = StreamFacts {
        terminal: false,
        sequences: false,
    };
    /// A console that knows no control sequences.
    const OLD: StreamFacts = StreamFacts {
        terminal: true,
        sequences: false,
    };

    fn unix() -> Facts {
        Facts {
            term: "xterm-256color".into(),
            locale: "en_US.UTF-8".into(),
            stdin: true,
            foreground: true,
            stdout: TTY,
            stderr: TTY,
            size: Some((120, 40)),
            ..Facts::default()
        }
    }

    fn windows() -> Facts {
        Facts {
            windows: true,
            term: String::new(),
            locale: String::new(),
            ..unix()
        }
    }

    /// colour, live, unicode and keys as "clukeys"-style letters, for
    /// stdout, stderr and stdin: "CLU CLU K", a dot for what is off.
    fn show(f: Facts) -> String {
        let c = decide(&f);
        let on = |b, l| if b { l } else { '.' };
        let s = |s: StreamCaps| {
            [on(s.color, 'C'), on(s.live, 'L'), on(s.unicode, 'U')]
                .iter()
                .collect::<String>()
        };
        format!("{} {} {}", s(c.out), s(c.err), on(c.keys, 'K'))
    }

    #[test]
    fn capabilities_by_terminal() {
        let term = |t: &str| Facts {
            term: t.into(),
            ..unix()
        };
        let cases: Vec<(&str, Facts, &str)> = vec![
            ("macOS Terminal, iTerm, VS Code, SSH", unix(), "CLU CLU K"),
            ("tmux, screen", term("screen-256color"), "CLU CLU K"),
            ("Linux console", term("linux"), "CL. CL. K"),
            ("TERM=dumb", term("dumb"), "... ... ."),
            ("TERM not set", term(""), "C.U C.U ."),
            (
                "--simple",
                Facts {
                    simple: true,
                    ..unix()
                },
                "C.U C.U .",
            ),
            (
                "CI with a terminal",
                Facts { ci: true, ..unix() },
                "C.U C.U .",
            ),
            (
                "NO_COLOR",
                Facts {
                    no_color: true,
                    ..unix()
                },
                ".LU .LU K",
            ),
            (
                "NO_COLOR beats FORCE_COLOR",
                Facts {
                    no_color: true,
                    force_color: Some(true),
                    ..unix()
                },
                ".LU .LU K",
            ),
            (
                "FORCE_COLOR=0",
                Facts {
                    force_color: Some(false),
                    ..unix()
                },
                ".LU .LU K",
            ),
            (
                "LANG=C",
                Facts {
                    locale: "C".into(),
                    ..unix()
                },
                "CL. CL. K",
            ),
            (
                "no locale",
                Facts {
                    locale: String::new(),
                    ..unix()
                },
                "CL. CL. K",
            ),
            (
                "LANG=de_DE.utf8",
                Facts {
                    locale: "de_DE.utf8".into(),
                    ..unix()
                },
                "CLU CLU K",
            ),
            (
                "docker without -t, npm, pnpm, turbo, CI",
                Facts {
                    stdin: false,
                    stdout: PIPE,
                    stderr: PIPE,
                    size: None,
                    term: String::new(),
                    ..unix()
                },
                "..U ..U .",
            ),
            (
                "the same with FORCE_COLOR",
                Facts {
                    stdin: false,
                    stdout: PIPE,
                    stderr: PIPE,
                    size: None,
                    force_color: Some(true),
                    ..unix()
                },
                "C.U C.U .",
            ),
            (
                "krate build > file",
                Facts {
                    stdout: PIPE,
                    ..unix()
                },
                "..U CLU .",
            ),
            (
                "krate build 2> file",
                Facts {
                    stderr: PIPE,
                    ..unix()
                },
                "CLU ..U K",
            ),
            (
                "input from a file",
                Facts {
                    stdin: false,
                    ..unix()
                },
                "CLU CLU .",
            ),
            (
                "a background job",
                Facts {
                    foreground: false,
                    ..unix()
                },
                "CLU CLU .",
            ),
            (
                "a narrow terminal",
                Facts {
                    size: Some((39, 40)),
                    ..unix()
                },
                "C.U C.U K",
            ),
            (
                "a low terminal",
                Facts {
                    size: Some((80, 7)),
                    ..unix()
                },
                "C.U C.U K",
            ),
            (
                "the least size",
                Facts {
                    size: Some((40, 8)),
                    ..unix()
                },
                "CLU CLU K",
            ),
            (
                "unknown size",
                Facts {
                    size: None,
                    ..unix()
                },
                "C.U C.U K",
            ),
            ("Windows Terminal, conhost", windows(), "CLU CLU K"),
            (
                "an old console",
                Facts {
                    stdout: OLD,
                    stderr: OLD,
                    ..windows()
                },
                "... ... .",
            ),
            (
                "Git Bash, a pipe to native programs",
                Facts {
                    stdin: false,
                    stdout: PIPE,
                    stderr: PIPE,
                    size: None,
                    term: "xterm".into(),
                    ..windows()
                },
                "... ... .",
            ),
            (
                "a pipe with code page 65001",
                Facts {
                    stdin: false,
                    stdout: PIPE,
                    stderr: PIPE,
                    utf8_console: true,
                    ..windows()
                },
                "..U ..U .",
            ),
            (
                "Windows --simple",
                Facts {
                    simple: true,
                    ..windows()
                },
                "C.U C.U .",
            ),
        ];
        for (name, facts, want) in cases {
            assert_eq!(show(facts), want, "{name}");
        }
    }

    #[test]
    fn control_sequences_are_removed() {
        for (text, want) in [
            ("\x1b[1m\x1b[31mred\x1b[0m \u{e9}", "red \u{e9}"),
            ("a\x1b[?2026hb\x1b[3Ac\x1b[K", "abc"),
            ("\x1b]8;;http://x\x1b\\link\x1b]8;;\x07.", "link."),
            ("end\x1b", "end"),
        ] {
            assert_eq!(plain(text), want);
        }
    }
}
