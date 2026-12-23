//! What the programs of Krate have in common: the private address they listen
//! on, and when they end.

use tokio::sync::watch;

pub(crate) enum Listener {
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
    Tcp(tokio::net::TcpListener),
}

pub(crate) trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Io for T {}

impl Listener {
    /// A port of this machine that the system picks.
    pub async fn loopback() -> std::io::Result<(Listener, u16)> {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = l.local_addr()?.port();
        Ok((Listener::Tcp(l), port))
    }

    pub async fn accept(&self) -> std::io::Result<Box<dyn Io>> {
        Ok(match self {
            #[cfg(unix)]
            Listener::Unix(l) => Box::new(l.accept().await?.0),
            Listener::Tcp(l) => {
                let s = l.accept().await?.0;
                let _ = s.set_nodelay(true);
                Box::new(s)
            }
        })
    }
}

/// Changes once stdin ends, which is when the parent process is gone.
pub(crate) fn parent_gone() -> watch::Receiver<bool> {
    let (gone, out) = watch::channel(false);
    // A blocking read: tokio's stdin would hold the shutdown.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        let _ = gone.send(true);
    });
    out
}

#[cfg(unix)]
pub(crate) async fn terminated() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut s) => {
            s.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}

/// Elsewhere the parent closes stdin.
#[cfg(not(unix))]
pub(crate) async fn terminated() {
    std::future::pending().await
}
