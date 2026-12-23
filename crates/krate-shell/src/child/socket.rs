//! Private addresses between the shell and its children.
//!
//! Unix sockets in a directory only this user can open. On Windows everything
//! uses loopback TCP with a random token instead: neither tokio nor Node, Bun
//! and Deno can use Unix sockets there, and Go children accept both forms.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use http::StatusCode;
use krate_native_platform::{Handler, Request, Response};
use krate_native_proto::transport::{Endpoint, TOKEN_HEADER};

use crate::http1::{self, Io};

/// A Unix socket path must fit into `sun_path`, 104 bytes on macOS.
const MAX_PATH: usize = 100;
/// Room for the names of the sockets in the directory.
const MAX_NAME: usize = 16;

/// The directory of this process's sockets. Removed with the last holder.
#[derive(Debug)]
pub struct RunDir {
    path: PathBuf,
    next: AtomicU32,
}

/// Creates a directory nobody else can look into. Fails when it exists, so
/// that nobody can have prepared it.
fn create_private(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.create(path)
}

impl RunDir {
    pub fn create() -> io::Result<Arc<Self>> {
        let var = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = var("HOME").or_else(|| var("USERPROFILE"));
        let bases = [
            var("XDG_RUNTIME_DIR").map(|d| d.join("krate")),
            var("XDG_CACHE_HOME").map(|d| d.join("krate/native")),
            home.map(|d| d.join(".krate-run")),
            // Shared with other users on Linux, hence last.
            Some(std::env::temp_dir().join("krate-run")),
        ];
        let mut last = io::Error::other("no directory for private sockets");
        for base in bases.into_iter().flatten() {
            // A random name: a crashed process with the same id may have
            // left its directory behind.
            let mut random = [0u8; 4];
            getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
            let name = format!("{}-{:08x}", std::process::id(), u32::from_ne_bytes(random));
            let path = base.join(name);
            if path.as_os_str().len() + 1 + MAX_NAME > MAX_PATH {
                continue;
            }
            match create_private(&path) {
                Ok(()) => {
                    return Ok(Arc::new(Self {
                        path,
                        next: AtomicU32::new(1),
                    }));
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A socket path that was not used before.
    pub fn socket(&self) -> PathBuf {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        self.path.join(format!("{n}.sock"))
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        // Goes only when no other process uses it.
        if let Some(base) = self.path.parent() {
            let _ = std::fs::remove_dir(base);
        }
    }
}

pub fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Connects to an endpoint.
pub async fn connect(to: &Endpoint) -> io::Result<Box<dyn Io>> {
    match to {
        #[cfg(unix)]
        Endpoint::Unix(path) => Ok(Box::new(tokio::net::UnixStream::connect(path).await?)),
        #[cfg(not(unix))]
        Endpoint::Unix(_) => Err(io::Error::from(io::ErrorKind::Unsupported)),
        Endpoint::Tcp { addr, .. } => {
            let stream = tokio::net::TcpStream::connect(addr).await?;
            stream.set_nodelay(true)?;
            Ok(Box::new(stream))
        }
    }
}

fn check(endpoint: Endpoint) -> Arc<http1::Check> {
    Arc::new(move |r: &Request| {
        let token = r.headers.get(TOKEN_HEADER).map(http::HeaderValue::as_bytes);
        (!endpoint.admits(token))
            .then(|| Response::text(StatusCode::UNAUTHORIZED, "unauthorized\n"))
    })
}

/// A private server. Dropping it stops it.
pub struct SdkSocket {
    pub endpoint: Endpoint,
    task: tokio::task::AbortHandle,
}

impl Drop for SdkSocket {
    fn drop(&mut self) {
        self.task.abort();
        if let Endpoint::Unix(path) = &self.endpoint {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Serves `handler` to child processes.
pub async fn sdk_socket(dir: &RunDir, handler: Arc<dyn Handler>) -> io::Result<SdkSocket> {
    #[cfg(unix)]
    {
        let path = dir.socket();
        let listener = tokio::net::UnixListener::bind(&path)?;
        let endpoint = Endpoint::Unix(path);
        let check = check(endpoint.clone());
        let task = tokio::spawn(async move {
            let accept = async || listener.accept().await.map(|(s, _)| s);
            http1::serve(accept, check, handler).await;
        });
        Ok(SdkSocket {
            endpoint,
            task: task.abort_handle(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        tcp_socket(handler).await
    }
}

/// The TCP form, which Windows uses.
#[cfg_attr(unix, allow(dead_code))]
async fn tcp_socket(handler: Arc<dyn Handler>) -> io::Result<SdkSocket> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = Endpoint::Tcp {
        addr: listener.local_addr()?,
        token: new_token()?,
    };
    let check = check(endpoint.clone());
    let task = tokio::spawn(async move {
        let accept = async || listener.accept().await.map(|(s, _)| s);
        http1::serve(accept, check, handler).await;
    });
    Ok(SdkSocket {
        endpoint,
        task: task.abort_handle(),
    })
}
