//! The shell while an app is developed: a child process that takes commands on
//! its input and answers with a line for each.

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What the shell says without being asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// Where the app is, when a browser shows it.
    Url(String),
    /// The window is there, or the address answers.
    Ready,
    /// The shell has ended.
    Gone,
}

/// How to start a shell.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// The address for a browser. None opens a window.
    pub browser: Option<String>,
    /// The dev server that has the pages. None reads them from the app.
    pub pages: Option<String>,
    pub env: Vec<(String, String)>,
}

pub struct Shell {
    child: Mutex<Child>,
    input: Mutex<Option<ChildStdin>>,
    /// Held for as long as a command runs, so that each gets its own answer.
    answers: Mutex<Receiver<String>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What lines of the shell start with that tell where they are from.
const TAGS: [&str; 8] = [
    "[gohost] ",
    "[rusthost] ",
    "[host] ",
    "[node] ",
    "[bun] ",
    "[deno] ",
    "[webview] ",
    "[worker ",
];

/// Sorts the lines of the shell's output.
fn listen(out: impl io::Read, told: &Sender<Told>, answers: &Sender<String>) {
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        // Nobody may listen any more, but the shell must not block.
        let _ = match line.split_once(' ').unwrap_or((&line, "")) {
            ("url", url) => told.send(Told::Url(url.to_owned())).is_ok(),
            ("ready", "") => told.send(Told::Ready).is_ok(),
            ("ok" | "error", _) => answers.send(line).is_ok(),
            _ => true,
        };
    }
    let _ = told.send(Told::Gone);
}

impl Shell {
    /// Starts a shell with an app. `log` gets what it and the host code print.
    pub fn start(
        program: &Path,
        app: &Path,
        launch: &Launch,
        told: Sender<Told>,
        log: impl Fn(&str) + Send + 'static,
    ) -> io::Result<Self> {
        let mut command = Command::new(program);
        command.arg("--dev");
        if let Some(address) = &launch.browser {
            command.args(["--browser", "--addr", address]);
        }
        if let Some(pages) = &launch.pages {
            command.args(["--pages", pages]);
        }
        command.arg(app);
        command.envs(launch.env.iter().map(|(k, v)| (k, v)));
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let (to, answers) = channel();
        // These end with the pipes, which a host process may hold for longer
        // than the shell runs.
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || listen(out, &told, &to));
        }
        if let Some(err) = child.stderr.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    if TAGS.iter().any(|t| line.starts_with(t)) {
                        log(&line);
                    } else {
                        let line = line.strip_prefix("krate-shell: ").unwrap_or(&line);
                        log(&format!("[shell] {line}"));
                    }
                }
            });
        }
        Ok(Self {
            input: Mutex::new(child.stdin.take()),
            child: Mutex::new(child),
            answers: Mutex::new(answers),
        })
    }

    /// Runs a command and gives its value, or what the shell has against it.
    pub fn send(&self, line: &str, within: Duration) -> Result<String, String> {
        const GONE: &str = "the shell has exited";
        let answers = lock(&self.answers);
        // The answer to a command that nobody waited for any more.
        while answers.try_recv().is_ok() {}
        let line = line.replace('\n', " ") + "\n";
        {
            let mut input = lock(&self.input);
            let input = input.as_mut().ok_or(GONE)?;
            let written = input.write_all(line.as_bytes());
            written.and_then(|()| input.flush()).map_err(|_| GONE)?;
        }
        match answers.recv_timeout(within) {
            Ok(answer) => match answer.split_once(' ').unwrap_or((&answer, "")) {
                ("ok", value) => Ok(value.to_owned()),
                (_, why) => Err(why.to_owned()),
            },
            Err(RecvTimeoutError::Disconnected) => Err(GONE.into()),
            Err(RecvTimeoutError::Timeout) => {
                let name = line.split_whitespace().next().unwrap_or_default();
                Err(format!("the shell does not answer {name:?}"))
            }
        }
    }

    /// Asks the shell to end, and ends it when it does not.
    pub fn quit(&self) {
        let _ = self.send("quit", Duration::from_secs(2));
        // It quits with its input too.
        lock(&self.input).take();
        let mut child = lock(&self.child);
        let since = Instant::now();
        while matches!(child.try_wait(), Ok(None)) {
            if since.elapsed() > Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.quit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_the_shell() {
        let (told, says) = channel();
        let (to, answers) = channel();
        let out = "url http://127.0.0.1:1/?t=2\nready\nok\nnoise\nerror no such view\nok 1 2\n";
        listen(out.as_bytes(), &told, &to);
        drop((told, to));
        assert_eq!(
            says.iter().collect::<Vec<_>>(),
            [
                Told::Url("http://127.0.0.1:1/?t=2".into()),
                Told::Ready,
                Told::Gone
            ]
        );
        let answers: Vec<String> = answers.iter().collect();
        assert_eq!(answers, ["ok", "error no such view", "ok 1 2"]);
    }
}
