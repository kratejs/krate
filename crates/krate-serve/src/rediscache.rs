//! The shared cache (`cache: { adapter: "redis", url }`, Go's
//! revalidate_host.go SetCache and internal/rediscache). The sidecar gets
//! the cache spec in `KRATE_CACHE` and keeps its data cache in Redis; the
//! host joins the `<prefix>c:invalidate` channel: every revalidation it
//! applies is published there, and other instances' revalidations are
//! applied to its own in-memory caches. After a lost connection everything
//! in memory may be stale, so it is all dropped.
//!
//! A minimal RESP client over TCP (no TLS: `rediss://` is refused).

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Where the bus connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub addr: String,
    pub username: String,
    pub password: String,
    pub db: u32,
    pub timeout: Duration,
}

/// Go's rediscache.ParseURL.
pub fn parse_url(raw: &str) -> Result<Options, String> {
    let (scheme, rest) = raw
        .split_once("://")
        .ok_or_else(|| format!("invalid cache URL {raw:?}"))?;
    match scheme {
        "redis" => {}
        "rediss" => return Err(
            "rediss:// (TLS) is not supported by krate-rs yet; use redis:// on a private network"
                .into(),
        ),
        s => {
            return Err(format!(
                "unsupported cache URL scheme {s:?} (want redis:// or rediss://)"
            ));
        }
    }
    let (auth_host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (auth, hostport) = match auth_host.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, auth_host),
    };
    let (user, pass) = match auth {
        Some(a) => match a.split_once(':') {
            Some((u, p)) => (u.to_owned(), crate::url::decode(p)),
            None => (a.to_owned(), String::new()),
        },
        None => (String::new(), String::new()),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || hostport.starts_with('[') => (h, p),
        _ => (hostport, ""),
    };
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    let port = if port.is_empty() { "6379" } else { port };
    let db = match path.split(['?', '#']).next().unwrap_or("") {
        "" => 0,
        p => p
            .parse()
            .map_err(|_| format!("invalid cache URL database {p:?}"))?,
    };
    Ok(Options {
        addr: format!("{host}:{port}"),
        username: user,
        password: pass,
        db,
        timeout: Duration::from_secs(5),
    })
}

/// A reply.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Text(String),
    Int(i64),
    Nil,
    Array(Vec<Reply>),
}

fn command(args: &[&str]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        out.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
        out.extend_from_slice(a.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out
}

async fn read_reply<R: AsyncBufReadExt + Unpin>(r: &mut R) -> Result<Reply, String> {
    let mut line = String::new();
    if r.read_line(&mut line).await.map_err(|e| e.to_string())? == 0 {
        return Err("connection closed".into());
    }
    let line = line.trim_end_matches(['\r', '\n']);
    let (kind, rest) = line.split_at(line.len().min(1));
    match kind {
        "+" => Ok(Reply::Text(rest.to_owned())),
        "-" => Err(format!("redis: {rest}")),
        ":" => rest.parse().map(Reply::Int).map_err(|e| e.to_string()),
        "$" => {
            let n: i64 = rest.parse().map_err(|_| "bad bulk length")?;
            if n < 0 {
                return Ok(Reply::Nil);
            }
            let mut buf = vec![0u8; n as usize + 2];
            r.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
            buf.truncate(n as usize);
            Ok(Reply::Text(String::from_utf8_lossy(&buf).into_owned()))
        }
        "*" => {
            let n: i64 = rest.parse().map_err(|_| "bad array length")?;
            let mut items = Vec::new();
            for _ in 0..n.max(0) {
                items.push(Box::pin(read_reply(r)).await?);
            }
            Ok(Reply::Array(items))
        }
        _ => Err(format!("unexpected reply {line:?}")),
    }
}

pub(crate) struct Conn {
    r: BufReader<tokio::net::tcp::OwnedReadHalf>,
    w: tokio::net::tcp::OwnedWriteHalf,
}

impl Conn {
    pub(crate) async fn dial(o: &Options) -> Result<Conn, String> {
        let s = tokio::time::timeout(o.timeout, TcpStream::connect(&o.addr))
            .await
            .map_err(|_| format!("connecting to {}: timed out", o.addr))?
            .map_err(|e| format!("connecting to {}: {e}", o.addr))?;
        let (r, w) = s.into_split();
        let mut c = Conn {
            r: BufReader::new(r),
            w,
        };
        if !o.password.is_empty() {
            if o.username.is_empty() {
                c.call(&["AUTH", &o.password]).await?;
            } else {
                c.call(&["AUTH", &o.username, &o.password]).await?;
            }
        }
        if o.db != 0 {
            c.call(&["SELECT", &o.db.to_string()]).await?;
        }
        Ok(c)
    }

    async fn send(&mut self, args: &[&str]) -> Result<(), String> {
        self.w
            .write_all(&command(args))
            .await
            .map_err(|e| e.to_string())
    }

    pub(crate) async fn call(&mut self, args: &[&str]) -> Result<Reply, String> {
        self.send(args).await?;
        read_reply(&mut self.r).await
    }
}

/// The invalidation channel of a shared cache.
pub struct Bus {
    opts: Options,
    channel: String,
    /// This instance, so it skips its own messages.
    pub instance: String,
}

impl Bus {
    pub fn new(opts: Options, prefix: &str) -> Bus {
        let prefix = if prefix.is_empty() { "krate:" } else { prefix };
        let mut id = [0u8; 8];
        let _ = getrandom::fill(&mut id);
        Bus {
            opts,
            channel: format!("{prefix}c:invalidate"),
            instance: id.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }

    /// Sends a message to every instance (a connection per call:
    /// revalidations are rare).
    pub async fn publish(&self, msg: &str) -> Result<(), String> {
        let mut c = Conn::dial(&self.opts).await?;
        tokio::time::timeout(self.opts.timeout, c.call(&["PUBLISH", &self.channel, msg]))
            .await
            .map_err(|_| "publishing: timed out".to_owned())??;
        Ok(())
    }

    /// Sends every message to `out` until the task is dropped; after a lost
    /// connection it reconnects with backoff and sends "*".
    pub async fn subscribe(&self, out: tokio::sync::mpsc::UnboundedSender<String>) {
        let mut delay = Duration::from_millis(200);
        let mut first = true;
        loop {
            let conn = match Conn::dial(&self.opts).await {
                Ok(mut c) => c.send(&["SUBSCRIBE", &self.channel]).await.map(|_| c),
                Err(e) => Err(e),
            };
            let mut c = match conn {
                Ok(c) => c,
                Err(e) => {
                    if first {
                        krate_diag::errln!("  [krate] shared cache: {e}");
                    }
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(5));
                    continue;
                }
            };
            delay = Duration::from_millis(200);
            if !first {
                let _ = out.send("*".to_owned());
            }
            first = false;
            while let Ok(reply) = read_reply(&mut c.r).await {
                if let Reply::Array(parts) = reply
                    && let [Reply::Text(kind), _, Reply::Text(msg)] = parts.as_slice()
                    && kind == "message"
                {
                    let _ = out.send(msg.clone());
                }
            }
            tokio::time::sleep(delay).await;
        }
    }
}

/// The spec the sidecar's data cache reads from `KRATE_CACHE`, when the
/// cache is shared.
pub fn cache_env(c: &krate_config::model::CacheConfig) -> Option<String> {
    if c.adapter.is_empty() || c.adapter == "memory" {
        return None;
    }
    let url = cache_url(c);
    Some(
        serde_json::json!({
            "adapter": c.adapter,
            "url": url,
            "prefix": c.prefix,
            "timeoutMs": c.timeout_ms,
            "ttlSeconds": c.ttl_seconds,
            "options": c.options.0.as_ref().map(|m| {
                m.iter().map(|(k, v)| (k.clone(), any_json(v))).collect::<serde_json::Map<_, _>>()
            }).unwrap_or_default(),
        })
        .to_string(),
    )
}

fn any_json(v: &krate_config::gotype::Any) -> serde_json::Value {
    use krate_config::gotype::Any;
    match v {
        Any::Bool(b) => (*b).into(),
        Any::Number(n) => {
            serde_json::Number::from_f64(*n).map_or(serde_json::Value::Null, Into::into)
        }
        Any::String(s) => s.clone().into(),
        Any::Array(a) => a.iter().map(any_json).collect(),
        Any::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), any_json(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        #[allow(unreachable_patterns)]
        _ => serde_json::Value::Null,
    }
}

/// `cache.url`, else the variable `cache.urlEnv` names, else
/// `KRATE_CACHE_URL`.
pub fn cache_url(c: &krate_config::model::CacheConfig) -> String {
    let env = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    if !c.url.is_empty() {
        return c.url.clone();
    }
    (!c.url_env.is_empty())
        .then(|| env(&c.url_env))
        .flatten()
        .or_else(|| env("KRATE_CACHE_URL"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_parse_as_go() {
        let o = parse_url("redis://user:p%40ss@cache.test:6380/2").unwrap();
        assert_eq!(o.addr, "cache.test:6380");
        assert_eq!(
            (o.username.as_str(), o.password.as_str(), o.db),
            ("user", "p@ss", 2)
        );
        assert_eq!(parse_url("redis://").unwrap().addr, "127.0.0.1:6379");
        assert!(parse_url("rediss://x").is_err());
        assert!(parse_url("http://x").is_err());
    }

    #[tokio::test]
    async fn replies_parse() {
        let data = b"*3\r\n$7\r\nmessage\r\n$3\r\nchn\r\n$5\r\nhello\r\n:1\r\n$-1\r\n";
        let mut r = BufReader::new(&data[..]);
        let v = read_reply(&mut r).await.unwrap();
        assert_eq!(
            v,
            Reply::Array(vec![
                Reply::Text("message".into()),
                Reply::Text("chn".into()),
                Reply::Text("hello".into())
            ])
        );
        assert_eq!(read_reply(&mut r).await.unwrap(), Reply::Int(1));
        assert_eq!(read_reply(&mut r).await.unwrap(), Reply::Nil);
        assert_eq!(
            command(&["PUBLISH", "c", "m"]),
            b"*3\r\n$7\r\nPUBLISH\r\n$1\r\nc\r\n$1\r\nm\r\n"
        );
    }
}
