//! The SDK permission names, the set an app grants and the narrower scopes of
//! single windows, views and workers.
//!
//! Host code is trusted and never checked. Permissions decide which SDK ids a
//! page (or a worker) may call.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use crate::HostError;

/// One permission.
#[derive(Debug, Clone)]
pub struct Permission {
    pub name: String,
    pub doc: String,
    /// An app without a `permissions` list has it.
    pub default: bool,
    pub implies: Vec<String>,
}

const DEFAULT: bool = true;
const LISTED: bool = false;

#[rustfmt::skip]
const BUILTIN: &[(&str, bool, &[&str], &str)] = &[
    ("app", DEFAULT, &[], "quit or relaunch the app, query capabilities, receive second-instance events"),
    ("automation", LISTED, &[], "read the remote debugging endpoint and send DevTools protocol commands (only when the app runs in dev or with native.debug)"),
    ("badge", DEFAULT, &[], "badge the app icon and show progress on it"),
    ("clipboard", DEFAULT, &[], "write the system clipboard"),
    ("clipboard:read", LISTED, &[], "read the system clipboard (sees what the user copied elsewhere)"),
    ("cookies", LISTED, &[], "read, write and delete cookies and clear site data and cache"),
    ("crash", LISTED, &[], "list, read and delete crash reports, and receive crash events"),
    ("db", DEFAULT, &[], "SQLite database"),
    ("dialog", DEFAULT, &[], "show native file and message dialogs"),
    ("downloads", LISTED, &[], "choose where page downloads are saved, watch and cancel them"),
    ("extension", LISTED, &[], "list, load and remove the browser extensions the app packages"),
    ("fs", LISTED, &["fs:read"], "read and write files inside the app directories and granted paths"),
    ("fs:read", LISTED, &[], "read files inside the app directories and granted paths"),
    ("kv", DEFAULT, &[], "key-value store"),
    ("location", LISTED, &[], "the page may read the device location (subject to the policy, the prompt and the operating system's consent)"),
    ("login", LISTED, &[], "read and change whether the app starts at login"),
    ("media", LISTED, &[], "the page may use the camera, microphone and screen capture (subject to the policy, the prompt and the operating system's consent), and read the media state"),
    ("media:manage", LISTED, &["media"], "change the camera, microphone and screen capture policy, answer the page's permission requests, list screens and windows"),
    ("menu", DEFAULT, &[], "set the application menu and show context menus"),
    ("net", LISTED, &[], "reserved for network policy; no UI id yet"),
    ("notify", DEFAULT, &[], "post desktop notifications"),
    ("offscreen", LISTED, &[], "open windows that render out of sight and capture frames of windows and views"),
    ("os:info", DEFAULT, &[], "app directories and OS information"),
    ("os:secrets", LISTED, &[], "set and delete secrets in the OS credential store"),
    ("os:secrets.read", LISTED, &[], "read secrets from the OS credential store"),
    ("page", LISTED, &[], "print, find in page, zoom and capture the app's own views"),
    ("port", LISTED, &["port:receive"], "create message channels and hand their ends to windows, views and workers"),
    ("port:receive", LISTED, &[], "be handed a channel end and post to, listen on and close the ends it holds"),
    ("power", DEFAULT, &[], "read power and idle state, receive suspend, resume, lock and battery events"),
    ("power:inhibit", LISTED, &[], "keep the system or display awake"),
    ("remote", LISTED, &[], "open views and windows with web pages that have no access to the app, navigate them and talk to them over the message channel"),
    ("remote:intercept", LISTED, &[], "block, redirect and add headers to the requests of remote views and watch them"),
    ("remote:network", LISTED, &[], "set the user agent and proxy of remote partitions, decide certificate errors and logins, present client certificates and clear remote data"),
    ("screen", DEFAULT, &[], "list displays, find a window's display, center windows, display change events"),
    ("share", LISTED, &[], "show the system share menu for text, URLs and files"),
    ("shell:openExternal", LISTED, &[], "open http, https and mailto URLs in the default handler"),
    ("shortcut", LISTED, &[], "register global keyboard shortcuts"),
    ("theme", DEFAULT, &[], "read the system appearance, follow its changes, and force a light or dark title bar"),
    ("tray", LISTED, &[], "show a system tray icon"),
    ("updater", LISTED, &[], "check for, download and apply app updates, and relaunch"),
    ("window", DEFAULT, &[], "open and control windows"),
    ("worker", LISTED, &[], "start, stop and message the background worker processes the app declares in native.workers"),
];

/// The permissions that exist: the SDK's and those of the app's plugins.
#[derive(Debug, Clone)]
pub struct PermissionTable(BTreeMap<String, Permission>);

impl Default for PermissionTable {
    fn default() -> Self {
        let rows = BUILTIN.iter().map(|(name, default, implies, doc)| {
            let p = Permission {
                name: (*name).into(),
                doc: (*doc).into(),
                default: *default,
                implies: implies.iter().map(|s| (*s).into()).collect(),
            };
            (p.name.clone(), p)
        });
        Self(rows.collect())
    }
}

/// A permission list names something the table does not have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownPermission {
    pub name: String,
    pub known: Vec<String>,
}

impl fmt::Display for UnknownPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown permission {:?} (known: {})",
            self.name,
            self.known.join(", ")
        )
    }
}

impl std::error::Error for UnknownPermission {}

impl PermissionTable {
    /// Adds a plugin's permission. The first definition of a name stays.
    pub fn define(&mut self, permission: Permission) {
        self.0.entry(permission.name.clone()).or_insert(permission);
    }

    /// All permissions, sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = &Permission> {
        self.0.values()
    }

    fn expand(&self, name: &str, out: &mut BTreeSet<String>) -> Result<(), UnknownPermission> {
        let Some(p) = self.0.get(name) else {
            return Err(UnknownPermission {
                name: name.into(),
                known: self.0.keys().cloned().collect(),
            });
        };
        if out.insert(p.name.clone()) {
            for n in &p.implies {
                self.expand(n, out)?;
            }
        }
        Ok(())
    }

    /// The listed names and what they imply. An empty list is empty here.
    pub fn expand_all<S: AsRef<str>>(
        &self,
        list: &[S],
    ) -> Result<BTreeSet<String>, UnknownPermission> {
        let mut out = BTreeSet::new();
        for n in list {
            self.expand(n.as_ref(), &mut out)?;
        }
        Ok(out)
    }

    fn set(self: &Arc<Self>, granted: BTreeSet<String>) -> PermissionSet {
        PermissionSet {
            granted: Arc::new(granted),
            scopes: Arc::default(),
            table: self.clone(),
        }
    }

    /// The set of an app that declares no permissions.
    pub fn defaults(self: &Arc<Self>) -> PermissionSet {
        let names: Vec<_> = self.iter().filter(|p| p.default).map(|p| &p.name).collect();
        self.set(self.expand_all(&names).unwrap_or_default())
    }

    pub fn allow_all(self: &Arc<Self>) -> PermissionSet {
        self.set(self.0.keys().cloned().collect())
    }

    pub fn none(self: &Arc<Self>) -> PermissionSet {
        self.set(BTreeSet::new())
    }

    /// The set an `app.json` list grants. An empty list means the defaults.
    pub fn parse<S: AsRef<str>>(
        self: &Arc<Self>,
        list: &[S],
    ) -> Result<PermissionSet, UnknownPermission> {
        if list.is_empty() {
            return Ok(self.defaults());
        }
        Ok(self.set(self.expand_all(list)?))
    }
}

type Scopes = HashMap<String, BTreeSet<String>>;

/// What an app grants, and the narrower scopes of single callers. Clones
/// share the scopes.
#[derive(Debug, Clone)]
pub struct PermissionSet {
    granted: Arc<BTreeSet<String>>,
    scopes: Arc<RwLock<Scopes>>,
    table: Arc<PermissionTable>,
}

impl PermissionSet {
    /// Whether the app grants `name`. The empty name is always granted.
    pub fn allows(&self, name: &str) -> bool {
        name.is_empty() || self.granted.contains(name)
    }

    /// Whether a call made by `caller` may use `name`: the app grants it and
    /// so does the caller's scope, when it has one.
    pub fn allows_for(&self, caller: &str, name: &str) -> bool {
        self.allows(name)
            && (name.is_empty()
                || caller.is_empty()
                || self.with_scopes(|s| s.get(caller).is_none_or(|sc| sc.contains(name))))
    }

    fn with_scopes<T>(&self, f: impl FnOnce(&Scopes) -> T) -> T {
        f(&self.scopes.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn insert_scope(&self, caller: &str, names: BTreeSet<String>) {
        self.scopes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(caller.into(), names);
    }

    /// Limits `caller` to `list`, which may only name what the app grants.
    /// An empty list leaves it nothing.
    pub fn scope<S: AsRef<str>>(&self, caller: &str, list: &[S]) -> Result<(), HostError> {
        self.scope_child("", caller, Some(list)).map(drop)
    }

    /// Scopes a window that `opener` is opening. A list must be a subset of
    /// what the opener may use; without one the opener's scope is inherited.
    /// Returns whether the new window ended up with a scope.
    pub fn scope_child<S: AsRef<str>>(
        &self,
        opener: &str,
        child: &str,
        list: Option<&[S]>,
    ) -> Result<bool, HostError> {
        let names = match list {
            Some(list) => {
                let names = self
                    .table
                    .expand_all(list)
                    .map_err(|e| HostError::bad_args(e.to_string()))?;
                if let Some(n) = names.iter().find(|n| !self.allows_for(opener, n)) {
                    return Err(HostError::denied(n));
                }
                names
            }
            None => match self.scope_of(opener) {
                Some(names) => names,
                None => return Ok(false),
            },
        };
        self.insert_scope(child, names);
        Ok(true)
    }

    /// Forgets the scope of a caller that is gone.
    pub fn unscope(&self, caller: &str) {
        self.scopes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(caller);
    }

    pub fn scope_of(&self, caller: &str) -> Option<BTreeSet<String>> {
        self.with_scopes(|s| s.get(caller).cloned())
    }

    /// The granted names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.granted.iter().map(String::as_str)
    }

    pub fn table(&self) -> &Arc<PermissionTable> {
        &self.table
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Arc<PermissionTable> {
        Arc::default()
    }

    #[test]
    fn parse_grants_exactly_what_is_listed_and_implied() {
        let s = table().parse(&["fs", "os:secrets"]).expect("known names");
        assert_eq!(
            s.names().collect::<Vec<_>>(),
            ["fs", "fs:read", "os:secrets"]
        );
        assert!(
            !s.allows("os:secrets.read"),
            "os:secrets does not imply reading"
        );
        assert!(!s.allows("kv"), "an explicit list drops the defaults");
        assert!(s.allows(""));
        let e = table()
            .parse(&["fs", "FS"])
            .expect_err("unknown name")
            .to_string();
        assert!(
            e.contains("\"FS\"") && e.contains("known: app, automation"),
            "{e}"
        );
        let all = table().allow_all();
        assert!(table().iter().all(|p| all.allows(&p.name)));
    }

    #[test]
    fn table_matches_the_names_the_compiler_validates() {
        #[derive(serde::Deserialize)]
        struct Names {
            names: Vec<String>,
            defaults: Vec<String>,
        }
        let go: Names = serde_json::from_str(include_str!(
            "../../../packages/native/sdk/permission/names.json"
        ))
        .expect("names.json");
        let t = table();
        assert_eq!(
            t.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
            go.names
        );
        assert_eq!(t.defaults().names().collect::<Vec<_>>(), go.defaults);
    }

    #[test]
    fn scopes_only_narrow() {
        let s = table().parse(&["kv", "db", "window"]).expect("set");
        s.scope("w1", &["kv", "window"]).expect("a subset");
        assert!(s.allows_for("w1", "kv") && !s.allows_for("w1", "db"));
        assert!(
            s.allows_for("main", "db"),
            "other windows keep the app's set"
        );
        // A child cannot get more than its opener has.
        let e = s.scope_child("w1", "w2", Some(&["db"])).expect_err("wider");
        assert_eq!(e, HostError::denied("db"));
        assert!(s.scope_of("w2").is_none());
        // Without a list it inherits.
        assert_eq!(s.scope_child::<&str>("w1", "w2", None), Ok(true));
        assert_eq!(s.scope_of("w2"), s.scope_of("w1"));
        assert_eq!(s.scope_child::<&str>("main", "w3", None), Ok(false));
        // The app itself does not grant fs.
        assert_eq!(s.scope("w4", &["fs"]), Err(HostError::denied("fs")));
        let none: [&str; 0] = [];
        s.scope("w5", &none).expect("empty scope");
        assert!(!s.allows_for("w5", "kv") && s.allows_for("w5", ""));
        s.unscope("w1");
        assert!(s.allows_for("w1", "db"));
    }

    #[test]
    fn plugin_permissions_join_the_table() {
        let mut t = PermissionTable::default();
        t.define(Permission {
            name: "plugin:sys.read".into(),
            doc: String::new(),
            default: false,
            implies: Vec::new(),
        });
        let t = Arc::new(t);
        assert!(t.parse(&["plugin:sys.read"]).is_ok());
        assert!(table().parse(&["plugin:sys.read"]).is_err());
    }
}
