//! The ids of windows and views, and who holds them.
//!
//! An id is also the key of a permission scope, so it may have one holder
//! only, from the moment it is chosen. [`Claim`] is that hold: it is taken in
//! one step, and dropping it gives the id and its scope back.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use krate_native_platform::{ViewRef, WindowRef};
use krate_native_proto::HostError;
use krate_native_proto::permission::PermissionSet;
use serde::Serialize;

/// One open view. The primary view of a window has the window's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewInfo {
    pub id: Arc<str>,
    pub window: Arc<str>,
    pub primary: bool,
    /// It shows a page of the web, which has nothing to ask of the shell.
    #[serde(skip)]
    pub remote: bool,
    /// The pages beside it have not made room yet, so nobody hears of it.
    #[serde(skip)]
    pub coming: bool,
    #[serde(skip)]
    pub view: ViewRef,
    #[serde(skip)]
    pub on: WindowRef,
}

#[derive(Default)]
struct Table {
    /// In the order they were opened.
    views: Vec<ViewInfo>,
    by_ref: HashMap<ViewRef, Arc<str>>,
    claimed: HashSet<Arc<str>>,
    next: u64,
}

impl Table {
    fn taken(&self, id: &str) -> bool {
        self.claimed.contains(id) || self.views.iter().any(|v| *v.id == *id)
    }
}

pub struct Windows {
    table: Mutex<Table>,
    permissions: PermissionSet,
}

impl Windows {
    pub fn new(permissions: PermissionSet) -> Arc<Self> {
        Arc::new(Self {
            table: Mutex::default(),
            permissions,
        })
    }

    pub fn permissions(&self) -> &PermissionSet {
        &self.permissions
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `id`, unless a window, a view or another claim has it.
    pub fn claim(self: &Arc<Self>, id: &str) -> Option<Claim> {
        let mut table = self.table();
        if table.taken(id) {
            return None;
        }
        let id: Arc<str> = id.into();
        table.claimed.insert(id.clone());
        Some(Claim {
            id,
            windows: self.clone(),
            held: true,
            remote: false,
        })
    }

    /// Takes the next free id with this prefix: `w1`, `w2` and so on.
    pub fn claim_next(self: &Arc<Self>, prefix: &str) -> Claim {
        loop {
            let n = {
                let mut table = self.table();
                table.next += 1;
                table.next
            };
            if let Some(claim) = self.claim(&format!("{prefix}{n}")) {
                return claim;
            }
        }
    }

    /// The id of a view the platform names.
    pub fn id_of(&self, view: ViewRef) -> Option<Arc<str>> {
        self.table().by_ref.get(&view).cloned()
    }

    pub fn find(&self, id: &str) -> Option<ViewInfo> {
        self.table().views.iter().find(|v| *v.id == *id).cloned()
    }

    /// All views, also those that nobody has heard of.
    pub fn views(&self) -> Vec<ViewInfo> {
        self.table().views.clone()
    }

    /// The views the app may know.
    pub fn listed(&self) -> Vec<ViewInfo> {
        let table = self.table();
        table.views.iter().filter(|v| !v.coming).cloned().collect()
    }

    /// The pages have made room for a view.
    pub fn list(&self, view: ViewRef) {
        let mut table = self.table();
        if let Some(v) = table.views.iter_mut().find(|v| v.view == view) {
            v.coming = false;
        }
    }

    fn remove(&self, gone: impl Fn(&ViewInfo) -> bool) {
        let mut table = self.table();
        let mut ids = Vec::new();
        table.views.retain(|v| {
            let keep = !gone(v);
            if !keep {
                ids.push((v.id.clone(), v.view));
            }
            keep
        });
        for (id, view) in ids {
            table.by_ref.remove(&view);
            // Still under the lock: nobody can take the id before its scope
            // is forgotten.
            self.permissions.unscope(&id);
        }
    }

    /// Forgets a window that closed, with all its views.
    pub fn window_closed(&self, window: WindowRef) {
        self.remove(|v| v.on == window);
    }

    pub fn view_closed(&self, view: ViewRef) {
        self.remove(|v| v.view == view);
    }
}

/// An id that is held but not in use yet.
#[must_use = "dropping a claim releases the id"]
pub struct Claim {
    id: Arc<str>,
    windows: Arc<Windows>,
    held: bool,
    remote: bool,
}

impl Claim {
    pub fn id(&self) -> &Arc<str> {
        &self.id
    }

    /// Limits what the id's holder may do; see
    /// [`PermissionSet::scope_child`].
    pub fn scope<S: AsRef<str>>(
        &self,
        opener: &str,
        list: Option<&[S]>,
    ) -> Result<bool, HostError> {
        self.windows.permissions.scope_child(opener, &self.id, list)
    }

    /// Takes every permission from the id, for a page of the web.
    pub fn for_web(mut self, opener: &str) -> Result<Self, HostError> {
        let nothing: [&str; 0] = [];
        self.scope(opener, Some(&nothing))?;
        self.remote = true;
        Ok(self)
    }

    /// Hands the id to a window's primary view.
    pub fn open_window(self, on: WindowRef, view: ViewRef) {
        let window = self.id.clone();
        self.register(window, on, view, true);
    }

    /// Hands the id to another view of the window `window`, which is listed
    /// after [`Windows::list`].
    pub fn open_view(self, window: Arc<str>, on: WindowRef, view: ViewRef) {
        self.register(window, on, view, false);
    }

    fn register(mut self, window: Arc<str>, on: WindowRef, view: ViewRef, primary: bool) {
        self.held = false;
        let mut table = self.windows.table();
        table.claimed.remove(&self.id);
        table.by_ref.insert(view, self.id.clone());
        table.views.push(ViewInfo {
            id: self.id.clone(),
            window,
            primary,
            remote: self.remote,
            coming: !primary,
            view,
            on,
        });
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.held {
            let mut table = self.windows.table();
            self.windows.permissions.unscope(&self.id);
            table.claimed.remove(&self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_native_proto::permission::PermissionTable;

    fn windows() -> Arc<Windows> {
        let table: Arc<PermissionTable> = Arc::default();
        Windows::new(table.parse(&["kv", "db", "window"]).expect("set"))
    }

    fn open(w: &Arc<Windows>, claim: Claim, n: u64) -> Arc<str> {
        let id = claim.id().clone();
        claim.open_window(WindowRef(n), ViewRef(n));
        assert_eq!(w.id_of(ViewRef(n)), Some(id.clone()));
        id
    }

    /// If a new window could get an id that a view already holds, closing the
    /// window would drop the view's scope and leave it every permission.
    #[test]
    fn a_view_cannot_squat_the_next_window_id() {
        let w = windows();
        let main = w.claim("main").expect("free");
        let main = open(&w, main, 1);
        let squat = w.claim("w1").expect("a page may name its view");
        squat.scope("main", Some(&["kv"])).expect("a subset");
        squat.open_view(main, WindowRef(1), ViewRef(2));
        let next = w.claim_next("w");
        assert_eq!(&**next.id(), "w2", "the id of the view is skipped");
        next.scope("main", Some(&["kv", "db"])).expect("a subset");
        open(&w, next, 3);
        w.window_closed(WindowRef(3));
        assert!(
            !w.permissions.allows_for("w1", "db"),
            "the view kept its scope"
        );
        w.window_closed(WindowRef(1));
        assert_eq!(w.views(), []);
        assert_eq!(w.id_of(ViewRef(2)), None);
    }

    /// The loser of a race for one id must not take the winner's scope away.
    #[test]
    fn concurrent_claims_keep_the_winners_scope() {
        for _ in 0..50 {
            let w = windows();
            let won = std::thread::scope(|s| {
                let tries: Vec<_> = (0..4u64)
                    .map(|n| {
                        let w = &w;
                        s.spawn(move || {
                            let Some(c) = w.claim("side") else { return 0 };
                            c.scope("main", Some(&["kv"])).expect("a subset");
                            c.open_window(WindowRef(n), ViewRef(n));
                            1
                        })
                    })
                    .collect();
                tries
                    .into_iter()
                    .map(|t| t.join().expect("no panic"))
                    .sum::<i32>()
            });
            assert_eq!(won, 1);
            assert!(!w.permissions.allows_for("side", "db"));
        }
    }

    #[test]
    fn a_page_of_the_web_has_no_permission() {
        let w = windows();
        let claim = w.claim("shop").expect("free");
        let claim = claim.for_web("main").expect("a subset of all");
        assert!(!w.permissions.allows_for("shop", "kv"), "before it opens");
        claim.open_window(WindowRef(1), ViewRef(1));
        assert!(!w.permissions.allows_for("shop", "window"));
        assert!(w.find("shop").is_some_and(|v| v.remote));
        assert!(w.permissions.allows_for("main", "kv"));
    }

    #[test]
    fn a_dropped_claim_frees_the_id_and_its_scope() {
        let w = windows();
        let claim = w.claim("x").expect("free");
        assert!(w.claim("x").is_none());
        claim.scope("main", Some(&["kv"])).expect("a subset");
        drop(claim);
        assert!(w.permissions.scope_of("x").is_none());
        assert!(w.claim("x").is_some());
    }
}
