//! The compiled API route hosts (Go: [`crate::goapi`], Rust:
//! [`crate::rustapi`]): one supervised child each, reached over a private
//! Unix socket, or loopback TCP where none can be made.
//!
//! - A new host starts and answers before the old one stops, so a rebuild
//!   in dev drops no request, and one that cannot start leaves the last good
//!   one serving. The routes belong to the process that serves them.
//! - A host that exits is started again with a growing delay. Requests wait
//!   for it a while, then get 503.
//! - Connections are kept open between requests.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper::Request;
use hyper::body::Incoming;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader, Lines};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use crate::body::Body;
use crate::site::{HostNews, HostOutput};

/// Where a host listens.
#[derive(Clone, Debug)]
pub(crate) enum Addr {
    #[cfg(unix)]
    Unix(PathBuf),
    /// Port 0: the host picks one and names it in its ready line.
    Tcp(u16),
}

impl std::fmt::Display for Addr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(unix)]
            Addr::Unix(p) => write!(f, "{}", p.display()),
            Addr::Tcp(p) => write!(f, "http://localhost:{p}"),
        }
    }
}

/// How a host says that it takes requests.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Ready {
    /// It accepts connections at the address it was given.
    Accepts,
    /// The same, and it takes a port alone.
    Port,
    /// It prints this and its port (0 on a socket). Such a host also stops
    /// when its stdin closes.
    Line(&'static str),
}

/// What to run.
pub(crate) struct Launch<T> {
    pub program: PathBuf,
    /// The variables that tell the host its address.
    pub env: fn(&Addr) -> Vec<(&'static str, String)>,
    pub vars: Vec<(String, String)>,
    pub ready: Ready,
    pub timeout: Duration,
    pub routes: T,
}

/// Reads what to run; again for every start, so a host that exited comes
/// back as the last build made it.
type Prepare<T> = Arc<dyn Fn() -> Result<Launch<T>, String> + Send + Sync>;

enum State<T> {
    /// Never started, or stopped.
    Idle,
    Ready(Arc<Endpoint<T>>),
    /// It is being started again.
    Down(Arc<T>, String),
}

struct Shared<T> {
    /// The keeper whose host this is.
    owner: u64,
    state: State<T>,
}

struct Inner<T> {
    /// `Go API`, for messages.
    label: &'static str,
    /// The start of its socket files' names.
    socket: &'static str,
    root: PathBuf,
    output: HostOutput,
    shared: watch::Sender<Shared<T>>,
    /// Stops the keeper of the current host.
    keeper: tokio::sync::Mutex<Option<oneshot::Sender<oneshot::Sender<()>>>>,
    count: AtomicU64,
}

pub(crate) struct Process<T>(Arc<Inner<T>>);

impl<T> Clone for Process<T> {
    fn clone(&self) -> Self {
        Process(self.0.clone())
    }
}

struct Running<T> {
    child: Child,
    /// Kept apart: `Child::wait` would close it, which tells the host that
    /// its server is gone.
    stdin: Option<tokio::process::ChildStdin>,
    endpoint: Arc<Endpoint<T>>,
}

impl<T: Send + Sync + 'static> Process<T> {
    pub fn new(
        label: &'static str,
        socket: &'static str,
        root: &Path,
        output: HostOutput,
    ) -> Process<T> {
        Process(Arc::new(Inner {
            label,
            socket,
            root: krate_diag::paths::strip_verbatim(root.to_path_buf()),
            output,
            shared: watch::channel(Shared {
                owner: 0,
                state: State::Idle,
            })
            .0,
            keeper: tokio::sync::Mutex::new(None),
            count: AtomicU64::new(0),
        }))
    }

    pub fn line(&self, text: &str, stderr: bool) {
        match &self.0.output.log {
            Some(f) => f(text, stderr),
            None if stderr => krate_diag::errln!("{text}"),
            None => krate_diag::outln!("{text}"),
        }
    }

    /// The host that answers now.
    pub fn endpoint(&self) -> Option<Arc<Endpoint<T>>> {
        match &self.0.shared.borrow().state {
            State::Ready(e) => Some(e.clone()),
            _ => None,
        }
    }

    /// Reads the routes of the host that runs or is being started again.
    pub fn with_routes<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        match &self.0.shared.borrow().state {
            State::Ready(e) => Some(read(&e.routes)),
            State::Down(r, _) => Some(read(r)),
            State::Idle => None,
        }
    }

    /// The host, once it answers; what is wrong with it after a while.
    pub async fn wait(&self) -> Result<Arc<Endpoint<T>>, String> {
        if let Some(e) = self.endpoint() {
            return Ok(e);
        }
        let mut rx = self.0.shared.subscribe();
        let ready = rx.wait_for(|s| !matches!(s.state, State::Down(..)));
        let _ = tokio::time::timeout(Duration::from_secs(10), ready).await;
        match &self.0.shared.borrow().state {
            State::Ready(e) => Ok(e.clone()),
            State::Down(_, why) => Err(why.clone()),
            State::Idle => Err(format!("the {} host is not running", self.0.label)),
        }
    }

    /// Waits for the end of a host that takes no connections any more: it
    /// exited a moment ago, which its supervisor may not know yet. False
    /// when it is still the one that should answer.
    pub async fn gone(&self, host: &Arc<Endpoint<T>>) -> bool {
        let mut rx = self.0.shared.subscribe();
        let other = rx.wait_for(|s| !matches!(&s.state, State::Ready(e) if Arc::ptr_eq(e, host)));
        tokio::time::timeout(Duration::from_secs(3), other)
            .await
            .is_ok_and(|r| r.is_ok())
    }

    /// Starts a host and lets it take over from the one that runs, which
    /// keeps serving when the new one does not start.
    pub async fn swap(&self, prepare: Prepare<T>) -> Result<Arc<Endpoint<T>>, String> {
        let mut keeper = self.0.keeper.lock().await;
        let running = self.spawn(prepare()?).await?;
        let endpoint = running.endpoint.clone();
        let owner = self.own(State::Ready(endpoint.clone()));
        self.keep(&mut keeper, owner, Some(running), prepare);
        Ok(endpoint)
    }

    /// Starts the host of a production server. One that does not start (its
    /// database is not up yet) is tried again.
    pub async fn start(&self, prepare: Prepare<T>) -> Result<Arc<Endpoint<T>>, String> {
        let mut keeper = self.0.keeper.lock().await;
        let launch = prepare()?;
        let (running, routes) = match self.spawn(launch).await {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some((Arc::new(prepare()?.routes), e))),
        };
        let result = match (&running, &routes) {
            (Some(r), _) => Ok(r.endpoint.clone()),
            (None, Some((_, e))) => Err(e.clone()),
            (None, None) => unreachable!(),
        };
        let owner = self.own(match routes {
            Some((routes, e)) => State::Down(routes, e),
            None => State::Ready(result.clone()?),
        });
        self.keep(&mut keeper, owner, running, prepare);
        result
    }

    fn own(&self, state: State<T>) -> u64 {
        let owner = self.0.count.fetch_add(1, Ordering::SeqCst) + 1;
        self.0.shared.send_replace(Shared { owner, state });
        owner
    }

    /// Changes the state unless a newer host took over.
    fn set(&self, owner: u64, state: State<T>) {
        self.0.shared.send_if_modified(|s| {
            let mine = s.owner == owner;
            if mine {
                s.state = state;
            }
            mine
        });
    }

    fn keep(
        &self,
        keeper: &mut Option<oneshot::Sender<oneshot::Sender<()>>>,
        owner: u64,
        running: Option<Running<T>>,
        prepare: Prepare<T>,
    ) {
        let (tx, rx) = oneshot::channel();
        tokio::spawn(self.clone().supervise(owner, running, prepare, rx));
        // The old host finishes its requests on its own time.
        if let Some(old) = keeper.replace(tx) {
            let _ = old.send(oneshot::channel().0);
        }
    }

    async fn supervise(
        self,
        owner: u64,
        mut running: Option<Running<T>>,
        prepare: Prepare<T>,
        mut stop: oneshot::Receiver<oneshot::Sender<()>>,
    ) {
        const FIRST: Duration = Duration::from_millis(100);
        let mut delay = FIRST;
        let mut said = String::new();
        loop {
            if let Some(mut r) = running.take() {
                let started = Instant::now();
                let status = tokio::select! {
                    s = r.child.wait() => s,
                    done = &mut stop => {
                        stop_child(&mut r.child, r.stdin.take()).await;
                        r.endpoint.remove_socket();
                        if let Ok(done) = done {
                            let _ = done.send(());
                        }
                        return;
                    }
                };
                r.endpoint.remove_socket();
                let why = status.map_or_else(|e| e.to_string(), |s| s.to_string());
                match &self.0.output.news {
                    Some(tell) => tell(HostNews::Exited(why.clone())),
                    None => self.line(
                        &format!(
                            "  [krate] the {} host exited ({why}); restarting",
                            self.0.label
                        ),
                        true,
                    ),
                }
                let why = format!("the {} host exited ({why})", self.0.label);
                self.set(owner, State::Down(r.endpoint.routes.clone(), why));
                if started.elapsed() > Duration::from_secs(30) {
                    delay = FIRST;
                    said.clear();
                }
            }
            let again = async {
                tokio::time::sleep(delay).await;
                self.spawn(prepare()?).await
            };
            tokio::select! {
                r = again => match r {
                    Ok(r) => {
                        self.set(owner, State::Ready(r.endpoint.clone()));
                        running = Some(r);
                        if let Some(tell) = &self.0.output.news {
                            tell(HostNews::Back);
                        }
                    }
                    Err(e) if e != said => {
                        self.line(&format!("  [krate] {e}; trying again"), true);
                        said = e;
                    }
                    Err(_) => {}
                },
                done = &mut stop => {
                    if let Ok(done) = done {
                        let _ = done.send(());
                    }
                    return;
                }
            }
            delay = (delay * 2).min(Duration::from_secs(5));
        }
    }

    /// Stops the host and waits for it to exit.
    pub async fn stop(&self) {
        let keeper = self.0.keeper.lock().await.take();
        self.own(State::Idle);
        if let Some(k) = keeper {
            let (tx, rx) = oneshot::channel();
            if k.send(tx).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(8), rx).await;
            }
        }
    }

    /// Runs the program and waits until it takes requests.
    async fn spawn(&self, launch: Launch<T>) -> Result<Running<T>, String> {
        let label = self.0.label;
        let bin = &launch.program;
        if !bin.is_file() {
            return Err(format!(
                "{} is missing; build the project first",
                bin.display()
            ));
        }
        let mut addr = self.address(launch.ready)?;
        let mut cmd = Command::new(bin);
        cmd.current_dir(&self.0.root)
            .envs(launch.vars.iter().map(|(k, v)| (k, v)))
            .envs((launch.env)(&addr))
            .stdin(match launch.ready {
                Ready::Accepts | Ready::Port => Stdio::null(),
                Ready::Line(_) => Stdio::piped(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut tries = 0;
        let mut child = loop {
            match cmd.spawn() {
                Ok(c) => break c,
                // Another thread's child held the new file while it was
                // written.
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 40 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(e) => return Err(format!("starting {}: {e}", bin.display())),
            }
        };
        let stdin = child.stdin.take();
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
        self.forward(
            BufReader::new(child.stderr.take().expect("piped stderr")).lines(),
            true,
        );
        let ready = async {
            match launch.ready {
                Ready::Line(mark) => {
                    while let Ok(Some(l)) = stdout.next_line().await {
                        match l.strip_prefix(mark) {
                            Some(port) => {
                                if let Addr::Tcp(p) = &mut addr {
                                    *p = port.trim().parse().unwrap_or(0);
                                }
                                return Ok(());
                            }
                            None => self.line(&l, false),
                        }
                    }
                    // Its own message comes first.
                    let status = child.wait().await.map(|s| s.to_string());
                    Err(format!(
                        "the {label} host stopped before it was ready ({})",
                        status.unwrap_or_else(|e| e.to_string())
                    ))
                }
                Ready::Accepts | Ready::Port => loop {
                    if let Ok(Some(st)) = child.try_wait() {
                        return Err(format!("the {label} host exited during startup ({st})"));
                    }
                    if connect(&addr).await.is_ok() {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                },
            }
        };
        let result = tokio::time::timeout(launch.timeout, ready)
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "the {label} host was not ready within {:?} (see its output above)",
                    launch.timeout
                ))
            });
        if let Err(e) = result {
            let _ = child.kill().await;
            return Err(e);
        }
        self.forward(stdout, false);
        Ok(Running {
            child,
            stdin,
            endpoint: Arc::new(Endpoint {
                addr,
                idle: Mutex::default(),
                routes: Arc::new(launch.routes),
            }),
        })
    }

    fn forward(
        &self,
        mut lines: Lines<BufReader<impl AsyncRead + Send + Unpin + 'static>>,
        stderr: bool,
    ) {
        let me = self.clone();
        tokio::spawn(async move {
            while let Ok(Some(l)) = lines.next_line().await {
                me.line(&l, stderr);
            }
        });
    }

    fn address(&self, ready: Ready) -> Result<Addr, String> {
        #[cfg(unix)]
        if !matches!(ready, Ready::Port)
            && let Some(p) = self.socket_path()
        {
            return Ok(Addr::Unix(p));
        }
        Ok(Addr::Tcp(match ready {
            Ready::Accepts | Ready::Port => free_port().ok_or("no free loopback port")?,
            Ready::Line(_) => 0,
        }))
    }

    /// `.krate/run/<name>-<pid>-<n>.sock`, else in a per-project directory of
    /// the temp dir, when the path fits a socket address (Go's limit).
    #[cfg(unix)]
    fn socket_path(&self) -> Option<PathBuf> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "{}-{}-{}.sock",
            self.0.socket,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = &self.0.root;
        let digest = ring::digest::digest(&ring::digest::SHA256, root.to_string_lossy().as_bytes());
        let hex: String = digest.as_ref()[..5]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let dirs = [
            root.join(".krate").join("run"),
            std::env::temp_dir().join(format!("krate-{hex}")),
        ];
        let dir = dirs
            .into_iter()
            .find(|d| d.join(&name).as_os_str().len() <= 100 && private_dir(d))?;
        // Sockets of servers that were killed.
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "sock")
                && std::os::unix::net::UnixStream::connect(&p)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
                && e.metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(60)))
            {
                let _ = std::fs::remove_file(&p);
            }
        }
        Some(dir.join(name))
    }
}

/// A directory only this user can use (Go's privateDir): created 0700,
/// not a symlink, owned by the current user.
#[cfg(unix)]
fn private_dir(dir: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let _ = std::fs::create_dir_all(dir);
    let Ok(m) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if !m.is_dir() || m.uid() != rustix::process::getuid().as_raw() {
        return false;
    }
    m.mode() & 0o077 == 0
        || std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_ok()
}

pub(crate) fn free_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .ok()?
        .local_addr()
        .ok()
        .map(|a| a.port())
}

/// Asks a host to stop: SIGTERM to its group, and its stdin closes. It is
/// killed after five seconds, or at once where it can hear neither.
async fn stop_child(child: &mut Child, stdin: Option<tokio::process::ChildStdin>) {
    let asked = stdin.is_some() || cfg!(unix);
    drop(stdin);
    #[cfg(unix)]
    signal(child, rustix::process::Signal::TERM);
    if asked
        && tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .is_ok()
    {
        return;
    }
    #[cfg(unix)]
    signal(child, rustix::process::Signal::KILL);
    let _ = child.kill().await;
}

#[cfg(unix)]
fn signal(child: &Child, signal: rustix::process::Signal) {
    if let Some(pid) = child
        .id()
        .and_then(|p| rustix::process::Pid::from_raw(p as i32))
    {
        let _ = rustix::process::kill_process_group(pid, signal);
    }
}

type Sender = hyper::client::conn::http1::SendRequest<Body>;

/// A host that takes requests, with its open connections.
pub(crate) struct Endpoint<T> {
    addr: Addr,
    idle: Mutex<Vec<Sender>>,
    pub routes: Arc<T>,
}

/// Connections kept open between requests.
const IDLE_MAX: usize = 256;

impl<T: Send + Sync + 'static> Endpoint<T> {
    pub fn address(&self) -> &Addr {
        &self.addr
    }

    fn remove_socket(&self) {
        #[cfg(unix)]
        if let Addr::Unix(p) = &self.addr {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Sends a request; it is sent once. Only one that never left, because
    /// an idle connection had just closed, goes out on another.
    pub async fn send(
        self: &Arc<Self>,
        mut req: Request<Body>,
    ) -> Result<hyper::Response<Incoming>, SendError> {
        loop {
            let idle = self.idle.lock().expect("idle connections").pop();
            let (mut conn, kept) = match idle {
                Some(c) if c.is_ready() => (c, true),
                Some(_) => continue,
                None => match connect(&self.addr).await {
                    Ok(c) => (c, false),
                    Err(e) => return Err(SendError::Unsent(Box::new(req), e)),
                },
            };
            match conn.try_send_request(req).await {
                Ok(res) => {
                    let me = self.clone();
                    // Free again once the response body was read.
                    tokio::spawn(async move {
                        if conn.ready().await.is_ok() {
                            let mut idle = me.idle.lock().expect("idle connections");
                            if idle.len() < IDLE_MAX {
                                idle.push(conn);
                            }
                        }
                    });
                    return Ok(res);
                }
                Err(mut e) => match e.take_message() {
                    Some(unsent) if kept => req = unsent,
                    _ => return Err(SendError::from(e.into_error())),
                },
            }
        }
    }
}

pub(crate) enum SendError {
    /// The client sent more than `server.maxBodySize`.
    TooLarge,
    /// The host takes no connections. It has seen nothing of the request.
    Unsent(Box<Request<Body>>, String),
    Failed(String),
}

impl From<hyper::Error> for SendError {
    fn from(e: hyper::Error) -> Self {
        let mut at: Option<&(dyn std::error::Error + 'static)> = Some(&e);
        while let Some(x) = at {
            // An io::Error hides the error inside it from `source`.
            let inner = x
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref);
            if x.is::<http_body_util::LengthLimitError>()
                || inner.is_some_and(|i| i.is::<http_body_util::LengthLimitError>())
            {
                return SendError::TooLarge;
            }
            at = x.source();
        }
        SendError::Failed(e.to_string())
    }
}

/// A fresh HTTP/1 connection to a host.
async fn connect(addr: &Addr) -> Result<Sender, String> {
    async fn over<S>(s: S) -> Result<Sender, String>
    where
        S: AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
    {
        let (sender, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(s))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(sender)
    }
    match addr {
        #[cfg(unix)]
        Addr::Unix(p) => {
            over(
                tokio::net::UnixStream::connect(p)
                    .await
                    .map_err(|e| e.to_string())?,
            )
            .await
        }
        Addr::Tcp(port) => {
            let s = tokio::net::TcpStream::connect(("127.0.0.1", *port))
                .await
                .map_err(|e| e.to_string())?;
            let _ = s.set_nodelay(true);
            over(s).await
        }
    }
}

/// Headers of one connection, not of the request.
pub(crate) fn hop_by_hop(n: &str) -> bool {
    matches!(
        n,
        "connection"
            | "proxy-connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}
