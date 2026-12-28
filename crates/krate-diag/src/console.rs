//! Where everything krate prints goes. Text for a stream without colour
//! loses its control sequences here, so callers just write coloured text.
//! While a progress display is up it gets the text and puts it above its
//! tree. Nothing prints any other way (the test below checks it), and the
//! output of the processes a build starts is read, not inherited.

use std::io::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::term;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

type Sink = Arc<dyn Fn(Stream, &str) + Send + Sync>;

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

static PRINTED: AtomicU64 = AtomicU64::new(0);

/// Grows with everything printed: whether a line is still the last one.
pub fn printed() -> u64 {
    PRINTED.load(Ordering::Relaxed)
}

/// Prints text as it is, without adding a line end.
pub fn write(stream: Stream, text: &str) {
    PRINTED.fetch_add(1, Ordering::Relaxed);
    if text.contains('\x1b') && !term::caps().of(stream).color {
        return emit(stream, &term::plain(text));
    }
    emit(stream, text);
}

/// [`write`] past a [`redirect`], for the one who set it up.
pub fn direct(stream: Stream, text: &str) {
    PRINTED.fetch_add(1, Ordering::Relaxed);
    if text.contains('\x1b') && !term::caps().of(stream).color {
        return raw(stream, &term::plain(text));
    }
    raw(stream, text);
}

fn emit(stream: Stream, text: &str) {
    let sink = SINK.read().map_or(None, |s| s.clone());
    match sink {
        Some(sink) => sink(stream, text),
        None => raw(stream, text),
    }
}

/// Writes to the stream itself, past a display. A closed pipe (`| head`) is
/// not an error worth a panic.
pub fn raw(stream: Stream, text: &str) {
    match stream {
        Stream::Out => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        }
        Stream::Err => {
            let _ = std::io::stderr().lock().write_all(text.as_bytes());
        }
    }
}

/// Sends text to `sink` until the result is dropped.
pub fn redirect(sink: impl Fn(Stream, &str) + Send + Sync + 'static) -> Redirect {
    if let Ok(mut s) = SINK.write() {
        *s = Some(Arc::new(sink));
    }
    Redirect(())
}

/// Text goes somewhere else while this is held.
#[must_use = "text is printed again when it is dropped"]
pub struct Redirect(());

impl Drop for Redirect {
    fn drop(&mut self) {
        if let Ok(mut s) = SINK.write() {
            *s = None;
        }
    }
}

/// `println!`, through [`write`].
#[macro_export]
macro_rules! outln {
    () => { $crate::console::write($crate::console::Stream::Out, "\n") };
    ($($arg:tt)*) => {{
        let mut text = ::std::format!($($arg)*);
        text.push('\n');
        $crate::console::write($crate::console::Stream::Out, &text)
    }};
}

/// `eprintln!`, through [`write`].
#[macro_export]
macro_rules! errln {
    () => { $crate::console::write($crate::console::Stream::Err, "\n") };
    ($($arg:tt)*) => {{
        let mut text = ::std::format!($($arg)*);
        text.push('\n');
        $crate::console::write($crate::console::Stream::Err, &text)
    }};
}

/// `print!`, through [`write`].
#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => {
        $crate::console::write($crate::console::Stream::Out, &::std::format!($($arg)*))
    };
}

/// `eprint!`, through [`write`].
#[macro_export]
macro_rules! err {
    ($($arg:tt)*) => {
        $crate::console::write($crate::console::Stream::Err, &::std::format!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_redirect_gets_the_lines() {
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let to = seen.clone();
        let r = redirect(move |s, t| to.lock().unwrap().push(format!("{s:?} {t}")));
        crate::outln!("a {}", 1);
        crate::errln!("b");
        drop(r);
        crate::errln!("printed");
        assert_eq!(*seen.lock().unwrap(), ["Out a 1\n", "Err b\n"]);
    }

    /// Text printed past the display would tear it, and a second opinion
    /// on the terminal would differ from the first.
    #[test]
    fn everything_prints_through_here_and_asks_term() {
        const CRATES: [&str; 15] = [
            "build",
            "bundler",
            "cli",
            "config",
            "css",
            "dev",
            "diag",
            "eval",
            "frontend",
            "highlight",
            "ir",
            "jseval",
            "markdown",
            "renderer",
            "serve",
        ];
        const PRINTS: [&str; 2] = ["println!(", "print!("];
        const ASKS: [&str; 6] = [
            "is_terminal()",
            "IsTerminal",
            "tcgetwinsize",
            "GetConsoleMode",
            "\"NO_COLOR\"",
            "\"TERM\"",
        ];
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                // The source of a program of its own, compiled in the project.
                if p.ends_with(Path::new("krate-build/src/rustapi/krate")) {
                    continue;
                }
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs")
                    && !["console.rs", "term.rs"]
                        .iter()
                        .any(|f| p.ends_with(Path::new("krate-diag/src").join(f)))
                {
                    let text = std::fs::read_to_string(&p).unwrap_or_default();
                    // Tests come last in a file and may print.
                    let code = text.split("#[cfg(test)]\nmod ").next().unwrap_or("");
                    for (i, l) in code.lines().enumerate() {
                        let l = l.trim_start();
                        let wrong = PRINTS.iter().chain(&ASKS).any(|m| l.contains(m));
                        if wrong && !l.starts_with("//") {
                            out.push(format!("{}:{}", p.display(), i + 1));
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        for c in CRATES {
            let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../krate-{c}/src"));
            assert!(src.is_dir(), "{}", src.display());
            walk(&src, &mut found);
        }
        assert!(
            found.is_empty(),
            "print with krate_diag::outln! and errln!, ask krate_diag::term: {found:#?}"
        );
    }
}
