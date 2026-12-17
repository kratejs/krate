//! The ISR page cache: rendered pages kept for their revalidate window, then
//! served stale while one background render refreshes them
//! (stale-while-revalidate). Concurrent misses for one key render once.
//! Bounded by entry count and bytes (least recently used go first).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;

/// A cached render.
#[derive(Debug, Clone)]
pub struct Entry {
    pub body: Bytes,
    /// The route pattern it was rendered for (`/posts/[id]/`).
    pub route: String,
    /// The URL path it answers.
    pub path: String,
    pub tags: Vec<String>,
    pub created: Instant,
    pub revalidate: Duration,
}

impl Entry {
    pub fn fresh(&self) -> bool {
        self.created.elapsed() < self.revalidate
    }
}

struct Slot {
    entry: Arc<Entry>,
    used: u64,
}

struct Inner {
    map: HashMap<String, Slot>,
    bytes: usize,
    clock: u64,
    /// Bumped by every invalidation, so a render that started before one
    /// does not store its now outdated result.
    epoch: u64,
}

pub struct IsrCache {
    inner: Mutex<Inner>,
    flights: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    max_entries: usize,
    max_bytes: usize,
}

/// What a lookup found.
pub enum Lookup {
    Fresh(Arc<Entry>),
    Stale(Arc<Entry>),
    Miss,
}

impl IsrCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> IsrCache {
        IsrCache {
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                bytes: 0,
                clock: 0,
                epoch: 0,
            }),
            flights: Mutex::new(HashMap::new()),
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
        }
    }

    pub fn get(&self, key: &str) -> Lookup {
        let mut g = self.inner.lock().expect("isr cache");
        g.clock += 1;
        let clock = g.clock;
        match g.map.get_mut(key) {
            Some(slot) => {
                slot.used = clock;
                if slot.entry.fresh() {
                    Lookup::Fresh(slot.entry.clone())
                } else {
                    Lookup::Stale(slot.entry.clone())
                }
            }
            None => Lookup::Miss,
        }
    }

    /// The invalidation epoch; pass it back to [`IsrCache::put`].
    pub fn epoch(&self) -> u64 {
        self.inner.lock().expect("isr cache").epoch
    }

    /// Stores a render unless an invalidation happened since `epoch`.
    pub fn put(&self, key: String, entry: Entry, epoch: u64) -> bool {
        let size = entry.body.len() + key.len();
        if size > self.max_bytes {
            return false;
        }
        let mut g = self.inner.lock().expect("isr cache");
        if g.epoch != epoch {
            return false;
        }
        g.clock += 1;
        let used = g.clock;
        if let Some(old) = g.map.remove(&key) {
            g.bytes -= old.entry.body.len() + key.len();
        }
        while !g.map.is_empty()
            && (g.map.len() >= self.max_entries || g.bytes + size > self.max_bytes)
        {
            let Some(victim) = g
                .map
                .iter()
                .min_by_key(|(_, s)| s.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(s) = g.map.remove(&victim) {
                g.bytes -= s.entry.body.len() + victim.len();
            }
        }
        g.bytes += size;
        g.map.insert(
            key,
            Slot {
                entry: Arc::new(entry),
                used,
            },
        );
        true
    }

    /// The lock that makes renders of one key single-flight.
    pub fn flight(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut f = self.flights.lock().expect("isr flights");
        // Locks nobody holds or waits on are dropped as the map grows.
        if f.len() > 1024 {
            f.retain(|_, m| Arc::strong_count(m) > 1);
        }
        f.entry(key.to_owned()).or_default().clone()
    }

    /// Drops entries the predicate selects; returns the routes they were for.
    pub fn invalidate(&self, mut pred: impl FnMut(&Entry) -> bool) -> HashSet<String> {
        let mut g = self.inner.lock().expect("isr cache");
        g.epoch += 1;
        let mut routes = HashSet::new();
        let doomed: Vec<String> = g
            .map
            .iter()
            .filter(|(_, s)| pred(&s.entry))
            .map(|(k, _)| k.clone())
            .collect();
        for k in doomed {
            if let Some(s) = g.map.remove(&k) {
                g.bytes -= s.entry.body.len() + k.len();
                routes.insert(s.entry.route.clone());
            }
        }
        routes
    }

    pub fn len(&self) -> usize {
        self.inner.lock().expect("isr cache").map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, body: &str, secs: u64) -> Entry {
        Entry {
            body: Bytes::from(body.to_owned()),
            route: path.to_owned(),
            path: path.to_owned(),
            tags: vec!["t".into()],
            created: Instant::now(),
            revalidate: Duration::from_secs(secs),
        }
    }

    #[test]
    fn fresh_stale_and_bounds() {
        let c = IsrCache::new(2, 1 << 20);
        let e = c.epoch();
        assert!(c.put("a".into(), entry("/a", "1", 60), e));
        assert!(c.put("b".into(), entry("/b", "2", 0), e));
        assert!(matches!(c.get("a"), Lookup::Fresh(_)));
        assert!(matches!(c.get("b"), Lookup::Stale(_)));
        // "a" was used last: "b" goes.
        let _ = c.get("a");
        assert!(c.put("c".into(), entry("/c", "3", 60), e));
        assert!(matches!(c.get("b"), Lookup::Miss));
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn invalidation_wins_over_inflight_render() {
        let c = IsrCache::new(8, 1 << 20);
        let before = c.epoch();
        let routes = c.invalidate(|e| e.tags.iter().any(|t| t == "t"));
        assert!(routes.is_empty());
        assert!(!c.put("a".into(), entry("/a", "1", 60), before));
        assert!(c.put("a".into(), entry("/a", "1", 60), c.epoch()));
        assert_eq!(c.invalidate(|e| e.path == "/a").len(), 1);
        assert!(c.is_empty());
    }

    #[test]
    fn byte_bound() {
        let c = IsrCache::new(100, 10);
        let e = c.epoch();
        assert!(!c.put("big".into(), entry("/x", "0123456789abc", 60), e));
        assert!(c.put("a".into(), entry("/a", "12345", 60), e));
        assert!(c.put("b".into(), entry("/b", "12345", 60), e));
        assert!(c.len() <= 2);
    }
}
