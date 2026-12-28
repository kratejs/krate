//! Addresses of the private endpoints between the shell and its child
//! processes: `unix:<path>` or `tcp:<loopback ip>:<port>?token=<hex>`.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

/// Carries the token on every request of a TCP endpoint.
pub const TOKEN_HEADER: &str = "x-krate-token";
/// Names the token for a child that listens on TCP.
pub const TOKEN_ENV: &str = "KRATE_GOHOST_TOKEN";
/// Tells a child where to listen.
pub const SOCKET_ENV: &str = "KRATE_GOHOST_SOCKET";
/// Tells a child where the shell serves the SDK.
pub const PARENT_ENV: &str = "KRATE_GOHOST_PARENT";

const READY: &str = "ready";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    /// Loopback only. Every request must carry the token.
    Tcp {
        addr: SocketAddr,
        token: String,
    },
}

impl Endpoint {
    pub fn parse(s: &str) -> Result<Self, String> {
        let Some(rest) = s.strip_prefix("tcp:") else {
            let path = s.strip_prefix("unix:").unwrap_or(s);
            if path.is_empty() {
                return Err("empty unix socket path".into());
            }
            return Ok(Self::Unix(path.into()));
        };
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        let addr: SocketAddr = addr
            .parse()
            .map_err(|_| format!("bad tcp address {s:?}: want <loopback ip>:<port>"))?;
        if !addr.ip().is_loopback() {
            return Err(format!("tcp address {s:?} must use a loopback IP address"));
        }
        // Tokens are hexadecimal, so nothing in them is escaped.
        let token = query
            .split('&')
            .find_map(|p| p.strip_prefix("token="))
            .unwrap_or_default();
        Ok(Self::Tcp {
            addr,
            token: token.into(),
        })
    }

    /// Whether a request that carries `got` may pass. An endpoint without a
    /// token lets nothing through over TCP.
    pub fn admits(&self, got: Option<&[u8]>) -> bool {
        match self {
            Self::Unix(_) => true,
            Self::Tcp { token, .. } => {
                !token.is_empty() && got.is_some_and(|g| constant_time_eq(g, token.as_bytes()))
            }
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unix(path) => write!(f, "unix:{}", path.display()),
            Self::Tcp { addr, token } if token.is_empty() => write!(f, "tcp:{addr}"),
            Self::Tcp { addr, token } => write!(f, "tcp:{addr}?token={token}"),
        }
    }
}

/// Compares without leaking through timing where the first difference is.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let diff = a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y));
    a.len() == b.len() && std::hint::black_box(diff) == 0
}

/// A child's announcement that it listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ready {
    /// On the socket it was given.
    AsAsked,
    /// On a port of its choice.
    Tcp(SocketAddr),
}

/// Reads a `ready` or `ready tcp:<addr>` line; any other line is a log line.
pub fn parse_ready(line: &str) -> Option<Ready> {
    if line == READY {
        return Some(Ready::AsAsked);
    }
    let addr = line.strip_prefix(READY)?.strip_prefix(' ')?;
    match Endpoint::parse(addr) {
        Ok(Endpoint::Tcp { addr, .. }) => Some(Ready::Tcp(addr)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_round_trip() {
        for s in [
            "unix:/run/user/1/k.sock",
            "tcp:127.0.0.1:4100?token=ab12",
            "tcp:[::1]:80",
        ] {
            assert_eq!(Endpoint::parse(s).expect(s).to_string(), s);
        }
        assert_eq!(
            Endpoint::parse("/a b/k.sock"),
            Ok(Endpoint::Unix("/a b/k.sock".into()))
        );
        for bad in [
            "",
            "unix:",
            "tcp:",
            "tcp:localhost:1",
            "tcp:10.0.0.1:80",
            "tcp:127.0.0.1:99999",
        ] {
            assert!(Endpoint::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tcp_needs_its_token() {
        let ep = Endpoint::parse("tcp:127.0.0.1:1?token=ab12").expect("address");
        assert!(ep.admits(Some(b"ab12")));
        assert!(!ep.admits(Some(b"ab13")) && !ep.admits(Some(b"ab1")) && !ep.admits(None));
        let open = Endpoint::parse("tcp:127.0.0.1:1").expect("address");
        assert!(
            !open.admits(Some(b"")) && !open.admits(None),
            "no token admits nobody"
        );
        assert!(Endpoint::Unix("/x".into()).admits(None));
    }

    #[test]
    fn ready_lines() {
        assert_eq!(parse_ready("ready"), Some(Ready::AsAsked));
        let addr = "127.0.0.1:4".parse().expect("address");
        assert_eq!(parse_ready("ready tcp:127.0.0.1:4"), Some(Ready::Tcp(addr)));
        for log in [
            "ready!",
            "already",
            "ready tcp:10.0.0.1:4",
            "ready unix:/x",
            "",
        ] {
            assert_eq!(parse_ready(log), None, "{log}");
        }
    }
}
