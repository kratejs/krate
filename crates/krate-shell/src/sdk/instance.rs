//! One running copy of an app. The first one listens on a private address;
//! a later one hands it its command line and stops.
//!
//! On Unix the address is a socket in a directory only the user can enter,
//! the same as in the Go shell. On Windows it is a named pipe, whose first
//! instance only one process can create.

#[cfg(unix)]
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(5);
const MAX_MESSAGE: u64 = 1 << 20;

/// What a later launch was asked to do.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Launch {
    pub args: Vec<String>,
    /// Its working directory, which relative arguments are about.
    pub dir: String,
}

pub type OnLaunch = Arc<dyn Fn(Launch) + Send + Sync>;

/// Holds the address. Dropping it gives it back.
pub struct Instance {
    task: JoinHandle<()>,
    _address: os::Address,
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Eight bytes that name the app.
fn hash(app_id: impl AsRef<[u8]>) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, app_id.as_ref());
    let bytes = &digest.as_ref()[..8];
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Gives a launch to the running copy.
async fn hand_over<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    launch: &Launch,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(launch)?;
    line.push(b'\n');
    let mut stream = BufReader::new(stream);
    let mut answer = String::new();
    timeout(PATIENCE, async {
        stream.get_mut().write_all(&line).await?;
        stream.read_line(&mut answer).await
    })
    .await??;
    if answer == "ok\n" {
        Ok(())
    } else {
        Err(io::Error::other(
            "the running copy of the app did not take the launch",
        ))
    }
}

async fn receive<S: AsyncRead + AsyncWrite + Unpin>(stream: S, on_launch: OnLaunch) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    let mut limited = (&mut stream).take(MAX_MESSAGE);
    let read = timeout(PATIENCE, limited.read_line(&mut line)).await;
    if !matches!(read, Ok(Ok(n)) if n > 0) {
        return;
    }
    let Ok(launch) = serde_json::from_str(&line) else {
        return;
    };
    // The other process stops either way.
    let answer = async {
        stream.get_mut().write_all(b"ok\n").await?;
        stream.get_mut().flush().await
    };
    let _ = timeout(PATIENCE, answer).await;
    on_launch(launch);
}

/// Accepts until the task is stopped.
#[cfg(unix)]
async fn serve<S, F>(mut accept: impl FnMut() -> F + Send, on_launch: OnLaunch)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Future<Output = io::Result<S>> + Send,
{
    loop {
        match accept().await {
            Ok(stream) => drop(tokio::spawn(receive(stream, on_launch.clone()))),
            // Out of file descriptors, for one: it passes.
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Makes this process the running copy of the app, or hands `launch` to the
/// one there is and returns `None`. `dir` replaces the user's directory for
/// sockets, for tests.
pub async fn acquire(
    dir: Option<PathBuf>,
    app_id: &str,
    launch: &Launch,
    on_launch: OnLaunch,
) -> io::Result<Option<Instance>> {
    let address = os::Address::of(dir, app_id)?;
    for _ in 0..100 {
        if let Some(stream) = address.connect().await? {
            return hand_over(stream, launch).await.map(|()| None);
        }
        if let Some(task) = address.listen(on_launch.clone())? {
            return Ok(Some(Instance {
                task,
                _address: address,
            }));
        }
        // Another process was faster; it answers in a moment. (Its lock is not
        // the last word: a copy of the Go shell only has the socket.)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(io::Error::other(format!(
        "no place to listen at {address}, and nobody answers there"
    )))
}

/// Hands `launch` to a copy that listens with [`share`]. False when there is
/// none.
#[cfg(windows)]
pub async fn pass_on(dir: Option<PathBuf>, id: &str, launch: &Launch) -> io::Result<bool> {
    match os::Address::of(dir, id)?.connect().await? {
        Some(stream) => hand_over(stream, launch).await.map(|()| true),
        None => Ok(false),
    }
}

/// Listens next to other copies of the app, any one of which gets a launch.
#[cfg(windows)]
pub fn share(dir: Option<PathBuf>, id: &str, on_launch: OnLaunch) -> io::Result<Instance> {
    let address = os::Address::of(dir, id)?;
    Ok(Instance {
        task: address.share(on_launch)?,
        _address: address,
    })
}

#[cfg(unix)]
mod os {
    use super::{Duration, JoinHandle, OnLaunch, PathBuf, hash, io, serve, timeout};
    use std::fmt;
    use std::fs::File;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::Path;
    use std::sync::{Arc, OnceLock};

    use tokio::net::{UnixListener, UnixStream};

    use crate::sdk::dirs::ensure_private;

    /// The longest path a socket can have on every Unix, with some room.
    const MAX_PATH: usize = 100;

    pub struct Address {
        path: PathBuf,
        /// Held by the process that listens. The system gives it up when the
        /// process ends in any way, which a file alone cannot tell.
        lock: OnceLock<File>,
    }

    impl fmt::Display for Address {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.path.display().fmt(f)
        }
    }

    impl Drop for Address {
        fn drop(&mut self) {
            if self.lock.get().is_some() {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    fn set(name: &str) -> Option<PathBuf> {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    fn fits(path: &Path) -> bool {
        path.as_os_str().len() <= MAX_PATH
    }

    /// A long macOS home may leave no room even for a shortened name.
    /// Use an existing private temp directory without changing its permissions.
    #[cfg(target_os = "macos")]
    fn private_socket(home: &Path, temp: &Path, id: &str) -> io::Result<PathBuf> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};

        if !home.is_absolute() || !temp.is_absolute() {
            return Err(io::Error::other("expected absolute app directories"));
        }
        let temp = krate_diag::paths::canonicalize(temp)?;
        let info = temp.metadata()?;
        if !info.is_dir()
            || info.uid() != rustix::process::getuid().as_raw()
            || info.mode() & 0o077 != 0
        {
            return Err(io::Error::other(
                "no private temporary directory for the app",
            ));
        }
        // Even the primary group may be shared (staff on macOS).
        for ancestor in temp.ancestors().skip(1) {
            let info = ancestor.metadata()?;
            if (info.uid() != 0 && info.uid() != rustix::process::getuid().as_raw())
                || (info.mode() & 0o022 != 0 && info.mode() & 0o1000 == 0)
            {
                return Err(io::Error::other(
                    "other users can replace the temporary directory",
                ));
            }
        }
        // Separate profiles of the same app, even with a shared login.
        let mut key = krate_diag::paths::canonicalize(home)?
            .into_os_string()
            .into_encoded_bytes();
        key.push(0);
        key.extend_from_slice(id.as_bytes());
        let path = temp.join(format!("krate-i-{}.sock", hash(key)));
        if !fits(&path) {
            return Err(io::Error::other("the private socket path is too long"));
        }
        // Only a previous listener can leave a socket and a regular lock file.
        for (leaf, lock) in [(&path, false), (&path.with_extension("sock.lock"), true)] {
            match leaf.symlink_metadata() {
                Ok(m)
                    if m.uid() == info.uid()
                        && (if lock {
                            m.is_file()
                        } else {
                            m.file_type().is_socket()
                        }) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                _ => {
                    return Err(io::Error::other(
                        "unexpected file at the app socket address",
                    ));
                }
            }
        }
        Ok(path)
    }

    /// Never in the shared temporary directory, where another user could
    /// create the socket first.
    pub fn socket(dir: Option<PathBuf>, home: Option<PathBuf>, id: &str) -> io::Result<PathBuf> {
        let clean: String = id
            .chars()
            .map(|c| match c {
                c if c.is_ascii_alphanumeric() || "._-".contains(c) => c,
                _ => '_',
            })
            .collect();
        let short = format!("krate-{}.sock", hash(id));
        let places = [
            dir.as_ref().map(|d| d.join(format!("krate-{clean}.sock"))),
            dir.as_ref().map(|d| d.join(&short)),
            // A sandboxed macOS app has a long cache directory.
            home.as_ref().map(|h| h.join(".krate-run").join(&short)),
        ];
        let Some(path) = places.into_iter().flatten().find(|p| fits(p)) else {
            #[cfg(target_os = "macos")]
            if let Some(home) = home {
                return private_socket(&home, &std::env::temp_dir(), id);
            }
            return Err(io::Error::other(
                "every place for the app's socket is too long",
            ));
        };
        ensure_private(&path.parent().unwrap_or(Path::new("/")).to_path_buf())?;
        Ok(path)
    }

    #[cfg(all(test, target_os = "macos"))]
    #[test]
    fn temporary_sockets_keep_profiles_apart_and_leave_permissions_alone() {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::symlink;

        let root = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .expect("private directory");
        let private = tempfile::tempdir_in(root.path()).expect("session");
        let temp = private.path();
        let a = temp.join("a".repeat(110));
        let b = temp.join("b".repeat(110));
        std::fs::create_dir(&a).expect("first home");
        std::fs::create_dir(&b).expect("second home");
        let alias = temp.join("alias");
        symlink(&a, &alias).expect("home alias");
        set_permissions(temp, Permissions::from_mode(0o700)).expect("private");
        let name = |home: &Path, id| private_socket(home, temp, id).expect("address");
        let path = name(&a, "one");
        assert!(fits(&path));
        assert_eq!(path, name(&alias, "one"));
        assert_ne!(path, name(&b, "one"));
        assert_ne!(path, name(&a, "two"));
        assert!(private_socket(&a, Path::new("relative"), "one").is_err());
        set_permissions(&a, Permissions::from_mode(0o700)).expect("private");
        assert!(
            private_socket(&b, &alias, "one").is_err(),
            "too long after resolution"
        );
        std::fs::write(&path, "keep").expect("unrelated file");
        assert!(private_socket(&a, temp, "one").is_err());
        assert_eq!(std::fs::read(&path).expect("retained"), b"keep");
        std::fs::remove_file(&path).expect("clean up");
        symlink(&a, path.with_extension("sock.lock")).expect("lock alias");
        assert!(private_socket(&a, temp, "one").is_err());
        std::fs::remove_file(path.with_extension("sock.lock")).expect("remove alias");

        // Check the byte limit after canonicalization, including a multibyte name.
        let base = krate_diag::paths::canonicalize(temp).expect("base");
        let used = path.as_os_str().len();
        let at_limit = base.join(format!("九{}", "x".repeat(MAX_PATH - used - 4)));
        let beyond = PathBuf::from(format!("{}x", at_limit.display()));
        for dir in [&at_limit, &beyond] {
            std::fs::create_dir(dir).expect("session");
            set_permissions(dir, Permissions::from_mode(0o700)).expect("private");
        }
        assert_eq!(
            private_socket(&a, &at_limit, "one")
                .expect("fits")
                .as_os_str()
                .len(),
            MAX_PATH
        );
        assert!(private_socket(&a, &beyond, "one").is_err());
        // The same usable address must stop working if the directory is shared.
        assert_eq!(path, name(&a, "one"));
        set_permissions(temp, Permissions::from_mode(0o755)).expect("shared");
        assert!(private_socket(&a, temp, "one").is_err());
        assert_eq!(
            temp.metadata().expect("mode").permissions().mode() & 0o777,
            0o755
        );
    }

    impl Address {
        pub fn of(dir: Option<PathBuf>, id: &str) -> io::Result<Self> {
            let home = set("HOME");
            let cache = if cfg!(target_os = "macos") {
                home.as_ref().map(|h| h.join("Library/Caches"))
            } else {
                set("XDG_CACHE_HOME").or_else(|| home.as_ref().map(|h| h.join(".cache")))
            };
            let dir = dir
                .or_else(|| set("XDG_RUNTIME_DIR"))
                .or_else(|| cache.map(|c| c.join("krate")));
            Ok(Self {
                path: socket(dir, home, id)?,
                lock: OnceLock::new(),
            })
        }

        pub async fn connect(&self) -> io::Result<Option<UnixStream>> {
            match timeout(Duration::from_secs(2), UnixStream::connect(&self.path)).await {
                Ok(Ok(stream)) => Ok(Some(stream)),
                // Nobody, or a file somebody left behind.
                _ => Ok(None),
            }
        }

        pub fn listen(&self, on_launch: OnLaunch) -> io::Result<Option<JoinHandle<()>>> {
            let mut name = self.path.clone().into_os_string();
            name.push(".lock");
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(name)?;
            if lock.try_lock().is_err() {
                return Ok(None);
            }
            // With the lock, a socket that is still there has no owner.
            let _ = std::fs::remove_file(&self.path);
            let listener = UnixListener::bind(&self.path)?;
            let _ = self.lock.set(lock);
            let private = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&self.path, private)?;
            let listener = Arc::new(listener);
            let accept = move || {
                let listener = listener.clone();
                async move { listener.accept().await.map(|(stream, _)| stream) }
            };
            Ok(Some(tokio::spawn(serve(accept, on_launch))))
        }
    }
}

#[cfg(windows)]
mod os {
    use super::{Duration, JoinHandle, OnLaunch, PathBuf, hash, io, receive};
    use std::fmt;

    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };

    /// Every instance of the pipe is taken for the moment.
    const PIPE_BUSY: i32 = 231;

    pub struct Address(String);

    impl fmt::Display for Address {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl Address {
        /// `dir` only makes the name of a test its own. Two users can run the
        /// app side by side, so the name has the user in it.
        pub fn of(dir: Option<PathBuf>, id: &str) -> io::Result<Self> {
            let user = std::env::var("USERNAME").unwrap_or_default();
            let place = dir.unwrap_or_default();
            let name = hash(&format!("{user}\0{}\0{id}", place.display()));
            Ok(Self(format!(r"\\.\pipe\krate-{name}")))
        }

        pub async fn connect(&self) -> io::Result<Option<NamedPipeClient>> {
            for _ in 0..100 {
                match ClientOptions::new().open(&self.0) {
                    Ok(client) => return Ok(Some(client)),
                    Err(e) if e.raw_os_error() == Some(PIPE_BUSY) => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e),
                }
            }
            Err(io::Error::other("the running copy of the app is busy"))
        }

        pub fn listen(&self, on_launch: OnLaunch) -> io::Result<Option<JoinHandle<()>>> {
            let first = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&self.0);
            Ok(first.ok().map(|server| self.serve(server, on_launch)))
        }

        pub fn share(&self, on_launch: OnLaunch) -> io::Result<JoinHandle<()>> {
            let server = ServerOptions::new().create(&self.0)?;
            Ok(self.serve(server, on_launch))
        }

        fn serve(&self, mut server: NamedPipeServer, on_launch: OnLaunch) -> JoinHandle<()> {
            let name = self.0.clone();
            tokio::spawn(async move {
                loop {
                    let connected = server.connect().await;
                    // The next one is there before this one is handed on, so
                    // the name never goes away.
                    let next = loop {
                        match ServerOptions::new().create(&name) {
                            Ok(next) => break next,
                            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                        }
                    };
                    let taken = std::mem::replace(&mut server, next);
                    if connected.is_ok() {
                        tokio::spawn(receive(taken, on_launch.clone()));
                    }
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    fn launch(arg: &str) -> Launch {
        Launch {
            args: vec![arg.into()],
            dir: "/somewhere".into(),
        }
    }

    /// Ends a copy and waits until nobody listens for it any more.
    async fn gone(copy: Instance) {
        let task = copy.task.abort_handle();
        drop(copy);
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_second_copy_hands_its_launch_over() {
        let dir = tempfile::tempdir().expect("a directory");
        let place = || Some(dir.path().to_path_buf());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let on: OnLaunch = Arc::new(move |l| drop(tx.send(l)));
        let nobody: OnLaunch = Arc::new(|_| panic!("only the first copy listens"));
        let first = acquire(place(), "dev.krate.one", &launch("a"), on.clone())
            .await
            .expect("no error")
            .expect("the first copy");
        for n in ["b", "c \u{e9}\n"] {
            let second = acquire(place(), "dev.krate.one", &launch(n), nobody.clone()).await;
            assert!(second.expect("handed over").is_none());
            assert_eq!(rx.recv().await, Some(launch(n)));
        }
        let other = acquire(place(), "dev.krate.two", &launch("d"), nobody.clone()).await;
        assert!(other.expect("no error").is_some(), "another app");
        gone(first).await;
        let next = acquire(place(), "dev.krate.one", &launch("e"), on).await;
        assert!(
            next.expect("no error").is_some(),
            "the address is free again"
        );
    }

    #[tokio::test]
    async fn one_of_many_copies_wins() {
        let dir = tempfile::tempdir().expect("a directory");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let on: OnLaunch = Arc::new(move |l| drop(tx.send(l)));
        let (a, b, c) = (launch("x"), launch("x"), launch("x"));
        let place = || Some(dir.path().to_path_buf());
        let (a, b, c) = tokio::join!(
            acquire(place(), "dev.krate.race", &a, on.clone()),
            acquire(place(), "dev.krate.race", &b, on.clone()),
            acquire(place(), "dev.krate.race", &c, on.clone()),
        );
        let held: Vec<_> = [a, b, c]
            .into_iter()
            .map(|r| r.expect("no error"))
            .collect();
        assert_eq!(held.iter().flatten().count(), 1);
        for _ in 0..2 {
            assert_eq!(rx.recv().await, Some(launch("x")));
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn copies_share_an_address() {
        let dir = tempfile::tempdir().expect("a directory");
        let place = || Some(dir.path().to_path_buf());
        let id = "dev.krate.shared";
        let click = launch("click");
        assert!(!pass_on(place(), id, &click).await.expect("no error"));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let on: OnLaunch = Arc::new(move |l| drop(tx.send(l)));
        let one = share(place(), id, on.clone()).expect("the first");
        let _two = share(place(), id, on).expect("the second");
        for _ in 0..3 {
            assert!(pass_on(place(), id, &click).await.expect("no error"));
            assert_eq!(rx.recv().await, Some(click.clone()));
        }
        gone(one).await;
        assert!(pass_on(place(), id, &click).await.expect("the other one"));
    }

    #[cfg(unix)]
    #[test]
    fn a_long_path_stays_out_of_the_shared_directory() {
        let home = tempfile::Builder::new()
            .prefix("h")
            .tempdir_in(std::env::var_os("HOME").unwrap_or_default())
            .expect("a directory");
        let home = home.path().to_path_buf();
        let long = home.join("d".repeat(90));
        let path = os::socket(Some(long.clone()), Some(home.clone()), "dev.krate.long");
        assert!(path.expect("a place").starts_with(home.join(".krate-run")));
        assert!(!long.exists());
        assert!(os::socket(Some(long), None, "x").is_err(), "not in /tmp");
        let odd = os::socket(Some(home.clone()), None, "a/b c").expect("a place");
        assert_eq!(odd, home.join("krate-a_b_c.sock"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_left_behind_is_no_copy() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("krate-dev.krate.stale.sock");
        drop(std::os::unix::net::UnixListener::bind(&path).expect("bound"));
        assert!(path.exists());
        let on: OnLaunch = Arc::new(|_| {});
        let place = Some(dir.path().to_path_buf());
        let first = acquire(place, "dev.krate.stale", &launch("a"), on).await;
        let first = first.expect("no error").expect("the first copy");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("a socket")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(first);
        assert!(!path.exists());
    }
}
