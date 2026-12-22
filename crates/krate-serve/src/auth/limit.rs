//! Fixed-window rate limits for the auth endpoints
//! (packages/auth/src/ratelimit.ts), counted in memory and, when the app has
//! a Redis cache, in Redis for all its instances.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ring::digest;

use crate::rediscache::{Conn, Options, Reply};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub allowed: bool,
    /// Seconds until the window ends; 0 when allowed.
    pub retry_after: u64,
}

const ALLOWED: Outcome = Outcome {
    allowed: true,
    retry_after: 0,
};

fn refused(left: Duration) -> Outcome {
    Outcome {
        allowed: false,
        retry_after: (left.as_millis().div_ceil(1000) as u64).max(1),
    }
}

/// Keys are hashed: they hold emails and addresses, and this bounds them.
type KeyHash = [u8; 32];

fn hash(key: &str) -> KeyHash {
    let d = digest::digest(&digest::SHA256, key.as_bytes());
    d.as_ref().try_into().expect("a 32 byte hash")
}

struct Bucket {
    count: u32,
    reset: Instant,
}

const SHARDS: usize = 64;
/// Buckets per shard (64 shards: about a million addresses).
const SHARD_CAP: usize = 16 * 1024;

#[derive(Default)]
struct Shard {
    buckets: HashMap<KeyHash, Bucket>,
    swept: Option<Instant>,
}

impl Shard {
    /// Drops ended windows, at most once a second.
    fn sweep(&mut self, now: Instant) {
        if self
            .swept
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(1))
        {
            self.buckets.retain(|_, b| b.reset > now);
            self.swept = Some(now);
        }
    }

    /// Makes room for one more: of a few buckets the least used, so a flood
    /// of new keys does not lift the limit of one being attacked.
    fn evict(&mut self) {
        let victim = self
            .buckets
            .iter()
            .take(16)
            .min_by_key(|(_, b)| b.count)
            .map(|(k, _)| *k);
        if let Some(k) = victim {
            self.buckets.remove(&k);
        }
    }
}

struct Memory(Vec<Mutex<Shard>>);

impl Memory {
    fn new() -> Memory {
        Memory((0..SHARDS).map(|_| Mutex::default()).collect())
    }

    fn consume(&self, key: &KeyHash, max: f64, window: Duration, now: Instant) -> Outcome {
        let mut shard = self.0[usize::from(key[0]) % SHARDS]
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(b) = shard.buckets.get_mut(key)
            && b.reset > now
        {
            b.count = b.count.saturating_add(1);
            return if f64::from(b.count) > max {
                refused(b.reset - now)
            } else {
                ALLOWED
            };
        }
        if shard.buckets.len() >= SHARD_CAP {
            shard.sweep(now);
            if shard.buckets.len() >= SHARD_CAP {
                shard.evict();
            }
        }
        shard.buckets.insert(
            *key,
            Bucket {
                count: 1,
                reset: now + window,
            },
        );
        // The first attempt of a window always counts as allowed, as in the
        // package.
        ALLOWED
    }
}

/// The package's script (packages/auth/src/redis.ts).
const SCRIPT: &str = "local n = redis.call('INCR', KEYS[1])
local ttl = redis.call('PTTL', KEYS[1])
if ttl < 0 then
  redis.call('PEXPIRE', KEYS[1], ARGV[1])
  ttl = tonumber(ARGV[1])
end
return {n, ttl}";

/// Idle connections kept.
const POOL: usize = 8;
/// How long an attempt waits for Redis.
const REDIS_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a failed Redis is left alone.
const REDIS_PAUSE: Duration = Duration::from_secs(1);

struct Redis {
    opts: Options,
    prefix: String,
    idle: Mutex<Vec<Conn>>,
    /// Bounds the connections a flood opens.
    slots: tokio::sync::Semaphore,
    paused: Mutex<Option<Instant>>,
}

impl Redis {
    async fn eval(&self, key: &str, window: &str) -> Result<(i64, i64), String> {
        let _slot = self.slots.acquire().await.map_err(|e| e.to_string())?;
        let args = ["EVAL", SCRIPT, "1", key, window];
        let idle = self.idle.lock().ok().and_then(|mut v| v.pop());
        let (conn, reply) = match idle {
            // The server may have closed it since: then a new one is used.
            Some(mut c) => match c.call(&args).await {
                Ok(r) => (c, r),
                Err(_) => self.dial(&args).await?,
            },
            None => self.dial(&args).await?,
        };
        let Reply::Array(items) = &reply else {
            return Err("unexpected reply".into());
        };
        let [Reply::Int(n), Reply::Int(ttl)] = items.as_slice() else {
            return Err("unexpected reply".into());
        };
        let out = (*n, *ttl);
        if let Ok(mut idle) = self.idle.lock()
            && idle.len() < POOL
        {
            idle.push(conn);
        }
        Ok(out)
    }

    async fn dial(&self, args: &[&str]) -> Result<(Conn, Reply), String> {
        let mut c = Conn::dial(&self.opts).await?;
        let r = c.call(args).await?;
        Ok((c, r))
    }

    /// None when Redis did not answer.
    async fn consume(&self, key: &KeyHash, max: f64, window: Duration) -> Option<Outcome> {
        if let Ok(p) = self.paused.lock()
            && p.is_some_and(|until| until > Instant::now())
        {
            return None;
        }
        let name: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let name = format!("{}{name}", self.prefix);
        let ms = window.as_millis().max(1).to_string();
        let got = tokio::time::timeout(REDIS_TIMEOUT, self.eval(&name, &ms))
            .await
            .unwrap_or_else(|_| Err("timed out".into()));
        match got {
            Ok((n, _)) if n as f64 <= max => Some(ALLOWED),
            Ok((_, ttl)) => Some(refused(Duration::from_millis(ttl.max(0) as u64))),
            Err(e) => {
                krate_diag::errln!("  [krate] auth rate limit: {e}; counting in this process");
                if let Ok(mut p) = self.paused.lock() {
                    *p = Some(Instant::now() + REDIS_PAUSE);
                }
                None
            }
        }
    }
}

/// The limiter every sidecar worker shares.
pub struct Limiter {
    memory: Memory,
    redis: Option<Redis>,
}

impl Limiter {
    /// `redis` is the shared cache's server and key prefix.
    pub fn new(redis: Option<(Options, String)>) -> Limiter {
        Limiter {
            memory: Memory::new(),
            redis: redis.map(|(opts, prefix)| Redis {
                opts,
                prefix: format!("{prefix}auth:rl:"),
                idle: Mutex::default(),
                slots: tokio::sync::Semaphore::new(32),
                paused: Mutex::default(),
            }),
        }
    }

    /// Records an attempt; whether it is within `max` per window (seconds).
    pub async fn consume(&self, key: &str, max: f64, window: f64) -> Outcome {
        let window = Duration::try_from_secs_f64(window)
            .unwrap_or(Duration::from_secs(60))
            .min(Duration::from_secs(7 * 24 * 3600));
        let key = hash(key);
        // This process's count first: a flood it already refuses never
        // reaches Redis, and it holds when Redis is away.
        let here = self.memory.consume(&key, max, window, Instant::now());
        if !here.allowed {
            return here;
        }
        match &self.redis {
            Some(r) => r.consume(&key, max, window).await.unwrap_or(here),
            None => here,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_window_allows_max_attempts_then_reopens() {
        let m = Memory::new();
        let (k, t) = (hash("credentials:ip:1.2.3.4"), Instant::now());
        for _ in 0..3 {
            assert_eq!(m.consume(&k, 3.0, MINUTE, t), ALLOWED);
        }
        let r = m.consume(&k, 3.0, MINUTE, t + Duration::from_millis(500));
        assert_eq!((r.allowed, r.retry_after), (false, 60));
        assert!(m.consume(&hash("other"), 3.0, MINUTE, t).allowed);
        assert!(m.consume(&k, 3.0, MINUTE, t + MINUTE).allowed);
    }

    #[test]
    fn a_flood_of_keys_is_bounded_and_keeps_the_attacked_one() {
        let m = Memory::new();
        let t = Instant::now();
        let mut hot = hash("hot");
        hot[0] = 0;
        for _ in 0..50 {
            m.consume(&hot, 5.0, MINUTE, t);
        }
        for i in 0..SHARD_CAP + 2000 {
            let mut k = hash(&i.to_string());
            k[0] = 0;
            m.consume(&k, 5.0, MINUTE, t);
        }
        let len = m.0[0].lock().unwrap().buckets.len();
        assert!(len <= SHARD_CAP, "{len}");
        assert!(!m.consume(&hot, 5.0, MINUTE, t).allowed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_attempts_are_all_counted() {
        let l = Arc::new(Limiter::new(None));
        let tasks: Vec<_> = (0..200)
            .map(|_| {
                let l = l.clone();
                tokio::spawn(async move { l.consume("k", 20.0, 60.0).await.allowed })
            })
            .collect();
        let mut allowed = 0;
        for t in tasks {
            allowed += usize::from(t.await.unwrap());
        }
        assert_eq!(allowed, 20);
    }

    /// Answers EVAL like the script would, for every key as one counter.
    async fn stub(count: Arc<AtomicUsize>, reply: &'static str) -> Options {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let count = count.clone();
                tokio::spawn(async move {
                    let (r, mut w) = s.into_split();
                    let mut r = BufReader::new(r);
                    let mut line = String::new();
                    while r.read_line(&mut line).await.is_ok_and(|n| n > 0) {
                        let n: usize = line.trim()[1..].parse().unwrap();
                        let mut args = Vec::new();
                        for _ in 0..n {
                            line.clear();
                            r.read_line(&mut line).await.unwrap();
                            let len: usize = line.trim()[1..].parse().unwrap();
                            let mut b = vec![0; len + 2];
                            r.read_exact(&mut b).await.unwrap();
                            args.push(String::from_utf8(b[..len].to_vec()).unwrap());
                        }
                        line.clear();
                        assert_eq!((args[0].as_str(), args[2].as_str()), ("EVAL", "1"));
                        assert!(args[3].starts_with("app:auth:rl:") && !args[3].contains('@'));
                        let n = count.fetch_add(1, Ordering::SeqCst) + 1;
                        let out = reply.replace("N", &n.to_string());
                        w.write_all(out.as_bytes()).await.unwrap();
                    }
                });
            }
        });
        crate::rediscache::parse_url(&format!("redis://{addr}")).unwrap()
    }

    #[tokio::test]
    async fn instances_share_a_limit_through_redis() {
        let count = Arc::new(AtomicUsize::new(0));
        let opts = stub(count.clone(), "*2\r\n:N\r\n:4200\r\n").await;
        let a = Limiter::new(Some((opts.clone(), "app:".into())));
        let b = Limiter::new(Some((opts, "app:".into())));
        let key = "credentials:id:ada@example.test";
        assert!(a.consume(key, 2.0, 60.0).await.allowed);
        assert!(b.consume(key, 2.0, 60.0).await.allowed);
        let r = a.consume(key, 2.0, 60.0).await;
        assert_eq!((r.allowed, r.retry_after), (false, 5));
        // Refused here from now on: Redis is not asked again.
        assert!(!a.consume(key, 2.0, 60.0).await.allowed);
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn the_limit_holds_without_redis() {
        for reply in [None, Some("-ERR no scripts\r\n"), Some("+OK\r\n")] {
            let opts = match reply {
                Some(r) => stub(Arc::default(), r).await,
                // Nothing listens on a port just given back.
                None => {
                    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                    let addr = l.local_addr().unwrap();
                    crate::rediscache::parse_url(&format!("redis://{addr}")).unwrap()
                }
            };
            let l = Limiter::new(Some((opts, "app:".into())));
            assert!(l.consume("k", 1.0, 60.0).await.allowed);
            assert!(!l.consume("k", 1.0, 60.0).await.allowed, "{reply:?}");
        }
    }
}
