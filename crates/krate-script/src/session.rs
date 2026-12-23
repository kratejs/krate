//! What a page whose logic is compiled needs of a [`Session`], so that its
//! entries, cookies and storage are those the engine's pages see.

use crate::host::Entry;
use crate::Session;

/// What `history.go` comes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Go {
    pub index: usize,
    pub url: String,
    /// The state object as JSON.
    pub state: String,
    /// The entry belongs to the document that asked: no load.
    pub same_document: bool,
    pub scroll: (f64, f64),
}

impl Session {
    /// `pushState` and `replaceState` of the document `doc`, which is scrolled
    /// to `scroll`.
    pub fn push(&self, doc: u64, url: &str, state: &str, replace: bool, scroll: (f64, f64)) {
        let mut h = self.history.borrow_mut();
        let at = h.index;
        if replace {
            if let Some(e) = h.entries.get_mut(at) {
                e.url = url.to_string();
                e.state = state.to_string();
            }
            return;
        }
        if let Some(e) = h.entries.get_mut(at) {
            e.scroll = scroll;
        }
        h.entries.truncate(at + 1);
        h.entries.push(Entry {
            url: url.to_string(),
            state: state.to_string(),
            doc,
            scroll: (0.0, 0.0),
        });
        h.index = h.entries.len() - 1;
    }

    /// Moves by `delta` entries. An entry of the same document becomes the
    /// current one; another one does when it is entered again.
    pub fn go(&self, doc: u64, delta: i32, scroll: (f64, f64)) -> Option<Go> {
        let mut h = self.history.borrow_mut();
        let index = usize::try_from(h.index as i64 + i64::from(delta)).ok()?;
        let entry = h.entries.get(index)?.clone();
        let at = h.index;
        h.entries[at].scroll = scroll;
        let same_document = entry.doc == doc;
        if same_document {
            h.index = index;
        }
        Some(Go {
            index,
            url: entry.url,
            state: entry.state,
            same_document,
            scroll: entry.scroll,
        })
    }

    /// Where the page of `doc` was scrolled when it was left.
    pub fn leave(&self, doc: u64, scroll: (f64, f64)) {
        let mut h = self.history.borrow_mut();
        let at = h.index;
        if let Some(e) = h.entries.get_mut(at).filter(|e| e.doc == doc) {
            e.scroll = scroll;
        }
    }

    pub fn state(&self) -> Option<String> {
        let h = self.history.borrow();
        h.entries.get(h.index).map(|e| e.state.clone())
    }

    pub fn cookies(&self) -> String {
        let cookies = self.cookies.borrow();
        let text = cookies.iter().map(|(k, v)| {
            if k.is_empty() {
                v.clone()
            } else {
                format!("{k}={v}")
            }
        });
        text.collect::<Vec<_>>().join("; ")
    }

    pub fn set_cookie(&self, text: &str) {
        let mut parts = text.split(';');
        let pair = parts.next().unwrap_or("").trim();
        let (name, value) = match pair.split_once('=') {
            Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
            None => (String::new(), pair.to_string()),
        };
        if name.is_empty() && value.is_empty() {
            return;
        }
        let expired = parts.any(|attribute| {
            let a = attribute.trim().to_ascii_lowercase();
            a == "max-age=0"
                || a.starts_with("max-age=-")
                || a.starts_with("expires=thu, 01 jan 1970")
        });
        let mut cookies = self.cookies.borrow_mut();
        cookies.retain(|(k, _)| *k != name);
        if !expired {
            cookies.push((name, value));
        }
    }
}
