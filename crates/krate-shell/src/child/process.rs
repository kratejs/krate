use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use krate_native_proto::transport::{Endpoint, Ready, SOCKET_ENV, TOKEN_ENV, parse_ready};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, watch};

use super::remote::Remote;
use super::socket::{RunDir, new_token};

/// How long a child has to exit after its stdin ended.
const GRACE: Duration = Duration::from_secs(2);
/// Output lines kept for the message of a failed start.
const KEEP_LINES: usize = 8;
/// Stands for the socket path in an argument.
const SOCKET: &str = "{socket}";
/// Stands for the directory of the sockets.
const SOCKET_DIR: &str = "{sockdir}";

pub struct Options {
    /// Goes before every line of the child's output.
    pub prefix: String,
    /// Accepts the `ready` line after other output. TypeScript host code may
    /// print while it loads.
    pub ready_any_line: bool,
    pub ready_timeout: Duration,
    /// Receives the child's output.
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
}

/// What to run.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub dir: Option<PathBuf>,
    pub env: Vec<(String, OsString)>,
}

/// How a child ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    /// -1 when a signal ended it.
    pub code: i32,
}

/// What is known of the newest process, also after it is gone.
#[derive(Clone)]
struct Last {
    exit: watch::Receiver<Option<Exit>>,
    /// Set when the shell ends it.
    asked: Arc<AtomicBool>,
    tail: Arc<Tail>,
}

/// A process that ended by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Death {
    pub code: i32,
    /// The last lines it wrote.
    pub words: String,
}

/// A running process.
struct Run {
    pid: u32,
    asked: Arc<AtomicBool>,
    /// Closing it asks the child to exit.
    stdin: Option<ChildStdin>,
    exit: watch::Receiver<Option<Exit>>,
    kill: Option<oneshot::Sender<()>>,
    socket: Option<PathBuf>,
}

/// One child at a time, which can be replaced.
pub struct Child {
    options: Options,
    dir: Arc<RunDir>,
    remote: Arc<Remote>,
    run: tokio::sync::Mutex<Option<Run>>,
    last: Mutex<Option<Last>>,
}

#[derive(Default)]
struct Tail(Mutex<VecDeque<String>>);

impl Tail {
    fn add(&self, line: &str) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == KEEP_LINES {
            lines.pop_front();
        }
        lines.push_back(line.to_owned());
    }

    fn text(&self) -> String {
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().map(|l| format!("\n{l}")).collect()
    }
}

fn expand(arg: &OsString, socket: Option<&PathBuf>, dir: &RunDir) -> OsString {
    let Some(text) = arg.to_str().filter(|t| t.contains('{')) else {
        return arg.clone();
    };
    let text = text.replace(SOCKET_DIR, &dir.path().to_string_lossy());
    match socket {
        Some(path) => text.replace(SOCKET, &path.to_string_lossy()),
        // Without a socket the permission for it goes too.
        None => text
            .replace(&format!(",unix:{SOCKET}"), "")
            .replace(SOCKET, ""),
    }
    .into()
}

impl Child {
    pub fn new(options: Options, dir: Arc<RunDir>) -> Arc<Self> {
        Arc::new(Self {
            options,
            dir,
            remote: Remote::new(tokio::runtime::Handle::current()),
            run: tokio::sync::Mutex::default(),
            last: Mutex::default(),
        })
    }

    /// What its lines in the log begin with.
    pub fn name(&self) -> &str {
        self.options.prefix.trim().trim_matches(['[', ']'])
    }

    pub fn remote(&self) -> &Arc<Remote> {
        &self.remote
    }

    pub async fn pid(&self) -> Option<u32> {
        self.run.lock().await.as_ref().map(|r| r.pid)
    }

    /// Resolves when the newest process ended, by itself or not.
    pub async fn exited(&self) -> Option<Exit> {
        let mut exit = self.last()?.exit;
        let ended = exit.wait_for(Option::is_some).await.ok()?.clone();
        ended
    }

    fn last(&self) -> Option<Last> {
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.clone()
    }

    /// Resolves when the newest process ended. Gives nothing when the shell
    /// wanted that, or when it was no failure.
    pub async fn died(&self) -> Option<Death> {
        let mut last = self.last()?;
        let code = last
            .exit
            .wait_for(Option::is_some)
            .await
            .ok()?
            .as_ref()?
            .code;
        (code != 0 && !last.asked.load(Ordering::SeqCst)).then(|| Death {
            code,
            words: last.tail.text().trim_start().to_owned(),
        })
    }

    /// Starts the process, after ending the one before it, and waits until it
    /// listens.
    pub async fn start(&self, start: &Start) -> Result<(), String> {
        let mut slot = self.run.lock().await;
        self.end(slot.take()).await;
        let (run, endpoint) = self.launch(start).await?;
        *slot = Some(run);
        self.remote.set_target(Some(endpoint));
        Ok(())
    }

    pub async fn stop(&self) {
        let run = self.run.lock().await.take();
        self.end(run).await;
    }

    async fn end(&self, run: Option<Run>) {
        // Nothing more is sent to a child that is about to exit.
        self.remote.set_target(None);
        let Some(mut run) = run else { return };
        run.asked.store(true, Ordering::SeqCst);
        drop(run.stdin.take());
        let ended = run.exit.wait_for(Option::is_some);
        if tokio::time::timeout(GRACE, ended).await.is_err() {
            (self.options.log)(&format!(
                "{}did not exit within {}s; killing it",
                self.options.prefix,
                GRACE.as_secs()
            ));
            if let Some(kill) = run.kill.take() {
                let _ = kill.send(());
            }
            let _ = run.exit.wait_for(Option::is_some).await;
        }
        if let Some(path) = run.socket {
            let _ = std::fs::remove_file(path);
        }
    }

    async fn launch(&self, start: &Start) -> Result<(Run, Endpoint), String> {
        let name = start
            .program
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let failed = |e: std::io::Error| format!("starting {}: {e}", start.program.display());
        let socket = cfg!(unix).then(|| self.dir.socket());
        let token = match socket {
            Some(_) => None,
            None => Some(new_token().map_err(failed)?),
        };
        let mut command = Command::new(&start.program);
        command
            .args(
                start
                    .args
                    .iter()
                    .map(|a| expand(a, socket.as_ref(), &self.dir)),
            )
            .envs(start.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        match (&socket, &token) {
            (Some(path), _) => command.env(SOCKET_ENV, path),
            (_, Some(token)) => command
                .env(SOCKET_ENV, "tcp:127.0.0.1:0")
                .env(TOKEN_ENV, token),
            _ => &mut command,
        };
        if let Some(dir) = &start.dir {
            command.current_dir(dir);
        }
        // No console window for a child of a windowed app.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut process = command.spawn().map_err(failed)?;
        let pid = process.id().unwrap_or(0);
        let stdin = process.stdin.take();
        let tail = Arc::new(Tail::default());
        let (ready_tx, mut ready) = mpsc::channel(1);
        let mut pumps = tokio::task::JoinSet::new();
        if let Some(out) = process.stdout.take() {
            pumps.spawn(self.pump(out, Some(ready_tx), tail.clone()));
        }
        if let Some(err) = process.stderr.take() {
            pumps.spawn(self.pump(err, None, tail.clone()));
        }
        let (exit_tx, exit) = watch::channel(None);
        let (kill, killed) = oneshot::channel();
        let asked = Arc::new(AtomicBool::new(false));
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(Last {
            exit: exit.clone(),
            asked: asked.clone(),
            tail: tail.clone(),
        });
        tokio::spawn(async move {
            let status = tokio::select! {
                status = process.wait() => status,
                // Also when the run is dropped without being stopped.
                _ = killed => {
                    let _ = process.start_kill();
                    process.wait().await
                }
            };
            // Its last words come first, unless a grandchild holds the pipe.
            let _ =
                tokio::time::timeout(GRACE, async { while pumps.join_next().await.is_some() {} })
                    .await;
            let code = status.ok().and_then(|s| s.code()).unwrap_or(-1);
            exit_tx.send_replace(Some(Exit { code }));
        });
        let mut run = Run {
            pid,
            asked,
            stdin,
            exit,
            kill: Some(kill),
            socket: socket.clone(),
        };
        let announced = tokio::select! {
            ready = ready.recv() => ready,
            () = tokio::time::sleep(self.options.ready_timeout) => {
                drop(run.kill.take());
                let _ = run.exit.wait_for(Option::is_some).await;
                return Err(format!(
                    "{name} was not ready after {}s{}",
                    self.options.ready_timeout.as_secs(),
                    tail.text()
                ));
            }
        };
        match (announced, socket, token) {
            (Some(Ready::AsAsked), Some(path), _) => Ok((run, Endpoint::Unix(path))),
            (Some(Ready::Tcp(addr)), None, Some(token)) => Ok((run, Endpoint::Tcp { addr, token })),
            // Its output ended without the line.
            _ => {
                drop(run.stdin.take());
                let exit = tokio::time::timeout(GRACE, run.exit.wait_for(Option::is_some));
                let code = match exit.await {
                    Ok(Ok(e)) => e.as_ref().map_or(-1, |e| e.code),
                    _ => -1,
                };
                Err(format!(
                    "{name} exited before it was ready (exit code {code}){}",
                    tail.text()
                ))
            }
        }
    }

    /// Logs a child's output and looks for the ready line in it.
    fn pump(
        &self,
        from: impl AsyncRead + Unpin + Send + 'static,
        mut ready: Option<mpsc::Sender<Ready>>,
        tail: Arc<Tail>,
    ) -> impl Future<Output = ()> + Send + 'static {
        let (log, prefix) = (self.options.log.clone(), self.options.prefix.clone());
        let any_line = self.options.ready_any_line;
        async move {
            let mut from = BufReader::new(from);
            let mut line = Vec::new();
            loop {
                line.clear();
                match from.read_until(b'\n', &mut line).await {
                    Ok(n) if n > 0 => {}
                    _ => return,
                }
                let text = String::from_utf8_lossy(&line);
                let text = text.trim_end_matches(['\r', '\n']);
                if let (Some(tx), Some(r)) = (&ready, parse_ready(text)) {
                    let _ = tx.send(r).await;
                    ready = None;
                    continue;
                }
                if !any_line && ready.is_some() {
                    // Dropping the sender reports the failure.
                    ready = None;
                }
                tail.add(text);
                log(&format!("{prefix}{text}"));
            }
        }
    }
}
