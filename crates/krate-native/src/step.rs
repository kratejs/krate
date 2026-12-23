//! Commands that take long and say little, such as a first compilation. What
//! goes on is shown on the way: in the display of the build where there is one,
//! and as plain lines in a log.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use krate_diag::progress;

const TICK: Duration = Duration::from_millis(500);
/// Between two lines of a log.
const EVERY: Duration = Duration::from_secs(15);
/// A shorter step does not tell that it is done.
const LONG: Duration = Duration::from_secs(3);
/// A lazy step that ends sooner prints nothing.
const SOON: Duration = Duration::from_secs(2);

/// What to tell of a command.
#[derive(Default)]
pub(crate) struct Step<'s> {
    /// As `Compiling the Go host`, or empty to tell nothing.
    pub label: &'s str,
    pub note: &'s str,
    /// The label inside of a sentence, for the lines that follow.
    pub doing: &'s str,
    /// What `counted` counts.
    pub unit: &'s str,
    /// What a line of the output says is being done now.
    pub counted: Option<fn(&str) -> Option<&str>>,
    /// Says nothing while it is fast.
    pub lazy: bool,
}

impl Step<'_> {
    pub fn quiet() -> Self {
        Self::default()
    }
}

/// What a command left.
pub(crate) struct Output {
    pub ok: bool,
    pub stdout: Vec<u8>,
    /// What it wrote for people, without the lines that were counted.
    pub text: String,
}

/// A program of PATH. Tools of npm are `.cmd` files on Windows.
pub(crate) fn program(name: &str) -> Option<PathBuf> {
    program_in(name, &std::env::var_os("PATH")?)
}

/// A program of a list of directories.
pub(crate) fn program_in(name: &str, path: &OsStr) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(path)
        .flat_map(|dir| endings.iter().map(move |e| dir.join(format!("{name}{e}"))))
        .find(|p| p.is_file())
}

/// `47s` or `2m05s`.
fn shown(d: Duration) -> String {
    let s = (d.as_millis() + 500) / 1000;
    if s < 60 {
        format!("{s}s")
    } else {
        format!("{}m{:02}s", s / 60, s % 60)
    }
}

/// The lines of a log.
struct Lines<'s> {
    step: &'s Step<'s>,
    announced: bool,
    last: Duration,
}

impl<'s> Lines<'s> {
    fn new(step: &'s Step<'s>) -> (Self, Option<String>) {
        let announced = !step.lazy && !step.label.is_empty();
        let new = Self {
            step,
            announced,
            last: Duration::ZERO,
        };
        let first = announced.then(|| new.label());
        (new, first)
    }

    fn label(&self) -> String {
        match self.step.note {
            "" => format!("  > {}", self.step.label),
            note => format!("  > {} ({note})", self.step.label),
        }
    }

    fn tick(&mut self, at: Duration, count: usize) -> Option<String> {
        if self.step.label.is_empty() {
            return None;
        }
        if !self.announced {
            if at < SOON {
                return None;
            }
            (self.announced, self.last) = (true, at);
            return Some(self.label());
        }
        if at - self.last < EVERY {
            return None;
        }
        self.last = at;
        let so_far = match count {
            0 => String::new(),
            n => format!(" ({n} {} so far)", self.step.unit),
        };
        Some(format!(
            "    still {}, {}{so_far}",
            self.step.doing,
            shown(at)
        ))
    }

    fn end(&self, at: Duration, count: usize) -> Option<String> {
        if !self.announced || at < LONG {
            return None;
        }
        let all = match count {
            0 => String::new(),
            n => format!(" ({n} {})", self.step.unit),
        };
        Some(format!("    done in {}{all}", shown(at)))
    }
}

/// Runs a command to its end. With `verbose` everything it writes for people is
/// shown as it comes.
pub(crate) fn run(
    step: &Step<'_>,
    command: &mut Command,
    input: Option<&[u8]>,
    verbose: bool,
) -> std::io::Result<Output> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    command.stdin(stdin);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let start = Instant::now();
    let display = progress::shown() && !step.label.is_empty();
    let phase = display.then(|| progress::phase(step.doing, None));
    let mut now = None;
    let (mut lines, first) = Lines::new(step);
    let say = |line: Option<String>| {
        if let Some(line) = line.filter(|_| !display) {
            krate_diag::outln!("{line}");
        }
    };
    say(first);
    let verbose = verbose && !step.label.is_empty();
    if verbose {
        krate_diag::outln!("    $ {}", line_of(command));
    }
    let (mut count, mut text) = (0, String::new());
    let (to, from) = mpsc::channel();
    let (pipe, err) = (child.stdin.take(), child.stderr.take());
    let mut out = child.stdout.take();
    let stdout = std::thread::scope(|s| {
        s.spawn(move || {
            if let (Some(mut pipe), Some(input)) = (pipe, input) {
                // A command that ended before tells why in its output.
                let _ = pipe.write_all(input);
            }
        });
        s.spawn(move || {
            let mut err = BufReader::new(err?);
            let mut line = Vec::new();
            while err.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                let _ = to.send(String::from_utf8_lossy(&line).trim_end().to_owned());
                line.clear();
            }
            Some(())
        });
        let stdout = s.spawn(move || {
            let mut all = Vec::new();
            out.as_mut().map(|o| o.read_to_end(&mut all));
            all
        });
        loop {
            match from.recv_timeout(TICK) {
                Ok(line) => {
                    if verbose {
                        krate_diag::outln!("    {line}");
                    }
                    if let Some(what) = step.counted.and_then(|f| f(&line)) {
                        count += 1;
                        now = phase.as_ref().map(|p| p.item(what));
                    } else {
                        text.push_str(&line);
                        text.push('\n');
                    }
                }
                Err(RecvTimeoutError::Timeout) if !verbose => {
                    say(lines.tick(start.elapsed(), count));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        stdout.join().unwrap_or_default()
    });
    drop(now);
    let ok = child.wait()?.success();
    if ok {
        say(lines.end(start.elapsed(), count));
    }
    let mut text = text.trim().to_owned();
    if text.is_empty() && !ok {
        text = String::from_utf8_lossy(&stdout).trim().to_owned();
    }
    Ok(Output { ok, stdout, text })
}

/// The command as a person would type it.
pub(crate) fn line_of(command: &Command) -> String {
    let program = std::path::Path::new(command.get_program());
    let name = program.file_stem().unwrap_or(command.get_program());
    let words = std::iter::once(name).chain(command.get_args());
    let words: Vec<String> = words.map(|w| w.to_string_lossy().into_owned()).collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: Step<'_> = Step {
        label: "Compiling the Go host (linux/amd64)",
        note: "first build can take a few minutes",
        doing: "compiling the Go host",
        unit: "packages",
        counted: None,
        lazy: false,
    };

    fn at(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn what_a_log_has_of_a_long_step() {
        let (mut lines, first) = Lines::new(&HOST);
        assert_eq!(
            first.as_deref(),
            Some("  > Compiling the Go host (linux/amd64) (first build can take a few minutes)")
        );
        assert_eq!(lines.tick(at(14), 3), None);
        assert_eq!(
            lines.tick(at(15), 0).as_deref(),
            Some("    still compiling the Go host, 15s")
        );
        assert_eq!(lines.tick(at(29), 3), None);
        assert_eq!(
            lines.tick(at(125), 40).as_deref(),
            Some("    still compiling the Go host, 2m05s (40 packages so far)")
        );
        assert_eq!(lines.end(at(2), 2), None);
        assert_eq!(
            lines.end(at(130), 41).as_deref(),
            Some("    done in 2m10s (41 packages)")
        );
    }

    #[test]
    fn what_is_fast_or_quiet_says_nothing() {
        let step = Step { lazy: true, ..HOST };
        let (mut lines, first) = Lines::new(&step);
        assert_eq!(
            (first, lines.tick(at(1), 0), lines.end(at(1), 0)),
            (None, None, None)
        );
        assert!(lines.tick(at(2), 0).is_some_and(|l| l.starts_with("  > ")));
        let (mut lines, first) = Lines::new(&Step { label: "", ..HOST });
        assert_eq!(
            (first, lines.tick(at(99), 0), lines.end(at(99), 0)),
            (None, None, None)
        );
    }
}
